/* SDL runs in the separate display process, never on a cell stack. */
#include "zorn_resource.h"
#include "zorn_host_base.h"
#include "zorn_guard.h"
#include "zorn_native.h"
#include "zorn_capture.h"
#define ZORN_WINDOW_FN ZORN_SERVICE static inline
#include "frame.h"
#ifdef __linux__
#include <limits.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/uio.h>
#ifndef SO_PEERCRED
#define SO_PEERCRED 17
#endif
#ifndef MAP_POPULATE
#if defined(__x86_64__) || defined(__aarch64__)
#define MAP_POPULATE 0x8000
#else
#define MAP_POPULATE 0
#endif
#endif

#define ZORN_RESOURCE_WINDOW 0x57494e01u
/* Frame bytes copied between two checks for a cooperative interruption. */
#define ZORN_WINDOW_COPY_CHUNK (UINT64_C(1) << 20)

static struct sockaddr_un window_address;
static socklen_t window_address_len;
static uint64_t window_capacity;
static int window_observation_fd = -1;
static int window_capture_descriptor = -1;
static _Atomic(void *) window_observed_resources;
static _Atomic uint64_t window_observed_handle;
static atomic_flag window_observation_lock = ATOMIC_FLAG_INIT;

__attribute__((constructor)) static void window_init_address(void)
{
    const char *path = getenv("ZORN_WINDOW_SOCKET");
    const char *dir = getenv("XDG_RUNTIME_DIR");
    const char suffix[] = "/zorn-window.sock";
    size_t n;
    const char *observation = getenv("ZORN_WINDOW_OBSERVATION_FD");
    const char *capture = getenv("ZORN_WINDOW_CAPTURE_FD");
    if (capture && *capture) {
        char *end;
        errno = 0;
        long value = strtol(capture, &end, 10);
        if (!errno && end != capture && !*end && value >= 0 && value <= INT_MAX) {
            int fd = (int)value;
            struct stat st;
            int seals = fcntl(fd, F_GET_SEALS);
            if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) &&
                st.st_size == 128 + ZORN_CAPTURE_META_MAX + ZORN_CAPTURE_PLANE_MAX &&
                seals >= 0 && (seals & (F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL)) ==
                    (F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL) &&
                fcntl(fd, F_SETFD, FD_CLOEXEC) == 0)
                window_capture_descriptor = fd;
        }
    }
    (void)unsetenv("ZORN_WINDOW_CAPTURE_FD");
    if (observation && *observation) {
        char *end;
        errno = 0;
        long value = strtol(observation, &end, 10);
        if (!errno && end != observation && !*end && value >= 0 && value <= INT_MAX) {
            int fd = (int)value, type = 0;
            socklen_t len = sizeof type;
            struct sockaddr_un peer;
            socklen_t peer_len = sizeof peer;
            if (getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &len) == 0 && len == sizeof type &&
                type == SOCK_SEQPACKET && getpeername(fd, (struct sockaddr *)&peer, &peer_len) == 0 &&
                peer.sun_family == AF_UNIX && fcntl(fd, F_SETFD, FD_CLOEXEC) == 0)
                window_observation_fd = fd;
        }
    }
    (void)unsetenv("ZORN_WINDOW_OBSERVATION_FD");
    /* An unusable budget leaves the default rather than disabling windows. */
    window_capacity = zorn_window_capacity(
        zorn_window_parse_budget(getenv("ZORN_WINDOW_FRAME_BUDGET"), ZORN_WINDOW_BUDGET_DEFAULT));
    window_address.sun_family = AF_UNIX;
    if (path && *path) {
        n = strlen(path);
        if (path[0] != '/' || n >= sizeof window_address.sun_path) return;
        memcpy(window_address.sun_path, path, n + 1);
    } else {
        if (!dir || dir[0] != '/') return;
        n = strlen(dir);
        if (n + sizeof suffix > sizeof window_address.sun_path) return;
        memcpy(window_address.sun_path, dir, n);
        memcpy(window_address.sun_path + n, suffix, sizeof suffix);
        n += sizeof suffix - 1;
    }
    window_address_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + n + 1);
}

int zorn_window_capture_fd(void) { return window_capture_descriptor; }

