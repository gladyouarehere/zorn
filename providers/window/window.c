#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <inttypes.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <limits.h>
#include <sys/mman.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <SDL.h>
#include <SDL_syswm.h>

#define ZORN_WINDOW_RECEIVER
#include "frame.h"
#include "zorn_store.h"
#include <stdatomic.h>

#define CLIENTS_MAX 16
/* Scene sources (scene.inc) remain single packets of at most 128×128 pixels. */
#define SCENE_OPEN_DIM_MAX 8192
#define FRAME_DIM_MAX 128
#define FRAME_BYTES_MAX (FRAME_DIM_MAX * FRAME_DIM_MAX * 4)
#define EVENT_ARG_MAX 0xffffffu

enum {
    WINDOW_OPEN = ZORN_WINDOW_OPEN, WINDOW_PRESS = ZORN_WINDOW_PRESS, WINDOW_RELEASE = ZORN_WINDOW_RELEASE,
    WINDOW_RESIZE = ZORN_WINDOW_RESIZE, WINDOW_CLOSE = ZORN_WINDOW_CLOSE, WINDOW_ERROR = ZORN_WINDOW_ERROR
};
typedef uint32_t packet_t[3];
typedef struct {
    int fd;
    long pid;
    bool mouse;
    SDL_SpinLock event_lock;
    SDL_atomic_t redraw;
    SDL_atomic_t closed;
    /* The last poll wakeup, for the trace: its monotonic time and poll's result (0: timeout). */
    _Atomic uint64_t wake_ns;
    _Atomic int wake_fds;
} window_peer_t;

/* --trace FILE (benchmark instrumentation; nothing reaches the client): one JSON object per
 * forwarded event and per displayed client frame, with CLOCK_MONOTONIC nanoseconds. Each line is
 * one write to an O_APPEND descriptor, so the lines of concurrent windows stay whole. */
static int trace_fd = -1;
#define TRACE_LINE_MAX 384

static uint64_t monotonic_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

/* A failed trace write loses the line but never the window. */
static void trace_write(const char *line, int length)
{
    if (length <= 0 || length >= TRACE_LINE_MAX) return;
    size_t left = (size_t)length;
    while (left) {
        ssize_t written = write(trace_fd, line, left);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return;
        line += written;
        left -= (size_t)written;
    }
}

static void trace_wake(const window_peer_t *peer, char wake[static 24], int *fds)
{
    uint64_t ns = atomic_load_explicit(&peer->wake_ns, memory_order_relaxed);
    *fds = atomic_load_explicit(&peer->wake_fds, memory_order_relaxed);
    if (ns) snprintf(wake, 24, "%" PRIu64, ns);
    else snprintf(wake, 24, "null");
}

static void trace_event(const window_peer_t *peer, uint32_t type, uint32_t a, uint32_t b,
                        uint64_t arrival, uint64_t sent)
{
    char line[TRACE_LINE_MAX], wake[24];
    int fds;
    trace_wake(peer, wake, &fds);
    trace_write(line, snprintf(line, sizeof line,
        "{\"stage\":\"window_event\",\"pid\":%ld,\"kind\":%" PRIu32 ",\"a\":%" PRIu32 ",\"b\":%" PRIu32
        ",\"wake_ns\":%s,\"wake_fds\":%d,\"arrival_ns\":%" PRIu64 ",\"sent_ns\":%" PRIu64 "}\n",
        peer->pid, type, a, b, wake, fds, arrival, sent));
}

static void trace_frame(const window_peer_t *peer, uint64_t seq, uint32_t width, uint32_t height,
                        uint64_t received, const uint64_t presented[2])
{
    char line[TRACE_LINE_MAX], wake[24];
    int fds;
    trace_wake(peer, wake, &fds);
    trace_write(line, snprintf(line, sizeof line,
        "{\"stage\":\"window_frame\",\"pid\":%ld,\"seq\":%" PRIu64 ",\"width\":%" PRIu32
        ",\"height\":%" PRIu32 ",\"wake_ns\":%s,\"wake_fds\":%d,\"recv_ns\":%" PRIu64
        ",\"submit_ns\":%" PRIu64 ",\"present_ns\":%" PRIu64 "}\n",
        peer->pid, seq, width, height, wake, fds, received, presented[0], presented[1]));
}

/* Each window process accounts for its arena and display storage here. The
 * supervisor clears the slot when it reaps the process. */
static _Atomic uint64_t *reserved;
static uint64_t provider_budget = ZORN_WINDOW_PROVIDER_BUDGET_DEFAULT;

/* Only the owning child changes its live slot. Concurrent increases can
 * refuse each other, but cannot both succeed above the aggregate budget. */
