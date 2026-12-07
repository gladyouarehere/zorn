#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <SDL.h>
#include <SDL_syswm.h>

#define CLIENTS_MAX 16
#define OPEN_DIM_MAX 8192
#define FRAME_DIM_MAX 128
#define FRAME_BYTES_MAX (FRAME_DIM_MAX * FRAME_DIM_MAX * 4)
#define EVENT_ARG_MAX 0xffffffu

enum { WINDOW_OPEN, WINDOW_PRESS, WINDOW_RELEASE, WINDOW_RESIZE, WINDOW_CLOSE, WINDOW_ERROR, WINDOW_FRAME };
typedef uint32_t packet_t[3];
typedef struct {
    int fd;
    long pid;
    SDL_atomic_t redraw;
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

static bool send_event(int fd, uint32_t type, uint32_t a, uint32_t b)
{
    const packet_t packet = {type, a, b};
    return send(fd, packet, sizeof packet, MSG_NOSIGNAL) == (ssize_t)sizeof packet;
}

/* Forward before SDL can queue or coalesce events; backpressure closes the stream. */
static int SDLCALL forward_event(void *data, SDL_Event *event)
{
    window_peer_t *peer = data;
    uint64_t arrival = trace_fd >= 0 ? monotonic_ns() : 0;
    uint32_t type = 0, a = 0, b = 0;
    bool valid = true;
    if (event->type == SDL_KEYDOWN && !event->key.repeat) {
        type = WINDOW_PRESS;
        a = event->key.keysym.scancode;
    } else if (event->type == SDL_KEYUP) {
        type = WINDOW_RELEASE;
        a = event->key.keysym.scancode;
    } else if (event->type == SDL_WINDOWEVENT) {
        if (event->window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
            type = WINDOW_RESIZE;
            a = (uint32_t)event->window.data1;
            b = (uint32_t)event->window.data2;
            valid = a && b && a <= EVENT_ARG_MAX && b <= EVENT_ARG_MAX;
        } else if (event->window.event == SDL_WINDOWEVENT_CLOSE)
            type = WINDOW_CLOSE;
    }
    if (!type) return 0;
    if (!valid || !send_event(peer->fd, type, a, b)) {
        (void)shutdown(peer->fd, SHUT_RDWR);
        return 0;
    }
    if (type == WINDOW_RESIZE) SDL_AtomicSet(&peer->redraw, 1);
    if (trace_fd >= 0) trace_event(peer, type, a, b, arrival, monotonic_ns());
    return 0;
}

static SDL_Window *open_window(int fd, uint32_t width, uint32_t height)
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
    SDL_Window *window = SDL_CreateWindow("agentlang", SDL_WINDOWPOS_UNDEFINED, SDL_WINDOWPOS_UNDEFINED,
                                          (int)width, (int)height, SDL_WINDOW_HIDDEN | SDL_WINDOW_RESIZABLE);
    if (!window) {
        fprintf(stderr, "window SDL create: %s\n", SDL_GetError());
        (void)send_event(fd, WINDOW_ERROR, EIO, 0);
    }
    return window;
}

/* PRESENTED, if given, receives the monotonic times just before and just after SDL_RenderPresent. */
static bool draw_frame(SDL_Renderer *renderer, SDL_Texture *texture, uint64_t presented[2])
{
    if (SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255) < 0 || SDL_RenderClear(renderer) < 0 ||
        (texture && SDL_RenderCopy(renderer, texture, NULL, NULL) < 0)) return false;
    if (presented) presented[0] = monotonic_ns();
    SDL_RenderPresent(renderer);
    if (presented) presented[1] = monotonic_ns();
    return true;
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