ZORN_SERVICE bool zorn_window_capture_matches(void *resources, zorn_handle_t h)
{
    uint64_t token = ((uint64_t)h.gen << 32) | h.index;
    if (atomic_load_explicit(&window_observed_resources, memory_order_acquire) != resources ||
        atomic_load_explicit(&window_observed_handle, memory_order_relaxed) != token ||
        !zorn_resource_token(h)) return false;
    zorn_resources_t *table = resources;
    unsigned index = h.index - ZORN_RESOURCE_INDEX_BASE;
    if (index >= table->high) return false;
    zorn_resource_slot_t *slot = &table->slots[index];
    return slot->kind == ZORN_RESOURCE_WINDOW && slot->gen == h.gen && !slot->closing;
}

ZORN_SERVICE void zorn_window_capture_forget(void *resources)
{
    void *expected = resources;
    (void)atomic_compare_exchange_strong_explicit(&window_observed_resources, &expected, NULL,
                                                   memory_order_acq_rel, memory_order_relaxed);
}

bool zorn_window_observation_watermark(void *resources, uint64_t *sequence)
{
    if (window_capture_descriptor < 0 || fcntl(window_capture_descriptor, F_GETFD) < 0 ||
        atomic_load_explicit(&window_observed_resources, memory_order_acquire) != resources)
        return false;
    uint64_t token = atomic_load_explicit(&window_observed_handle, memory_order_relaxed);
    zorn_handle_t h = {(uint32_t)token, (uint32_t)(token >> 32)};
    zorn_resources_t *table = resources;
    unsigned index = h.index - ZORN_RESOURCE_INDEX_BASE;
    if (!zorn_resource_token(h) || index >= table->high) return false;
    zorn_resource_slot_t *slot = &table->slots[index];
    if (slot->kind != ZORN_RESOURCE_WINDOW || slot->gen != h.gen || slot->closing ||
        slot->fd < 0 || slot->aux_fd < 0) return false;
    struct pollfd ready = {slot->fd, 0, 0};
    if (poll(&ready, 1, 0) < 0 || (ready.revents & (POLLHUP | POLLERR | POLLNVAL))) return false;
    return pread(slot->aux_fd, sequence, sizeof(*sequence), offsetof(zorn_window_arena_t, seq)) ==
           (ssize_t)sizeof(*sequence);
}

/* A new, sealed arena for one window: its header names the protocol and the
 * ring capacity; all other fields start at zero. */