static bool reserve(size_t slot, uint64_t bytes)
{
    uint64_t previous = atomic_exchange(&reserved[slot], bytes);
    if (bytes <= previous) return true;
    uint64_t total = 0;
    for (size_t i = 0; i < CLIENTS_MAX; ++i)
        total += atomic_load(&reserved[i]);
    if (total <= provider_budget) return true;
    atomic_store(&reserved[slot], previous);
    return false;
}

static bool send_event(int fd, uint32_t type, uint32_t a, uint32_t b)
{
    const packet_t packet = {type, a, b};
    return send(fd, packet, sizeof packet, MSG_NOSIGNAL) == (ssize_t)sizeof packet;
}

#include "scene.inc"
static bool forward_packet(window_peer_t *peer, uint32_t type, uint32_t a, uint32_t b, uint64_t arrival)
{
    if (!send_event(peer->fd, type, a, b)) return false;
    if (trace_fd >= 0) trace_event(peer, type, a, b, arrival, monotonic_ns());
    return true;
}

static bool forward_xy(window_peer_t *peer, uint32_t type, int64_t x, int64_t y, uint64_t arrival)
{
    if (x < -8388608 || x > 8388607 || y < -8388608 || y > 8388607) {
        (void)send_event(peer->fd, WINDOW_ERROR, EOVERFLOW, 0);
        return false;
    }
    return forward_packet(peer, type, (uint32_t)x & EVENT_ARG_MAX, (uint32_t)y & EVENT_ARG_MAX, arrival);
}