static void serve(int fd)
{
    struct pollfd fds[] = {{fd, POLLIN, 0}, {-1, POLLIN, 0}};
    if (poll(fds, 1, -1) <= 0 || fds[0].revents != POLLIN) return;
    packet_t request;
    ssize_t n = recv(fd, request, sizeof request, MSG_TRUNC);
    if (n != (ssize_t)sizeof request || request[0] != WINDOW_OPEN) {
        (void)send_event(fd, WINDOW_ERROR, EPROTO, 0);
        return;
    }
    if (!request[1] || !request[2] || request[1] > OPEN_DIM_MAX || request[2] > OPEN_DIM_MAX) {
        (void)send_event(fd, WINDOW_ERROR, EINVAL, 0);
        return;
    }

    SDL_Window *window = open_window(fd, request[1], request[2]);
    if (window) {
        SDL_Renderer *renderer = SDL_CreateRenderer(window, -1, SDL_RENDERER_SOFTWARE);
        if (!renderer || !draw_frame(renderer, NULL, NULL)) {
            fprintf(stderr, "window SDL renderer: %s\n", SDL_GetError());
            (void)send_event(fd, WINDOW_ERROR, EIO, 0);
        } else {
            window_peer_t peer = {.fd = fd, .pid = (long)getpid()};
            SDL_Texture *texture = NULL;
            uint32_t width = 0, height = 0;
            uint64_t frames = 0;
            struct { packet_t header; uint8_t pixels[FRAME_BYTES_MAX]; } frame;
            SDL_SetHint(SDL_HINT_RENDER_SCALE_QUALITY, "0");
            SDL_SetEventFilter(forward_event, &peer);
            SDL_ShowWindow(window);
            fds[1].fd = x11_display_fd(window);
            while (true) {
                /* Periodic pumping also services SDL work without X11 readiness. */
                int ready = poll(fds, 2, 16);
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
                if (fds[0].revents) {
                    if (!(fds[0].revents & POLLIN)) break;
                    ssize_t received = recv(fd, &frame, sizeof frame, MSG_TRUNC);
                    uint64_t received_ns = trace_fd >= 0 ? monotonic_ns() : 0;
                    if (received < 0 && (errno == EAGAIN || errno == EINTR)) continue;
                    if (received < (ssize_t)sizeof frame.header) break;
                    uint32_t w = frame.header[1], h = frame.header[2];
                    if (frame.header[0] != WINDOW_FRAME || !w || w > FRAME_DIM_MAX ||
                        !h || h > FRAME_DIM_MAX ||
                        received != (ssize_t)(sizeof frame.header + w * h * 4u)) break;
                    if (!texture || w != width || h != height) {
                        SDL_Texture *next = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_RGBA32,
                                                              SDL_TEXTUREACCESS_STREAMING, (int)w, (int)h);
                        if (!next) break;
                        if (SDL_SetTextureBlendMode(next, SDL_BLENDMODE_NONE) < 0) {
                            SDL_DestroyTexture(next);
                            break;
                        }
                        SDL_DestroyTexture(texture);
                        texture = next;
                        width = w;
                        height = h;
                    }
                    (void)SDL_AtomicSet(&peer.redraw, 0);
                    uint64_t presented[2] = {0, 0};
                    if (SDL_UpdateTexture(texture, NULL, frame.pixels, (int)(w * 4u)) < 0 ||
                        !draw_frame(renderer, texture, presented)) break;
                    ++frames;
                    if (trace_fd >= 0) trace_frame(&peer, frames, w, h, received_ns, presented);
                } else if (SDL_AtomicSet(&peer.redraw, 0) && !draw_frame(renderer, texture, NULL)) {
                    break;
                }
            }
            SDL_SetEventFilter(NULL, NULL);
            SDL_DestroyTexture(texture);
        }
        if (renderer) SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
    }
    SDL_Quit();
}

static bool socket_address(struct sockaddr_un *addr, socklen_t *len)
{
    const char *path = getenv("AGENTLANG_WINDOW_SOCKET");
    const char *dir = getenv("XDG_RUNTIME_DIR");
    int n;
    if (path && *path) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s", path);
    else if (dir && *dir) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s/agentlang-window.sock", dir);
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
                if (children[i] && waitpid(children[i], NULL, WNOHANG) == children[i]) children[i] = 0;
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
                serve(client);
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
        fprintf(stderr, "usage: agentlang-window [--trace TRACE_FILE]\n");
        return 2;
    }
    struct sockaddr_un address = {0};
    socklen_t length;
    if (!socket_address(&address, &length)) {
        fprintf(stderr, "window socket needs an absolute path in a private, owned directory\n");
        return EXIT_FAILURE;
    }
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