ZORN_SERVICE static long window_arena(void)
{
    long arena = syscall(SYS_memfd_create, "zorn-window-frames", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (arena < 0) return -1;
    const struct { uint32_t magic, protocol; uint64_t capacity; } header = {
        ZORN_WINDOW_ARENA_MAGIC, ZORN_WINDOW_PROTOCOL, window_capacity};
    _Static_assert(sizeof header == offsetof(zorn_window_arena_t, seq), "arena header prefix");
    if (syscall(SYS_ftruncate, arena, (off_t)(ZORN_WINDOW_ARENA_HEADER + window_capacity)) < 0 ||
        syscall(SYS_pwrite64, arena, &header, sizeof header, (off_t)0) != (long)sizeof header ||
        syscall(SYS_fcntl, arena, F_ADD_SEALS, ZORN_WINDOW_ARENA_SEALS) < 0) {
        (void)syscall(SYS_close, arena);
        return -1;
    }
    return arena;
}

/* Checks the provider's uid on a new connection; returns the socket or -1. */
__attribute__((noinline)) ZORN_SERVICE static long window_connect(void)
{
    long fd = syscall(SYS_socket, AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct { pid_t pid; uid_t uid; gid_t gid; } peer;
    socklen_t peer_len = sizeof peer;
    if (syscall(SYS_connect, fd, &window_address, window_address_len) < 0 ||
        syscall(SYS_getsockopt, fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len) < 0 ||
        peer_len != sizeof peer || peer.uid != (uid_t)syscall(SYS_geteuid)) {
        (void)syscall(SYS_close, fd);
        return -1;
    }
    return fd;
}

ZORN_SERVICE static zorn_handle_t zorn_window_open(zorn_ctx_t *ctx, uint32_t width, uint32_t height)
{
    if (!window_address_len || !window_capacity || !width || width > 0xffffffu || !height || height > 0xffffffu)
        return (zorn_handle_t){0};
    long arena = window_arena();
    if (arena < 0) return (zorn_handle_t){0};
    long fd = window_connect();
    if (fd < 0) {
        (void)syscall(SYS_close, arena);
        return (zorn_handle_t){0};
    }
    /* The message header lives in the resource table's scratch, not on the cell stack. */
    zorn_resources_t *table = ((zorn_ctx_host_t *)ctx->host)->resources;
    while (atomic_flag_test_and_set_explicit(&window_observation_lock, memory_order_acquire)) {}
    const int passed = (int)arena;
    size_t passed_size = (window_observation_fd >= 0 ? 2u : 1u) * sizeof(int);
    _Static_assert(CMSG_SPACE(2 * sizeof(int)) <= sizeof table->process_scratch.control, "scratch holds descriptors");
    zorn_window_open_msg_t request = {window_observation_fd >= 0 ? ZORN_WINDOW_OBSERVED_OPEN : ZORN_WINDOW_OPEN,
                                     width, height, ZORN_WINDOW_PROTOCOL};
    table->process_scratch.vec = (struct iovec){&request, sizeof request};
    table->process_scratch.msg = (struct msghdr){
        .msg_iov = &table->process_scratch.vec, .msg_iovlen = 1,
        .msg_control = table->process_scratch.control, .msg_controllen = CMSG_SPACE(passed_size)};
    struct cmsghdr *c = CMSG_FIRSTHDR(&table->process_scratch.msg);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(passed_size);
    memcpy(CMSG_DATA(c), &passed, sizeof passed);
    if (window_observation_fd >= 0)
        memcpy(CMSG_DATA(c) + sizeof passed, &window_observation_fd, sizeof window_observation_fd);
    long sent = syscall(SYS_sendmsg, fd, &table->process_scratch.msg, MSG_DONTWAIT | MSG_NOSIGNAL);
    bool observed = sent == (long)sizeof request && window_observation_fd >= 0;
    if (observed) {
        (void)syscall(SYS_close, window_observation_fd);
        window_observation_fd = -1;
    }
    atomic_flag_clear_explicit(&window_observation_lock, memory_order_release);
    if (sent !=
        (long)sizeof request) {
        (void)syscall(SYS_close, fd);
        (void)syscall(SYS_close, arena);
        return (zorn_handle_t){0};
    }
    zorn_handle_t handle = zorn_resource_adopt_aux(ctx, ZORN_RESOURCE_WINDOW, (int)fd, (int)arena);
    if (observed && handle.gen) {
        atomic_store_explicit(&window_observed_handle, ((uint64_t)handle.gen << 32) | handle.index,
                              memory_order_relaxed);
        atomic_store_explicit(&window_observed_resources, table, memory_order_release);
    }
    return handle;
}

ZORN_SERVICE static int64_t zorn_window_next(zorn_ctx_t *ctx, zorn_handle_t h)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_WINDOW, h);
    if (fd < 0) return -EBADF;
    uint32_t event[3];
    long n = syscall(SYS_recvfrom, fd, event, sizeof event, MSG_DONTWAIT | MSG_TRUNC, NULL, NULL);
    /* A reset can precede packets queued before the provider closed. */
    if (n < 0 && errno == ECONNRESET)
        n = syscall(SYS_recvfrom, fd, event, sizeof event, MSG_DONTWAIT | MSG_TRUNC, NULL, NULL);
    if (n < 0) return errno == ECONNRESET || errno == ENOTCONN ? -EPIPE : -(int64_t)errno;
    if (!n) return -EPIPE;
    if (n != (long)sizeof event || event[0] < ZORN_WINDOW_PRESS || event[0] > ZORN_WINDOW_RELATIVE_RESULT ||
        event[1] > 0xffffffu || event[2] > 0xffffffu ||
        (event[0] <= ZORN_WINDOW_ERROR && event[0] != ZORN_WINDOW_RESIZE && event[2] != 0) ||
        (event[0] == ZORN_WINDOW_RESIZE && (!event[1] || !event[2])) ||
        (event[0] == ZORN_WINDOW_CLOSE && event[1] != 0) ||
        (event[0] == ZORN_WINDOW_ERROR && !event[1]) ||
        ((event[0] == ZORN_WINDOW_BUTTON_PRESS || event[0] == ZORN_WINDOW_BUTTON_RELEASE) &&
         (!event[1] || event[1] > UINT8_MAX || event[2] != 0)) ||
        (event[0] == ZORN_WINDOW_RELATIVE_RESULT && event[1] > 1))
        return -EPROTO;
    return (int64_t)(((uint64_t)event[0] << 48) | ((uint64_t)event[1] << 24) | event[2]);
}