/* Command packets carry no descriptors; reject truncation and ancillary data. */
static int receive_relative(int fd, zorn_window_relative_msg_t *command)
{
    _Alignas(struct cmsghdr) unsigned char control[CMSG_SPACE(sizeof(int))];
    struct iovec vec = {command, sizeof *command};
    struct msghdr msg = {.msg_iov = &vec, .msg_iovlen = 1,
                         .msg_control = control, .msg_controllen = sizeof control};
    ssize_t n = recvmsg(fd, &msg, MSG_TRUNC | MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
    if (n < 0) return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR ? 0 : -1;
    if (!n) return -1;
    if (msg.msg_controllen || (msg.msg_flags & (MSG_CTRUNC | MSG_TRUNC)) ||
        n != (ssize_t)sizeof *command || command->type != ZORN_WINDOW_SET_RELATIVE ||
        command->enabled > 1) {
        zorn_window_rx_drop_fds(&msg);
        return -EPROTO;
    }
    return 1;
}


/* Forward before SDL can queue or coalesce events; backpressure closes the stream. */
static int SDLCALL forward_event(void *data, SDL_Event *event)
{
    window_peer_t *peer = data;
    int fd = peer->fd;
    uint64_t arrival = trace_fd >= 0 ? monotonic_ns() : 0;
    SDL_AtomicLock(&peer->event_lock);
    uint32_t type = 0, a = 0, b = 0;
    bool sent = true;
    if (event->type == SDL_KEYDOWN && !event->key.repeat) {
        type = WINDOW_PRESS;
        a = event->key.keysym.scancode;
        sent = send_event(fd, type, a, 0);
    } else if (event->type == SDL_KEYUP) {
        type = WINDOW_RELEASE;
        a = event->key.keysym.scancode;
        sent = send_event(fd, type, a, 0);
    } else if (peer->mouse && event->type == SDL_MOUSEMOTION) {
        sent = forward_xy(peer, ZORN_WINDOW_MOTION, event->motion.x, event->motion.y, arrival) &&
               forward_xy(peer, ZORN_WINDOW_REL_MOTION, event->motion.xrel, event->motion.yrel, arrival);
    } else if (peer->mouse && (event->type == SDL_MOUSEBUTTONDOWN || event->type == SDL_MOUSEBUTTONUP)) {
        sent = forward_xy(peer, ZORN_WINDOW_MOTION, event->button.x, event->button.y, arrival) &&
               forward_packet(peer, event->type == SDL_MOUSEBUTTONDOWN ? ZORN_WINDOW_BUTTON_PRESS :
                              ZORN_WINDOW_BUTTON_RELEASE, event->button.button, 0, arrival);
    } else if (peer->mouse && event->type == SDL_MOUSEWHEEL) {
        int64_t x = event->wheel.x, y = event->wheel.y;
        if (event->wheel.direction == SDL_MOUSEWHEEL_FLIPPED) { x = -x; y = -y; }
        sent = forward_xy(peer, ZORN_WINDOW_WHEEL, x, y, arrival);
    } else if (event->type == SDL_WINDOWEVENT) {
        if (event->window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
            int w = event->window.data1, h = event->window.data2;
            if (w <= 0 || h <= 0 || (uint32_t)w > EVENT_ARG_MAX || (uint32_t)h > EVENT_ARG_MAX) {
                (void)send_event(fd, WINDOW_ERROR, w <= 0 || h <= 0 ? EINVAL : EOVERFLOW, 0);
                sent = false;
            } else {
                type = WINDOW_RESIZE;
                a = (uint32_t)w;
                b = (uint32_t)h;
                sent = send_event(fd, type, a, b);
                if (sent) SDL_AtomicSet(&peer->redraw, 1);
            }
        } else if (event->window.event == SDL_WINDOWEVENT_CLOSE) {
            type = WINDOW_CLOSE;
            SDL_AtomicSet(&peer->closed, 1);
            sent = send_event(fd, type, 0, 0);
        } else if (event->window.event == SDL_WINDOWEVENT_EXPOSED ||
                   event->window.event == SDL_WINDOWEVENT_RESTORED
#if SDL_VERSION_ATLEAST(2, 0, 18)
                   || event->window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED
#endif
                   ) {
            SDL_AtomicSet(&peer->redraw, 1);
        }
    }
    if (!sent) (void)shutdown(fd, SHUT_RDWR);
    else if (type && trace_fd >= 0) trace_event(peer, type, a, b, arrival, monotonic_ns());
    SDL_AtomicUnlock(&peer->event_lock);
    return 0;
}

static SDL_Window *open_window(int fd, uint32_t width, uint32_t height, bool scene)
{
    /* Keep SIGTERM available to the supervisor even if the display stops responding. */
    SDL_SetHintWithPriority(SDL_HINT_NO_SIGNAL_HANDLERS, "1", SDL_HINT_OVERRIDE);
    if (SDL_Init(SDL_INIT_VIDEO) < 0) {
        fprintf(stderr, "window SDL video: %s\n", SDL_GetError());
        (void)send_event(fd, WINDOW_ERROR, EIO, 0);
        return NULL;
    }
    const char *driver = SDL_GetCurrentVideoDriver();
    if (!strcmp(driver, "dummy") || !strcmp(driver, "offscreen")) {
        (void)send_event(fd, WINDOW_ERROR, ENODEV, 0);
        return NULL;
    }
    if (!strcmp(driver, "x11")) {
        /* X11 CreateWindow encodes dimensions as CARD16. Check before SDL
         * passes them to Xlib, where they could wrap on the wire. */
        if (width > UINT16_MAX || height > UINT16_MAX) {
            (void)send_event(fd, WINDOW_ERROR, ENOTSUP, 0);
            return NULL;
        }
        if (!scene) SDL_SetHintWithPriority(SDL_HINT_FRAMEBUFFER_ACCELERATION, "0", SDL_HINT_OVERRIDE);
    }
    uint32_t flags = SDL_WINDOW_HIDDEN | SDL_WINDOW_RESIZABLE;
#if SDL_VERSION_ATLEAST(2, 26, 0)
    flags |= SDL_WINDOW_ALLOW_HIGHDPI;
#else
    if (scene) flags |= SDL_WINDOW_ALLOW_HIGHDPI;
#endif
    SDL_Window *window = SDL_CreateWindow("zorn", SDL_WINDOWPOS_UNDEFINED, SDL_WINDOWPOS_UNDEFINED,
                                          (int)width, (int)height, flags);
    if (!window) {
        fprintf(stderr, "window SDL create: %s\n", SDL_GetError());
        (void)send_event(fd, WINDOW_ERROR, !strcmp(SDL_GetError(), "Out of memory") ? ENOMEM : EIO, 0);
    } else {
        int w, h;
        SDL_GetWindowSize(window, &w, &h);
        if (w != (int)width || h != (int)height) {
            SDL_DestroyWindow(window);
            (void)send_event(fd, WINDOW_ERROR, ENOTSUP, 0);
            return NULL;
        }
    }
    return window;
}

static int x11_display_fd(SDL_Window *window)
{
#if defined(SDL_VIDEO_DRIVER_X11) && !defined(SDL2COMPAT_DISABLE_X11)
    SDL_SysWMinfo info = {0};
    SDL_VERSION(&info.version);
    if (SDL_GetWindowWMInfo(window, &info) && info.subsystem == SDL_SYSWM_X11 && info.info.x11.display)
        return ConnectionNumber(info.info.x11.display);
#else
    (void)window;
#endif
    return -1;
}

typedef struct {
    size_t slot;
    uint64_t arena, drawable;
    int w, h;
    zorn_window_frame_msg_t last;
    unsigned char *pixels;
} frame_display_t;

typedef struct {
    uint64_t latest;
    uint8_t digest[32];
    struct {
        uint32_t header[PRESENT_WORDS];
        uint8_t evidence[40];
    } recent[PRESENTATIONS_MAX];
} raw_view_t;

static void raw_view_close(raw_view_t **view, zorn_window_rx_t *rx)
{
    if (*view) {
        free(*view);
        *view = NULL;
    }
    if (rx->view_fd >= 0) close(rx->view_fd);
    rx->view_fd = -1;
}

static void raw_digest(const unsigned char *pixels, size_t length, uint8_t digest[32])
{
    zorn_sha256_t sha;
    zorn_sha256_init(&sha);
    zorn_sha256_update(&sha, pixels, length);
    zorn_sha256_final(&sha, digest);
}

static void raw_record(raw_view_t *view, SDL_Window *window, SDL_Surface *surface,
                       const zorn_window_frame_msg_t *frame, int before_w, int before_h)
{
    uint64_t id = ++view->latest;
    size_t index = id % PRESENTATIONS_MAX;
    int w, h;
    SDL_GetWindowSize(window, &w, &h);
    if (w <= 0 || h <= 0 || w != before_w || h != before_h) w = h = 0;
    const uint32_t header[PRESENT_WORDS] = {
        (uint32_t)id, (uint32_t)(id >> 32), frame->width, frame->height, (uint32_t)w, (uint32_t)h,
        (uint32_t)surface->w, (uint32_t)surface->h, 0, 0,
        (uint32_t)surface->w, (uint32_t)surface->h, 40
    };
    memcpy(view->recent[index].header, header, sizeof header);
    memcpy(view->recent[index].evidence, &frame->seq, sizeof frame->seq);
    memcpy(view->recent[index].evidence + sizeof frame->seq, view->digest, sizeof view->digest);
}

static bool raw_view_query(int fd, const raw_view_t *view)
{
    uint32_t request[2], missed[PRESENT_WORDS] = {0};
    if (recv(fd, request, sizeof request, MSG_DONTWAIT | MSG_TRUNC) != (ssize_t)sizeof request) return false;
    uint64_t id = (uint64_t)request[1] << 32 | request[0];
    if (!id) id = view->latest;
    if (!id || id > view->latest || view->latest - id >= PRESENTATIONS_MAX)
        return send(fd, missed, sizeof missed, MSG_DONTWAIT | MSG_NOSIGNAL) == (ssize_t)sizeof missed;
    size_t index = id % PRESENTATIONS_MAX;
    struct iovec vec[] = {
        {(void *)view->recent[index].header, sizeof view->recent[index].header},
        {(void *)view->recent[index].evidence, sizeof view->recent[index].evidence}
    };
    const struct msghdr message = {.msg_iov = vec, .msg_iovlen = 2};
    return sendmsg(fd, &message, MSG_DONTWAIT | MSG_NOSIGNAL) == (ssize_t)(sizeof missed + 40);
}

/* SDL window surfaces can use a CPU buffer, a backing texture and buffered
 * backend drawables. Charge four 32-bit images, allowing for pitch padding. */
static uint64_t drawable_bytes(int w, int h)
{
    uint64_t pitch = ((uint64_t)w * 4 + 63) & ~UINT64_C(63);
    return 4 * (pitch * (uint64_t)h);
}

static int sdl_error(void)
{
    const char *why = SDL_GetError();
    fprintf(stderr, "window SDL present: %s\n", why);
    return !strcmp(why, "Out of memory") ? ENOMEM : EIO;
}

/* Return no surface while the window has no drawable. A resize can replace
 * the SDL surface, so charge both sizes before asking SDL for the new one. */
static int get_drawable(SDL_Window *window, frame_display_t *present, SDL_Surface **out)
{
    *out = NULL;
    int w = 0, h = 0;
#if SDL_VERSION_ATLEAST(2, 26, 0)
    SDL_GetWindowSizeInPixels(window, &w, &h);
#else
    SDL_GetWindowSize(window, &w, &h);
#endif
    if ((SDL_GetWindowFlags(window) & SDL_WINDOW_MINIMIZED) || w <= 0 || h <= 0) return 0;
    /* SDL pitches are signed int. Check the full drawable before conversion
     * or allocation, including on 32-bit providers. */
    if (w > (INT_MAX - 63) / 4 || (uint64_t)w * h * 4 > PTRDIFF_MAX) return ENOTSUP;
    const uint64_t base = present->arena + present->last.length;
    const uint64_t bytes = drawable_bytes(w, h);
    const bool changed = w != present->w || h != present->h;
    if (changed && (bytes > provider_budget ||
                    !reserve(present->slot, base + present->drawable + bytes))) return ENOSPC;
    SDL_Surface *surface = SDL_GetWindowSurface(window);
    if (!surface) return sdl_error();
    const int bpp = surface->format->BytesPerPixel;
    if (surface->w != w || surface->h != h || bpp < 2 || bpp > 4 ||
        surface->pitch <= 0 || (uint64_t)surface->pitch * h > bytes / 4 ||
        (uint64_t)surface->pitch < (uint64_t)w * bpp) return ENOTSUP;
    if (changed) {
        present->w = w;
        present->h = h;
        present->drawable = bytes;
        (void)reserve(present->slot, base + bytes);
    }
    *out = surface;
    return 0;
}

/* Convert in tiles into the drawable, then publish the whole surface. The X11
 * window surface uses a native framebuffer and needs no GPU texture at all.
 * Scaling uses global coordinates so tile boundaries cannot shift samples. */
/* PRESENTED, if given, receives the monotonic times just before and just after
 * SDL_UpdateWindowSurface, which publishes the frame. */
static int draw_frame(SDL_Window *window, SDL_Surface *surface, const zorn_window_frame_msg_t *frame,
                      const unsigned char *pixels, uint64_t presented[2])
{
#if SDL_BYTEORDER == SDL_BIG_ENDIAN
    const Uint32 rgbx = SDL_PIXELFORMAT_RGBX8888;
#else
    const Uint32 rgbx = SDL_PIXELFORMAT_XBGR8888;
#endif
    enum { TILE = 256 };
    if (!pixels) {
        if (SDL_FillRect(surface, NULL, SDL_MapRGB(surface->format, 0, 0, 0)) < 0) return sdl_error();
    } else {
        if (SDL_LockSurface(surface) < 0) return sdl_error();
        const int pitch = surface->pitch, bpp = surface->format->BytesPerPixel;
        const Uint32 format = surface->format->format;
        const bool native = frame->width == (uint32_t)surface->w && frame->height == (uint32_t)surface->h;
        int tile_height = native ? TILE : 1;
        int result = 0;
        for (int y = 0; y < surface->h && result == 0;) {
            int rows = SDL_min(tile_height, surface->h - y);
            const size_t sy = (size_t)((uint64_t)y * frame->height / surface->h);
            const unsigned char *source = pixels + sy * frame->stride;
            unsigned char *target = (unsigned char *)surface->pixels + (size_t)y * pitch;
            for (int x = 0; x < surface->w;) {
                int cols = SDL_min(TILE, surface->w - x);
                const unsigned char *tile;
                int stride;
                unsigned char samples[TILE * 4];
                if (native) {
                    tile = source + (size_t)x * 4;
                    stride = (int)frame->stride; /* native drawable pitch fits int */
                } else {
                    for (int i = 0; i < cols; ++i) {
                        size_t sx = (size_t)((uint64_t)(x + i) * frame->width / surface->w);
                        memcpy(samples + i * 4, source + sx * 4, 4);
                    }
                    tile = samples;
                    stride = cols * 4;
                }
                if (SDL_ConvertPixels(cols, rows, rgbx, tile, stride, format,
                                      target + (size_t)x * bpp, pitch) < 0) {
                    result = sdl_error();
                    break;
                }
                x += cols;
            }
            y += rows;
        }
        SDL_UnlockSurface(surface);
        if (result) return result;
    }
    if (presented) presented[0] = monotonic_ns();
    int updated = SDL_UpdateWindowSurface(window);
    if (presented) presented[1] = monotonic_ns();
    return updated < 0 ? sdl_error() : 0;
}

static int present_frame(SDL_Window *window, SDL_Surface *surface, frame_display_t *present,
                         const zorn_window_frame_msg_t *frame, const unsigned char *pixels,
                         uint64_t presented[2])
{
    unsigned char *next = present->pixels;
    const bool replace = frame->length != present->last.length;
    const uint64_t base = present->arena + present->drawable;
    if (replace) {
        if (!reserve(present->slot, base + present->last.length + frame->length)) return ENOSPC;
        next = malloc((size_t)frame->length);
        if (!next) return ENOMEM;
    }
    int result = draw_frame(window, surface, frame, pixels, presented);
    if (result) {
        if (replace) free(next);
        return result;
    }
    memcpy(next, pixels, (size_t)frame->length);
    if (replace) free(present->pixels);
    present->pixels = next;
    present->last = *frame;
    (void)reserve(present->slot, base + frame->length);
    return 0;
}

static void serve_scene_open(int fd)
{
    packet_t request;
    int view_fd = -1;
    if (!receive_open(fd, request, &view_fd) || request[0] != SCENE_OPEN) {
        if (view_fd >= 0) close(view_fd);
        (void)send_event(fd, WINDOW_ERROR, EPROTO, 0);
        return;
    }
    if (!request[1] || !request[2] || request[1] > SCENE_OPEN_DIM_MAX || request[2] > SCENE_OPEN_DIM_MAX) {
        if (view_fd >= 0) close(view_fd);
        (void)send_event(fd, WINDOW_ERROR, EINVAL, 0);
        return;
    }
    SDL_Window *window = open_window(fd, request[1], request[2], true);
    if (window) {
        window_peer_t peer = {.fd = fd, .pid = (long)getpid()};
        SDL_SetEventFilter(forward_event, &peer);
        SDL_ShowWindow(window);
        SDL_AtomicSet(&peer.redraw, 1);
        serve_scene(fd, x11_display_fd(window), view_fd, window, &peer);
        SDL_SetEventFilter(NULL, NULL);
        SDL_DestroyWindow(window);
    }
    if (view_fd >= 0) close(view_fd);
    SDL_Quit();
}

static void serve(int fd, size_t slot)
{
    struct pollfd fds[] = {{fd, POLLIN, 0}, {-1, POLLIN, 0}, {-1, POLLIN, 0}};
    if (poll(fds, 1, -1) <= 0 || fds[0].revents != POLLIN) return;
    /* A scene open (scene.inc, its own single-packet protocol) is told apart by
     * its first word without taking any descriptor it carries. Every other
     * first message must be a protocol 3 window open. */
    uint32_t first = 0;
    if (recv(fd, &first, sizeof first, MSG_PEEK | MSG_TRUNC) >= (ssize_t)sizeof first && first == SCENE_OPEN) {
        serve_scene_open(fd);
        return;
    }
    zorn_window_rx_t rx = {0};
    int refused = zorn_window_rx_open(fd, provider_budget, &rx);
    if (!refused && !reserve(slot, rx.capacity)) refused = ENOSPC;
    if (refused) {
        zorn_window_rx_close(&rx);
        (void)send_event(fd, WINDOW_ERROR, (uint32_t)refused, 0);
        return;
    }

    SDL_Window *window = open_window(fd, rx.width, rx.height, false);
    if (window) {
        raw_view_t *view = rx.view_fd >= 0 ? calloc(1, sizeof *view) : NULL;
        if (rx.view_fd >= 0 && !view) raw_view_close(&view, &rx);
        fds[2].fd = rx.view_fd;
        frame_display_t present = {.slot = slot, .arena = rx.capacity};
        SDL_Surface *surface;
        int failed = get_drawable(window, &present, &surface);
        if (!failed) failed = surface ? draw_frame(window, surface, NULL, NULL, NULL) : ENOTSUP;
        if (!failed) {
            window_peer_t peer = {.fd = fd, .pid = (long)getpid(), .mouse = true};
            uint64_t frames = 0;
            SDL_SetEventFilter(forward_event, &peer);
            SDL_ShowWindow(window);
            SDL_AtomicSet(&peer.redraw, 1);
            fds[1].fd = x11_display_fd(window);
            while (!failed) {
                /* Periodic pumping also services SDL work without X11 readiness. */
                int ready = poll(fds, 3, 16);
                if (ready < 0) {
                    if (errno == EINTR) continue;
                    break;
                }
                if (trace_fd >= 0) {
                    atomic_store_explicit(&peer.wake_ns, monotonic_ns(), memory_order_relaxed);
                    atomic_store_explicit(&peer.wake_fds, ready, memory_order_relaxed);
                }
                if (fds[1].revents & (POLLERR | POLLHUP | POLLNVAL)) break;
                SDL_PumpEvents();
                if (fds[0].revents & (POLLERR | POLLHUP | POLLNVAL)) break;
                if (view && SDL_AtomicGet(&peer.closed)) {
                    raw_view_close(&view, &rx);
                    fds[2].fd = -1;
                    fds[2].revents = 0;
                }
                if (fds[2].revents &&
                    (!(fds[2].revents & POLLIN) || (fds[2].revents & (POLLERR | POLLHUP | POLLNVAL)) ||
                     !raw_view_query(rx.view_fd, view))) {
                    raw_view_close(&view, &rx);
                    fds[2].fd = -1;
                }
                bool frame_ready = (fds[0].revents & POLLIN) != 0;
                if (frame_ready) {
                    uint32_t type = 0;
                    ssize_t n = recv(fd, &type, sizeof type, MSG_PEEK | MSG_TRUNC | MSG_DONTWAIT);
                    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) continue;
                    if (n <= 0) break;
                    if (n >= (ssize_t)sizeof type && type == ZORN_WINDOW_SET_RELATIVE) {
                        zorn_window_relative_msg_t command;
                        int got = receive_relative(fd, &command);
                        if (got < 0) {
                            if (got == -EPROTO) failed = EPROTO;
                            break;
                        }
                        if (got) {
                            SDL_bool prior = SDL_GetRelativeMouseMode();
                            int result = SDL_SetRelativeMouseMode(command.enabled ? SDL_TRUE : SDL_FALSE);
                            if (result < 0 && SDL_GetRelativeMouseMode() != prior &&
                                (SDL_SetRelativeMouseMode(prior) < 0 || SDL_GetRelativeMouseMode() != prior)) {
                                failed = EIO;
                                break;
                            }
                            uint64_t arrival = trace_fd >= 0 ? monotonic_ns() : 0;
                            SDL_AtomicLock(&peer.event_lock);
                            bool sent = forward_packet(&peer, ZORN_WINDOW_RELATIVE_RESULT, command.enabled,
                                                       result < 0 ? ENOTSUP : 0, arrival);
                            SDL_AtomicUnlock(&peer.event_lock);
                            if (!sent) break;
                        }
                        continue;
                    }
                }
                if (!frame_ready && !SDL_AtomicGet(&peer.redraw) && fds[0].events) continue;
                failed = get_drawable(window, &present, &surface);
                if (failed) break;
                /* A queued frame cannot be bypassed by later commands while minimized. */
                if (surface) fds[0].events = POLLIN;
                else if (frame_ready) fds[0].events = 0;
                if (!surface) continue;
                bool redraw = SDL_AtomicSet(&peer.redraw, 0) != 0;
                if (frame_ready) {
                    zorn_window_frame_msg_t frame;
                    const unsigned char *pixels;
                    int got = zorn_window_rx_frame(fd, &rx, &frame, &pixels);
                    if (got < 0) {
                        if (got == -EPROTO) failed = EPROTO;
                        break;
                    }
                    if (got) {
                        uint64_t received_ns = trace_fd >= 0 ? monotonic_ns() : 0;
                        uint64_t presented[2] = {0, 0};
                        int before_w = 0, before_h = 0;
                        if (view) SDL_GetWindowSize(window, &before_w, &before_h);
                        uint8_t digest[32];
                        if (view) raw_digest(pixels, (size_t)frame.length, digest);
                        failed = present_frame(window, surface, &present, &frame, pixels, presented);
                        if (!failed) {
                            if (view) {
                                memcpy(view->digest, digest, sizeof digest);
                                if (view->latest == UINT64_MAX) {
                                    raw_view_close(&view, &rx);
                                    fds[2].fd = -1;
                                } else raw_record(view, window, surface, &frame, before_w, before_h);
                            }
                            zorn_window_rx_release(&rx, frame.seq);
                            ++frames;
                            if (trace_fd >= 0) trace_frame(&peer, frames, frame.width, frame.height, received_ns, presented);
                        }
                        continue;
                    }
                }
                if (redraw) {
                    int before_w = 0, before_h = 0;
                    if (view) SDL_GetWindowSize(window, &before_w, &before_h);
                    failed = draw_frame(window, surface, &present.last, present.pixels, NULL);
                    if (!failed && view && present.pixels) {
                        if (view->latest == UINT64_MAX) {
                            raw_view_close(&view, &rx);
                            fds[2].fd = -1;
                        } else raw_record(view, window, surface, &present.last, before_w, before_h);
                    }
                }
            }
            SDL_SetEventFilter(NULL, NULL);
            (void)SDL_SetRelativeMouseMode(SDL_FALSE);
        }
        raw_view_close(&view, &rx);
        if (failed) (void)send_event(fd, WINDOW_ERROR, (uint32_t)failed, 0);
        free(present.pixels);
        SDL_DestroyWindow(window);
    }
    SDL_Quit();
    zorn_window_rx_close(&rx);
}

