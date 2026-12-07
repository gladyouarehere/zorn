/* Private scene/view protocol. All wire words are native-endian uint32_t.
 * The application socket carries the pixels and optional evidence atomically.
 * The optional view socket is passed on scene open and never published. */
#define EVIDENCE_MAX 32768
#define PRESENTATIONS_MAX 8

enum { SCENE_OPEN = 7, SCENE_FRAME = 8 };
enum {
    PRESENT_LO, PRESENT_HI, SOURCE_W, SOURCE_H, WINDOW_W, WINDOW_H,
    OUTPUT_W, OUTPUT_H, VIEW_X, VIEW_Y, VIEW_W, VIEW_H, EVIDENCE_LEN, PRESENT_WORDS
};

typedef struct {
    uint32_t header[PRESENT_WORDS];
    uint8_t evidence[EVIDENCE_MAX];
} presentation_t;

typedef struct {
    uint64_t latest;
    bool retired;
    presentation_t recent[PRESENTATIONS_MAX];
} scene_view_t;

static bool receive_open(int fd, packet_t request, int *view_fd)
{
    union {
        struct cmsghdr align;
        char bytes[CMSG_SPACE(sizeof(int))];
    } control;
    struct iovec vec = {request, sizeof(packet_t)};
    struct msghdr message = {.msg_iov = &vec, .msg_iovlen = 1,
                             .msg_control = control.bytes, .msg_controllen = sizeof control.bytes};
    ssize_t n = recvmsg(fd, &message, MSG_TRUNC | MSG_CMSG_CLOEXEC);
    if (n < 0) return false;

    bool valid = n == sizeof(packet_t) && !(message.msg_flags & (MSG_TRUNC | MSG_CTRUNC));
    for (struct cmsghdr *c = CMSG_FIRSTHDR(&message); c; c = CMSG_NXTHDR(&message, c)) {
        if (c->cmsg_level != SOL_SOCKET || c->cmsg_type != SCM_RIGHTS) {
            valid = false;
            continue;
        }
        size_t count = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        for (size_t i = 0; i < count; ++i) {
            int received;
            memcpy(&received, CMSG_DATA(c) + i * sizeof(int), sizeof received);
            if (*view_fd < 0) *view_fd = received;
            else { close(received); valid = false; }
        }
    }
    if (!valid || (request[0] != WINDOW_OPEN && request[0] != SCENE_OPEN)) return false;
    if (*view_fd < 0) return true;
    int type = 0;
    socklen_t len = sizeof type;
    struct sockaddr_un peer;
    socklen_t peer_len = sizeof peer;
    return request[0] == SCENE_OPEN &&
           getsockopt(*view_fd, SOL_SOCKET, SO_TYPE, &type, &len) == 0 &&
           type == SOCK_SEQPACKET && getpeername(*view_fd, (struct sockaddr *)&peer, &peer_len) == 0 &&
           peer.sun_family == AF_UNIX;
}

static bool send_presentation(int fd, const scene_view_t *view)
{
    uint32_t request[2];
    if (recv(fd, request, sizeof request, MSG_DONTWAIT | MSG_TRUNC) != (ssize_t)sizeof request)
        return false;
    uint64_t present = (uint64_t)request[1] << 32 | request[0];
    if (!present) present = view->latest;
    uint32_t missed[PRESENT_WORDS] = {0};
    struct iovec vecs[2] = {{missed, sizeof missed}, {NULL, 0}};
    size_t count = 1;
    if (!view->retired && present && present <= view->latest && view->latest - present < PRESENTATIONS_MAX) {
        const presentation_t *record = &view->recent[present % PRESENTATIONS_MAX];
        /* sendmsg does not modify the source bytes. */
        vecs[0].iov_base = (void *)record->header;
        vecs[1] = (struct iovec){(void *)record->evidence, record->header[EVIDENCE_LEN]};
        count = 2;
    }
    const struct msghdr response = {.msg_iov = vecs, .msg_iovlen = count};
    return sendmsg(fd, &response, MSG_DONTWAIT | MSG_NOSIGNAL) ==
           (ssize_t)(sizeof missed + vecs[1].iov_len);
}

static SDL_Rect scene_viewport(int output_w, int output_h, uint32_t width, uint32_t height)
{
    int w = output_w, h = output_h;
    if ((int64_t)output_w * height > (int64_t)output_h * width)
        w = (int)((int64_t)output_h * width / height);
    else
        h = (int)((int64_t)output_w * height / width);
    if (w == 0) w = 1;
    if (h == 0) h = 1;
    return (SDL_Rect){(output_w - w) / 2, (output_h - h) / 2, w, h};
}

/* Write the exact nearest-neighbor samples used by the view adapter. The
 * window surface API, unlike SDL_RenderPresent, returns a presentation error. */