ZORN_SERVICE static int64_t zorn_window_relative(zorn_ctx_t *ctx, zorn_handle_t h, bool enabled)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_WINDOW, h);
    if (fd < 0) return -EBADF;
    const zorn_window_relative_msg_t request = {ZORN_WINDOW_SET_RELATIVE, enabled ? 1u : 0u};
    long n = syscall(SYS_sendto, fd, &request, sizeof request, MSG_DONTWAIT | MSG_NOSIGNAL, NULL, 0);
    if (n < 0) return errno == ECONNRESET || errno == ENOTCONN ? -EPIPE : -(int64_t)errno;
    return n == (long)sizeof request ? 0 : -EIO;
}

ZORN_SERVICE static void window_unmap(void *addr, uint64_t len)
{
    if (addr) (void)syscall(SYS_munmap, addr, (size_t)len);
}

ZORN_SERVICE static void *window_map(int fd, uint64_t offset, uint64_t len, int flags)
{
    long addr = syscall(SYS_mmap, NULL, (size_t)len, PROT_READ | PROT_WRITE, MAP_SHARED | flags, fd,
                        (off_t)offset);
    return addr == -1 ? NULL : (void *)addr; /* syscall() reports failure as -1 */
}

/* The socket's poll events now, or a negative errno. */
__attribute__((noinline)) ZORN_SERVICE static long window_ready(int fd)
{
    struct pollfd ready = {fd, POLLOUT, 0};
    return ZORN_SYS_POLL(&ready, 1, 0) < 0 ? -(long)errno : ready.revents;
}

/* Queues one frame descriptor: 0 or a negative errno. Out of line, so that
 * the message is not part of zorn_window_present's frame. */
__attribute__((noinline)) ZORN_SERVICE static long window_send(int fd, uint32_t width, uint32_t height, uint64_t seq,
                                                             uint64_t offset, uint64_t length)
{
    const zorn_window_frame_msg_t frame = {ZORN_WINDOW_FRAME, width, height, width * 4u, seq, offset, length};
    long n = syscall(SYS_sendto, fd, &frame, sizeof frame, MSG_DONTWAIT | MSG_NOSIGNAL, NULL, 0);
    if (n < 0) return errno == ECONNRESET || errno == ENOTCONN ? -EPIPE : -(long)errno;
    return n == (long)sizeof frame ? 0 : -EIO;
}

ZORN_SERVICE static bool capture_text(zorn_capture_t *c, zorn_capture_text_t *out, const zorn_bytes_t *s)
{
    if (s->len > s->cap || (s->len && !s->data) || s->len > ZORN_CAPTURE_TEXT_MAX - c->text_len)
        return false;
    out->start = c->text_len;
    out->len = s->len;
    if (s->len) memcpy(c->text + c->text_len, s->data, s->len);
    c->text_len += s->len;
    return true;
}

