#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <poll.h>
#include <signal.h>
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
typedef struct { int fd; bool scene; SDL_atomic_t redraw; } window_peer_t;

static bool send_event(int fd, uint32_t type, uint32_t a, uint32_t b)
{
    const packet_t packet = {type, a, b};
    return send(fd, packet, sizeof packet, MSG_NOSIGNAL) == (ssize_t)sizeof packet;
}

#include "scene.inc"

/* Forward before SDL can queue or coalesce events; backpressure closes the stream. */
static int SDLCALL forward_event(void *data, SDL_Event *event)
{
    window_peer_t *peer = data;
    int fd = peer->fd;
    bool sent = true;
    if (event->type == SDL_KEYDOWN && !event->key.repeat)
        sent = send_event(fd, WINDOW_PRESS, event->key.keysym.scancode, 0);
    else if (event->type == SDL_KEYUP)
        sent = send_event(fd, WINDOW_RELEASE, event->key.keysym.scancode, 0);
    else if (event->type == SDL_WINDOWEVENT) {
        if (event->window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
            uint32_t w = (uint32_t)event->window.data1, h = (uint32_t)event->window.data2;
            sent = w && h && w <= EVENT_ARG_MAX && h <= EVENT_ARG_MAX && send_event(fd, WINDOW_RESIZE, w, h);
            if (sent) SDL_AtomicSet(&peer->redraw, 1);
        } else if (event->window.event == SDL_WINDOWEVENT_CLOSE) {
            sent = send_event(fd, WINDOW_CLOSE, 0, 0);
        } else if (peer->scene && (event->window.event == SDL_WINDOWEVENT_EXPOSED ||
                                  event->window.event == SDL_WINDOWEVENT_RESTORED
#if SDL_VERSION_ATLEAST(2, 0, 18)
                                  || event->window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED
#endif
                                  )) {
            SDL_AtomicSet(&peer->redraw, 1);
        }
    }
    if (!sent) (void)shutdown(fd, SHUT_RDWR);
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
    uint32_t flags = SDL_WINDOW_HIDDEN | SDL_WINDOW_RESIZABLE;
    if (scene) flags |= SDL_WINDOW_ALLOW_HIGHDPI;
    SDL_Window *window = SDL_CreateWindow("agentlang", SDL_WINDOWPOS_UNDEFINED, SDL_WINDOWPOS_UNDEFINED,
                                          (int)width, (int)height, flags);
    if (!window) {
        fprintf(stderr, "window SDL create: %s\n", SDL_GetError());
        (void)send_event(fd, WINDOW_ERROR, EIO, 0);
    }
    return window;
}

static bool draw_frame(SDL_Renderer *renderer, SDL_Texture *texture)
{
    if (SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255) < 0 || SDL_RenderClear(renderer) < 0 ||
        (texture && SDL_RenderCopy(renderer, texture, NULL, NULL) < 0)) return false;
    SDL_RenderPresent(renderer);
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
    int view_fd = -1;
    if (!receive_open(fd, request, &view_fd)) {
        if (view_fd >= 0) close(view_fd);
        (void)send_event(fd, WINDOW_ERROR, EPROTO, 0);
        return;
    }
    if (!request[1] || !request[2] || request[1] > OPEN_DIM_MAX || request[2] > OPEN_DIM_MAX) {
        if (view_fd >= 0) close(view_fd);
        (void)send_event(fd, WINDOW_ERROR, EINVAL, 0);
        return;
    }

    bool scene = request[0] == SCENE_OPEN;
    SDL_Window *window = open_window(fd, request[1], request[2], scene);
    if (window && scene) {
        window_peer_t peer = {.fd = fd, .scene = true};
        SDL_SetEventFilter(forward_event, &peer);
        SDL_ShowWindow(window);
        SDL_AtomicSet(&peer.redraw, 1);
        serve_scene(fd, x11_display_fd(window), view_fd, window, &peer);
        SDL_SetEventFilter(NULL, NULL);
        SDL_DestroyWindow(window);
    } else if (window) {
        SDL_Renderer *renderer = SDL_CreateRenderer(window, -1, SDL_RENDERER_SOFTWARE);
        if (!renderer || !draw_frame(renderer, NULL)) {
            fprintf(stderr, "window SDL renderer: %s\n", SDL_GetError());
            (void)send_event(fd, WINDOW_ERROR, EIO, 0);
        } else {
            window_peer_t peer = {.fd = fd};
            SDL_Texture *texture = NULL;
            uint32_t width = 0, height = 0;
            struct { packet_t header; uint8_t pixels[FRAME_BYTES_MAX]; } frame;
            SDL_SetHint(SDL_HINT_RENDER_SCALE_QUALITY, "0");
            SDL_SetEventFilter(forward_event, &peer);
            SDL_ShowWindow(window);
            fds[1].fd = x11_display_fd(window);
            while (true) {
                /* Periodic pumping also services SDL work without X11 readiness. */
                if (poll(fds, 2, 16) < 0) {
                    if (errno == EINTR) continue;
                    break;
                }
                if (fds[1].revents & (POLLERR | POLLHUP | POLLNVAL)) break;
                SDL_PumpEvents();
                if (fds[0].revents) {
                    if (!(fds[0].revents & POLLIN)) break;
                    ssize_t received = recv(fd, &frame, sizeof frame, MSG_TRUNC);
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
                    if (SDL_UpdateTexture(texture, NULL, frame.pixels, (int)(w * 4u)) < 0 ||
                        !draw_frame(renderer, texture)) break;
                } else if (SDL_AtomicSet(&peer.redraw, 0) && !draw_frame(renderer, texture)) {
                    break;
                }
            }
            SDL_SetEventFilter(NULL, NULL);
            SDL_DestroyTexture(texture);
        }
        if (renderer) SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
    }
    if (view_fd >= 0) close(view_fd);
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

int main(void)
{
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