static bool socket_address(struct sockaddr_un *addr, socklen_t *len)
{
    const char *path = getenv("ZORN_WINDOW_SOCKET");
    const char *dir = getenv("XDG_RUNTIME_DIR");
    int n;
    if (path && *path) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s", path);
    else if (dir && *dir) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s/zorn-window.sock", dir);
    else return false;
    if (n <= 0 || (size_t)n >= sizeof addr->sun_path || addr->sun_path[0] != '/') return false;
    char parent[sizeof addr->sun_path];
    memcpy(parent, addr->sun_path, (size_t)n + 1);
    char *slash = strrchr(parent, '/');
    if (slash == parent) slash[1] = '\0';
    else *slash = '\0';
    struct stat st;
    if (lstat(parent, &st) < 0 || !S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 077))
        return false;
    addr->sun_family = AF_UNIX;
    *len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + (size_t)n + 1);
    return true;
}

static int serve_clients(int server, int signals, const sigset_t *child_mask)
{
    pid_t children[CLIENTS_MAX] = {0};
    struct pollfd fds[] = {{signals, POLLIN, 0}, {server, POLLIN, 0}};
    int result = EXIT_SUCCESS;
    for (;;) {
        if (poll(fds, 2, -1) < 0) {
            if (errno == EINTR) continue;
            perror("poll window socket");
            result = EXIT_FAILURE;
            break;
        }
        if (fds[0].revents & POLLIN) {
            struct signalfd_siginfo info;
            if (read(signals, &info, sizeof info) != (ssize_t)sizeof info) {
                perror("read window signals");
                result = EXIT_FAILURE;
                break;
            }
            if (info.ssi_signo != SIGCHLD) break;
            for (size_t i = 0; i < CLIENTS_MAX; ++i)
                if (children[i] && waitpid(children[i], NULL, WNOHANG) == children[i]) {
                    children[i] = 0;
                    atomic_store(&reserved[i], 0);
                }
        }
        if (!(fds[1].revents & POLLIN)) continue;
        int client = accept4(server, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR || errno == EAGAIN) continue;
            perror("accept window client");
            result = EXIT_FAILURE;
            break;
        }
        struct ucred peer;
        socklen_t length = sizeof peer;
        if (getsockopt(client, SOL_SOCKET, SO_PEERCRED, &peer, &length) < 0 ||
            length != sizeof peer || peer.uid != geteuid()) { close(client); continue; }
        size_t slot = 0;
        while (slot < CLIENTS_MAX && children[slot]) ++slot;
        if (slot == CLIENTS_MAX) {
            (void)send_event(client, WINDOW_ERROR, EBUSY, 0);
        } else {
            pid_t child = fork();
            if (child == 0) {
                close(server);
                close(signals);
                signal(SIGTERM, SIG_DFL);
                if (sigprocmask(SIG_SETMASK, child_mask, NULL) < 0) _exit(1);
                serve(client, slot);
                _exit(0);
            }
            if (child < 0) (void)send_event(client, WINDOW_ERROR, (uint32_t)errno, 0);
            else children[slot] = child;
        }
        close(client);
    }
    close(server);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i]) (void)kill(children[i], SIGTERM);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i]) (void)waitpid(children[i], NULL, 0);
    return result;
}