static bool blit_scene(SDL_Surface *surface, SDL_Rect dest, const uint8_t *pixels,
                       uint32_t width, uint32_t height)
{
    int bpp = surface->format->BytesPerPixel;
    if (bpp < 2 || bpp > 4) return false;
    uint8_t source[FRAME_BYTES_MAX];
    if (SDL_ConvertPixels((int)width, (int)height, SDL_PIXELFORMAT_RGBA32, pixels, (int)width * 4,
                          surface->format->format, source, (int)width * bpp) < 0 ||
        SDL_LockSurface(surface) < 0) return false;
    uint8_t *row = (uint8_t *)surface->pixels + (size_t)dest.y * surface->pitch + (size_t)dest.x * bpp;
    uint32_t previous = UINT32_MAX;
    for (int y = 0; y < dest.h; ++y) {
        uint32_t sy = (uint32_t)((int64_t)y * height / dest.h);
        if (sy == previous) {
            memcpy(row, row - surface->pitch, (size_t)dest.w * bpp);
        } else {
            for (int x = 0; x < dest.w; ++x) {
                size_t sx = (size_t)((int64_t)x * width / dest.w);
                memcpy(row + (size_t)x * bpp, source + (sy * width + sx) * bpp, (size_t)bpp);
            }
            previous = sy;
        }
        if (y + 1 < dest.h) row += surface->pitch;
    }
    SDL_UnlockSurface(surface);
    return true;
}

static bool draw_scene(SDL_Window *window, const uint8_t *pixels, uint32_t w, uint32_t h,
                       const uint8_t *evidence, size_t evidence_len, scene_view_t *view)
{
    SDL_Surface *surface = SDL_GetWindowSurface(window);
    if (!surface || surface->w <= 0 || surface->h <= 0) return false;
    int output_w = surface->w, output_h = surface->h;
    int window_w, window_h;
    SDL_GetWindowSize(window, &window_w, &window_h);
    SDL_Rect dest = {0};
    if (SDL_FillRect(surface, NULL, SDL_MapRGB(surface->format, 0, 0, 0)) < 0) return false;
    if (w && h) {
        dest = scene_viewport(output_w, output_h, w, h);
        if (!blit_scene(surface, dest, pixels, w, h)) return false;
    }
    if (SDL_UpdateWindowSurface(window) < 0) return false;
    if (view && w && h) {
        if (view->latest == UINT64_MAX) {
            view->retired = true;
            return true;
        }
        int current_w, current_h;
        SDL_GetWindowSize(window, &current_w, &current_h);
        uint64_t present = ++view->latest;
        presentation_t *record = &view->recent[present % PRESENTATIONS_MAX];
        if (window_w <= 0 || window_h <= 0 || window_w != current_w || window_h != current_h) {
            window_w = window_h = 0; /* The framebuffer is known; its window transform is not. */
        }
        const uint32_t header[PRESENT_WORDS] = {
            (uint32_t)present, (uint32_t)(present >> 32), w, h, (uint32_t)window_w, (uint32_t)window_h,
            (uint32_t)output_w, (uint32_t)output_h, (uint32_t)dest.x, (uint32_t)dest.y,
            (uint32_t)dest.w, (uint32_t)dest.h, (uint32_t)evidence_len
        };
        memcpy(record->header, header, sizeof header);
        memcpy(record->evidence, evidence, evidence_len);
    }
    return true;
}

static void serve_scene(int fd, int display_fd, int view_fd, SDL_Window *window, window_peer_t *peer)
{
    scene_view_t *view = view_fd < 0 ? NULL : calloc(1, sizeof *view);
    struct pollfd fds[] = {{fd, POLLIN, 0}, {display_fd, POLLIN, 0}, {view ? view_fd : -1, POLLIN, 0}};
    struct { packet_t header; uint8_t body[FRAME_BYTES_MAX + EVIDENCE_MAX]; } frame;
    uint32_t w = 0, h = 0;
    size_t pixels_len = 0, evidence_len = 0;
    for (;;) {
        if (poll(fds, 3, 16) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (fds[1].revents & (POLLERR | POLLHUP | POLLNVAL)) break;
        SDL_PumpEvents();
        if (fds[0].revents) {
            if (!(fds[0].revents & POLLIN) || (fds[0].revents & (POLLERR | POLLHUP))) break;
            ssize_t n = recv(fd, &frame, sizeof frame, MSG_TRUNC);
            if (n < 0 && (errno == EAGAIN || errno == EINTR)) continue;
            if (!n) break;
            if (n < (ssize_t)sizeof frame.header || frame.header[0] != SCENE_FRAME) {
                (void)send_event(fd, WINDOW_ERROR, EPROTO, 0);
                break;
            }
            w = frame.header[1];
            h = frame.header[2];
            bool valid_size = w && w <= FRAME_DIM_MAX && h && h <= FRAME_DIM_MAX;
            pixels_len = valid_size ? w * h * 4u : 0;
            size_t body_len = (size_t)n - sizeof frame.header;
            if (!valid_size || body_len < pixels_len || body_len - pixels_len > EVIDENCE_MAX) {
                (void)send_event(fd, WINDOW_ERROR, EPROTO, 0);
                break;
            }
            evidence_len = view ? body_len - pixels_len : 0;
            (void)SDL_AtomicSet(&peer->redraw, 1);
        }
        if (SDL_AtomicSet(&peer->redraw, 0) &&
            !draw_scene(window, frame.body, w, h, frame.body + pixels_len, evidence_len, view)) {
            fprintf(stderr, "window SDL present: %s\n", SDL_GetError());
            (void)send_event(fd, WINDOW_ERROR, EIO, 0);
            break;
        }
        if (fds[2].revents &&
            (!(fds[2].revents & POLLIN) || !send_presentation(view_fd, view))) {
            free(view);
            view = NULL;
            evidence_len = 0;
            fds[2].fd = -1;
            (void)shutdown(view_fd, SHUT_RDWR);
        }
    }
    free(view);
}