__attribute__((noinline)) ZORN_SERVICE static void capture_submitted(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *pixels,
                                           uint32_t width, uint32_t height, uint64_t seq)
{
    zorn_capture_t *c = zorn_capture_active;
    if (!c) return;
    zorn_capture_plan_t *p = &c->plan;
    void *resources = ((zorn_ctx_host_t *)ctx->host)->resources;
    if (!zorn_window_capture_matches(resources, h)) return;
    if (c->sequence || resources != p->resources || h.index != p->window.index || h.gen != p->window.gen) {
        c->sequence = UINT64_MAX;
        return;
    }
    c->sequence = UINT64_MAX;
    unsigned char *root = p->root;
    if ((const void *)pixels != root + p->rgba.offset || !width || !height ||
        (uint64_t)width * height > ZORN_CAPTURE_PLANE_MAX / 8u ||
        pixels->len != (uint64_t)width * height * 4u || pixels->len > pixels->cap || !pixels->data)
        return;
    uint64_t fw, fh;
    memcpy(&fw, root + p->width.offset, sizeof fw);
    memcpy(&fh, root + p->height.offset, sizeof fh);
    const zorn_seq_t *ids = (const zorn_seq_t *)(root + p->ids.offset);
    if (fw != width || fh != height || ids->len != (uint64_t)width * height ||
        ids->len > ids->cap || !ids->data) return;
    c->width = width;
    c->height = height;
    c->bytes = pixels->len;
    c->text_len = 0;
    const zorn_bytes_t *names = (const zorn_bytes_t *)(root + p->names.offset);
    for (unsigned i = 0; i < 10; i++)
        if (!capture_text(c, &c->names[i], &names[i])) return;
    for (unsigned i = 0; i < 9; i++) {
        const zorn_capture_object_plan_t *o = &p->objects[i];
        memcpy(&c->mesh[i], root + o->mesh.offset, sizeof(uint32_t));
        memcpy(&c->material[i], root + o->material.offset, sizeof(uint32_t));
        memcpy(c->overrides[i], root + o->override.offset, o->override.size);
    }
    memcpy(c->materials, root + p->materials.offset, p->materials.size);
    const zorn_seq_t *models = (const zorn_seq_t *)(root + p->models.offset);
    const zorn_seq_t *model_names = (const zorn_seq_t *)(root + p->model_names.offset);
    if (models->len > 32 || models->len > models->cap || model_names->len != models->len ||
        model_names->len > model_names->cap || (models->len && (!models->data || !model_names->data)))
        return;
    c->model_count = models->len;
    for (uint32_t i = 0; i < models->len; i++) {
        const unsigned char *model = models->data + (size_t)i * p->model_stride;
        memcpy(&c->models[i].id, model + p->model_id.offset, sizeof(uint32_t));
        memcpy(c->models[i].material, model + p->model_material.offset, p->model_material.size);
        const zorn_bytes_t *name = (const zorn_bytes_t *)model_names->data + i;
        if (!capture_text(c, &c->models[i].name, name)) return;
    }
    for (unsigned plane = 0; plane < 2; plane++) {
        const unsigned char *src = plane ? ids->data : pixels->data;
        unsigned char *dst = c->planes + (size_t)plane * c->bytes;
        for (uint32_t at = 0; at < c->bytes;) {
            if (atomic_load_explicit(&ctx->poll, memory_order_relaxed)) {
                zorn_guard_safepoint(ctx, ZORN_GUARD_DISPATCH_SITE);
                return;
            }
            uint32_t chunk = c->bytes - at < ZORN_WINDOW_COPY_CHUNK ?
                             c->bytes - at : (uint32_t)ZORN_WINDOW_COPY_CHUNK;
            memcpy(dst + at, src + at, chunk);
            at += chunk;
        }
    }
    c->sequence = seq;
}

/* Copies the whole frame into ring space and queues its descriptor; nothing
 * is published unless every step succeeds. The copy polls for a cooperative
 * interruption, which unmaps everything before the trap (§7.4). */