int main(int argc, char **argv)
{
    if (argc == 3 && strcmp(argv[1], "--trace") == 0) {
        trace_fd = open(argv[2], O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (trace_fd < 0) { perror("open window trace"); return EXIT_FAILURE; }
    } else if (argc != 1) {
        fprintf(stderr, "usage: zorn-window [--trace TRACE_FILE]\n");
        return 2;
    }
    struct sockaddr_un address = {0};
    socklen_t length;
    if (!socket_address(&address, &length)) {
        fprintf(stderr, "window socket needs an absolute path in a private, owned directory\n");
        return EXIT_FAILURE;
    }
    provider_budget = zorn_window_parse_budget(getenv("ZORN_WINDOW_PROVIDER_BUDGET"),
                                             ZORN_WINDOW_PROVIDER_BUDGET_DEFAULT);
    reserved = mmap(NULL, CLIENTS_MAX * sizeof *reserved, PROT_READ | PROT_WRITE,
                          MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (reserved == MAP_FAILED) { perror("map window budget"); return EXIT_FAILURE; }
    sigset_t mask, child_mask;
    sigemptyset(&mask);
    sigaddset(&mask, SIGINT);
    sigaddset(&mask, SIGTERM);
    sigaddset(&mask, SIGCHLD);
    if (sigprocmask(SIG_BLOCK, &mask, &child_mask) < 0 || signal(SIGCHLD, SIG_DFL) == SIG_ERR) {
        perror("set window signals");
        return EXIT_FAILURE;
    }
    sigdelset(&child_mask, SIGTERM);
    int signals = signalfd(-1, &mask, SFD_CLOEXEC);
    if (signals < 0) { perror("signalfd"); return EXIT_FAILURE; }
    int server = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (server < 0) { perror("socket"); return EXIT_FAILURE; }
    mode_t old_mask = umask(0077);
    int bound = bind(server, (struct sockaddr *)&address, length);
    umask(old_mask);
    if (bound < 0) { perror("bind window socket"); return EXIT_FAILURE; }
    struct stat original;
    if (lstat(address.sun_path, &original) < 0) { perror("stat window socket"); return EXIT_FAILURE; }
    int result = EXIT_FAILURE;
    if (listen(server, CLIENTS_MAX) < 0) perror("listen window socket");
    else result = serve_clients(server, signals, &child_mask);
    struct stat current;
    if (lstat(address.sun_path, &current) == 0 && current.st_dev == original.st_dev &&
        current.st_ino == original.st_ino) (void)unlink(address.sun_path);
    return result;
}
