/* SDL runs in the separate display process, never on a cell stack. */
#include "agentlang_resource.h"
#include "agentlang_host_base.h"
#include "agentlang_guard.h"
#include "agentlang_native.h"
#define AL_WINDOW_FN AL_SERVICE static inline
#include "frame.h"
#ifdef __linux__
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

#define AL_RESOURCE_WINDOW 0x57494e01u
/* Frame bytes copied between two checks for a cooperative interruption. */
#define AL_WINDOW_COPY_CHUNK (UINT64_C(1) << 20)

static struct sockaddr_un window_address;
static socklen_t window_address_len;
static uint64_t window_capacity;

__attribute__((constructor)) static void window_init_address(void)
{
    const char *path = getenv("AGENTLANG_WINDOW_SOCKET");
    const char *dir = getenv("XDG_RUNTIME_DIR");
    const char suffix[] = "/agentlang-window.sock";
    size_t n;
    /* An unusable budget leaves the default rather than disabling windows. */
    window_capacity = al_window_capacity(
        al_window_parse_budget(getenv("AGENTLANG_WINDOW_FRAME_BUDGET"), AL_WINDOW_BUDGET_DEFAULT));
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

/* A new, sealed arena for one window: its header names the protocol and the
 * ring capacity; all other fields start at zero. */
AL_SERVICE static long window_arena(void)
{
    long arena = syscall(SYS_memfd_create, "agentlang-window-frames", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (arena < 0) return -1;
    const struct { uint32_t magic, protocol; uint64_t capacity; } header = {
        AL_WINDOW_ARENA_MAGIC, AL_WINDOW_PROTOCOL, window_capacity};
    _Static_assert(sizeof header == offsetof(al_window_arena_t, seq), "arena header prefix");
    if (syscall(SYS_ftruncate, arena, (off_t)(AL_WINDOW_ARENA_HEADER + window_capacity)) < 0 ||
        syscall(SYS_pwrite64, arena, &header, sizeof header, (off_t)0) != (long)sizeof header ||
        syscall(SYS_fcntl, arena, F_ADD_SEALS, AL_WINDOW_ARENA_SEALS) < 0) {
        (void)syscall(SYS_close, arena);
        return -1;
    }
    return arena;
}

/* Checks the provider's uid on a new connection; returns the socket or -1. */
__attribute__((noinline)) AL_SERVICE static long window_connect(void)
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

AL_SERVICE static al_handle_t al_window_open(al_ctx_t *ctx, uint32_t width, uint32_t height)
{
    if (!window_address_len || !window_capacity || !width || width > 0xffffffu || !height || height > 0xffffffu)
        return (al_handle_t){0};
    long arena = window_arena();
    if (arena < 0) return (al_handle_t){0};
    long fd = window_connect();
    if (fd < 0) {
        (void)syscall(SYS_close, arena);
        return (al_handle_t){0};
    }
    /* The message header lives in the resource table's scratch, not on the cell stack. */
    al_resources_t *table = ((al_ctx_host_t *)ctx->host)->resources;
    const int passed = (int)arena;
    _Static_assert(CMSG_SPACE(sizeof passed) <= sizeof table->process_scratch.control, "scratch holds one descriptor");
    al_window_open_msg_t request = {AL_WINDOW_OPEN, width, height, AL_WINDOW_PROTOCOL};
    table->process_scratch.vec = (struct iovec){&request, sizeof request};
    table->process_scratch.msg = (struct msghdr){
        .msg_iov = &table->process_scratch.vec, .msg_iovlen = 1,
        .msg_control = table->process_scratch.control, .msg_controllen = CMSG_SPACE(sizeof passed)};
    struct cmsghdr *c = CMSG_FIRSTHDR(&table->process_scratch.msg);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(sizeof passed);
    memcpy(CMSG_DATA(c), &passed, sizeof passed);
    if (syscall(SYS_sendmsg, fd, &table->process_scratch.msg, MSG_DONTWAIT | MSG_NOSIGNAL) !=
        (long)sizeof request) {
        (void)syscall(SYS_close, fd);
        (void)syscall(SYS_close, arena);
        return (al_handle_t){0};
    }
    return al_resource_adopt_aux(ctx, AL_RESOURCE_WINDOW, (int)fd, (int)arena);
}

AL_SERVICE static int64_t al_window_next(al_ctx_t *ctx, al_handle_t h)
{
    int fd = al_resource_fd(ctx, AL_RESOURCE_WINDOW, h);
    if (fd < 0) return -EBADF;
    uint32_t event[3];
    long n = syscall(SYS_recvfrom, fd, event, sizeof event, MSG_DONTWAIT | MSG_TRUNC, NULL, NULL);
    if (n < 0) return -(int64_t)errno;
    if (!n) return -EPIPE;
    if (n != (long)sizeof event || event[0] < 1 || event[0] > 5 ||
        event[1] > 0xffffffu || event[2] > 0xffffffu ||
        (event[0] != 3 && event[2] != 0) ||
        (event[0] == 3 && (!event[1] || !event[2])) ||
        (event[0] == 4 && event[1] != 0) || (event[0] == 5 && !event[1]))
        return -EPROTO;
    return (int64_t)(((uint64_t)event[0] << 48) | ((uint64_t)event[1] << 24) | event[2]);
}

AL_SERVICE static void window_unmap(void *addr, uint64_t len)
{
    if (addr) (void)syscall(SYS_munmap, addr, (size_t)len);
}

AL_SERVICE static void *window_map(int fd, uint64_t offset, uint64_t len, int flags)
{
    long addr = syscall(SYS_mmap, NULL, (size_t)len, PROT_READ | PROT_WRITE, MAP_SHARED | flags, fd,
                        (off_t)offset);
    return addr == -1 ? NULL : (void *)addr; /* syscall() reports failure as -1 */
}

/* The socket's poll events now, or a negative errno. */
__attribute__((noinline)) AL_SERVICE static long window_ready(int fd)
{
    struct pollfd ready = {fd, POLLOUT, 0};
    return syscall(SYS_poll, &ready, 1, 0) < 0 ? -(long)errno : ready.revents;
}

/* Queues one frame descriptor: 0 or a negative errno. Out of line, so that
 * the message is not part of al_window_present's frame. */
__attribute__((noinline)) AL_SERVICE static long window_send(int fd, uint32_t width, uint32_t height, uint64_t seq,
                                                             uint64_t offset, uint64_t length)
{
    const al_window_frame_msg_t frame = {AL_WINDOW_FRAME, width, height, width * 4u, seq, offset, length};
    long n = syscall(SYS_sendto, fd, &frame, sizeof frame, MSG_DONTWAIT | MSG_NOSIGNAL, NULL, 0);
    if (n < 0) return errno == ECONNRESET || errno == ENOTCONN ? -EPIPE : -(long)errno;
    return n == (long)sizeof frame ? 0 : -EIO;
}

/* Copies the whole frame into ring space and queues its descriptor; nothing
 * is published unless every step succeeds. The copy polls for a cooperative
 * interruption, which unmaps everything before the trap (§7.4). */
AL_SERVICE static int64_t al_window_present(al_ctx_t *ctx, al_handle_t h, const al_bytes_t *pixels,
                                            uint32_t width, uint32_t height)
{
    int fd = al_resource_fd(ctx, AL_RESOURCE_WINDOW, h);
    if (fd < 0) return -EBADF;
    const int64_t checked = al_window_geometry(width, height);
    if (checked < 0) return checked;
    const uint64_t length = (uint64_t)checked;
    if (pixels->len != length) return -EINVAL;
    int arena = al_resource_aux_fd(ctx, AL_RESOURCE_WINDOW, h);
    if (arena < 0) return -EBADF;

    const long ready = window_ready(fd);
    if (ready < 0) return ready;
    if (ready & (POLLHUP | POLLERR | POLLNVAL)) return -EPIPE;
    /* The sealed arena size, not a shared field, gives the ring capacity. */
    long arena_size = syscall(SYS_lseek, arena, (off_t)0, SEEK_END);
    if (arena_size < 0) return -(int64_t)errno;
    if ((uint64_t)arena_size < AL_WINDOW_ARENA_HEADER) return -EPROTO;
    const uint64_t capacity = (uint64_t)arena_size - AL_WINDOW_ARENA_HEADER;
    const uint64_t size = al_window_round(length);
    if (size > capacity) return -ENOSPC;
    if (!(ready & POLLOUT)) return -EAGAIN;

    al_window_arena_t *header = window_map(arena, 0, AL_WINDOW_ARENA_HEADER, 0);
    if (!header) return -ENOMEM;
    const uint64_t seq = header->seq;
    const uint64_t done = atomic_load_explicit(&header->done, memory_order_acquire);
    int64_t result = al_window_reserve(header->slots, capacity, seq, done, size);
    const uint64_t offset = result < 0 ? 0 : (uint64_t)result;
    if (result > 0) result = 0;
    unsigned char *ring = NULL;
    if (!result && seq == UINT64_MAX) result = -EOVERFLOW;
    /* Back the space before writing it: an allocation failure is an errno,
     * never a fault on the cell thread. */
    if (!result && syscall(SYS_fallocate, arena, 0, (off_t)(AL_WINDOW_ARENA_HEADER + offset), (off_t)size) < 0)
        result = -ENOMEM;
    if (!result && !(ring = window_map(arena, AL_WINDOW_ARENA_HEADER + offset, size, MAP_POPULATE)))
        result = -ENOMEM;
    for (uint64_t at = 0; !result && at < length;) {
        if (atomic_load_explicit(&ctx->poll, memory_order_relaxed)) {
            window_unmap(ring, size);
            window_unmap(header, AL_WINDOW_ARENA_HEADER);
            al_guard_safepoint(ctx, AL_GUARD_DISPATCH_SITE);
            return -EAGAIN; /* not reached: a set poll flag traps */
        }
        const uint64_t chunk = length - at < AL_WINDOW_COPY_CHUNK ? length - at : AL_WINDOW_COPY_CHUNK;
        memcpy(ring + at, pixels->data + at, (size_t)chunk);
        at += chunk;
    }
    window_unmap(ring, size);
    if (!result) result = window_send(fd, width, height, seq + 1, offset, length);
    if (!result) {
        /* Queued: record the space, which stays reserved until done passes seq + 1. */
        header->slots[(seq + 1) % AL_WINDOW_SLOTS] = (al_window_slot_t){offset, size};
        header->seq = seq + 1;
    }
    window_unmap(header, AL_WINDOW_ARENA_HEADER);
    return result;
}

AL_SERVICE static int64_t al_window_watch(al_ctx_t *ctx, al_handle_t h, uint64_t id)
{
    return al_resources_poll_watch(ctx, AL_RESOURCE_WINDOW, h, id, POLLIN);
}

AL_SERVICE static bool al_window_close(al_ctx_t *ctx, al_handle_t h)
{
    return al_resource_close(ctx, AL_RESOURCE_WINDOW, h);
}
#else
AL_SERVICE static al_handle_t al_window_open(al_ctx_t *ctx, uint32_t width, uint32_t height)
{ (void)ctx; (void)width; (void)height; return (al_handle_t){0}; }
AL_SERVICE static int64_t al_window_next(al_ctx_t *ctx, al_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
AL_SERVICE static int64_t al_window_present(al_ctx_t *ctx, al_handle_t h, const al_bytes_t *pixels,
                                            uint32_t width, uint32_t height)
{ (void)ctx; (void)h; (void)pixels; (void)width; (void)height; return -EBADF; }
AL_SERVICE static int64_t al_window_watch(al_ctx_t *ctx, al_handle_t h, uint64_t id)
{ (void)ctx; (void)h; (void)id; return -EBADF; }
AL_SERVICE static bool al_window_close(al_ctx_t *ctx, al_handle_t h)
{ (void)ctx; (void)h; return false; }
#endif