ZORN_SERVICE static int64_t zorn_window_present(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *pixels,
                                            uint32_t width, uint32_t height)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_WINDOW, h);
    if (fd < 0) return -EBADF;
    const int64_t checked = zorn_window_geometry(width, height);
    if (checked < 0) return checked;
    const uint64_t length = (uint64_t)checked;
    if (pixels->len != length) return -EINVAL;
    int arena = zorn_resource_aux_fd(ctx, ZORN_RESOURCE_WINDOW, h);
    if (arena < 0) return -EBADF;

    const long ready = window_ready(fd);
    if (ready < 0) return ready;
    if (ready & (POLLHUP | POLLERR | POLLNVAL)) return -EPIPE;
    /* The sealed arena size, not a shared field, gives the ring capacity. */
    long arena_size = syscall(SYS_lseek, arena, (off_t)0, SEEK_END);
    if (arena_size < 0) return -(int64_t)errno;
    if ((uint64_t)arena_size < ZORN_WINDOW_ARENA_HEADER) return -EPROTO;
    const uint64_t capacity = (uint64_t)arena_size - ZORN_WINDOW_ARENA_HEADER;
    const uint64_t size = zorn_window_round(length);
    if (size > capacity) return -ENOSPC;
    if (!(ready & POLLOUT)) return -EAGAIN;

    zorn_window_arena_t *header = window_map(arena, 0, ZORN_WINDOW_ARENA_HEADER, 0);
    if (!header) return -ENOMEM;
    const uint64_t seq = header->seq;
    const uint64_t done = atomic_load_explicit(&header->done, memory_order_acquire);
    int64_t result = zorn_window_reserve(header->slots, capacity, seq, done, size);
    const uint64_t offset = result < 0 ? 0 : (uint64_t)result;
    if (result > 0) result = 0;
    unsigned char *ring = NULL;
    if (!result && seq == UINT64_MAX) result = -EOVERFLOW;
    /* Back the space before writing it: an allocation failure is an errno,
     * never a fault on the cell thread. */
    if (!result && syscall(SYS_fallocate, arena, 0, (off_t)(ZORN_WINDOW_ARENA_HEADER + offset), (off_t)size) < 0)
        result = -ENOMEM;
    if (!result && !(ring = window_map(arena, ZORN_WINDOW_ARENA_HEADER + offset, size, MAP_POPULATE)))
        result = -ENOMEM;
    for (uint64_t at = 0; !result && at < length;) {
        if (atomic_load_explicit(&ctx->poll, memory_order_relaxed)) {
            window_unmap(ring, size);
            window_unmap(header, ZORN_WINDOW_ARENA_HEADER);
            zorn_guard_safepoint(ctx, ZORN_GUARD_DISPATCH_SITE);
            return -EAGAIN; /* not reached: a set poll flag traps */
        }
        const uint64_t chunk = length - at < ZORN_WINDOW_COPY_CHUNK ? length - at : ZORN_WINDOW_COPY_CHUNK;
        memcpy(ring + at, pixels->data + at, (size_t)chunk);
        at += chunk;
    }
    window_unmap(ring, size);
    if (!result) result = window_send(fd, width, height, seq + 1, offset, length);
    if (!result) {
        /* Queued: record the space, which stays reserved until done passes seq + 1. */
        header->slots[(seq + 1) % ZORN_WINDOW_SLOTS] = (zorn_window_slot_t){offset, size};
        header->seq = seq + 1;
    }
    window_unmap(header, ZORN_WINDOW_ARENA_HEADER);
    if (!result) capture_submitted(ctx, h, pixels, width, height, seq + 1);
    return result;
}

ZORN_SERVICE static int64_t zorn_window_watch(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{
    return zorn_resources_poll_watch(ctx, ZORN_RESOURCE_WINDOW, h, id, POLLIN);
}

ZORN_SERVICE static bool zorn_window_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    void *resources = ((zorn_ctx_host_t *)ctx->host)->resources;
    if (!((zorn_resources_t *)resources)->trial && zorn_window_capture_matches(resources, h))
        zorn_window_capture_forget(resources);
    return zorn_resource_close(ctx, ZORN_RESOURCE_WINDOW, h);
}
#else
int zorn_window_capture_fd(void) { return -1; }
void zorn_window_capture_forget(void *resources) { (void)resources; }
bool zorn_window_capture_matches(void *resources, zorn_handle_t h)
{ (void)resources; (void)h; return false; }
bool zorn_window_observation_watermark(void *resources, uint64_t *sequence)
{ (void)resources; (void)sequence; return false; }
ZORN_SERVICE static zorn_handle_t zorn_window_open(zorn_ctx_t *ctx, uint32_t width, uint32_t height)
{ (void)ctx; (void)width; (void)height; return (zorn_handle_t){0}; }
ZORN_SERVICE static int64_t zorn_window_next(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
ZORN_SERVICE static int64_t zorn_window_relative(zorn_ctx_t *ctx, zorn_handle_t h, bool enabled)
{ (void)ctx; (void)h; (void)enabled; return -EBADF; }
ZORN_SERVICE static int64_t zorn_window_present(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *pixels,
                                            uint32_t width, uint32_t height)
{ (void)ctx; (void)h; (void)pixels; (void)width; (void)height; return -EBADF; }
ZORN_SERVICE static int64_t zorn_window_watch(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{ (void)ctx; (void)h; (void)id; return -EBADF; }
ZORN_SERVICE static bool zorn_window_close(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return false; }
#endif
