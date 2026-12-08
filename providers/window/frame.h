/* Private frame transport between the window imports (client.inc, on the cell
 * stack) and the display process (window.c), DESIGN §10.6.17 (A89).
 *
 * Each window connection owns one arena: a sealed memfd whose size cannot
 * change, created by the host and passed once with the open request. Its first
 * ZORN_WINDOW_ARENA_HEADER bytes hold zorn_window_arena_t; the rest is a ring of
 * frame payloads whose capacity is the window's configured in-flight budget.
 *
 * A frame is copied whole into free ring space and then announced with one
 * fixed-size zorn_window_frame_msg_t on the SOCK_SEQPACKET connection, so no
 * socket packet grows with the frame and no pointer into the caller's buffer
 * survives the call. Opening is asynchronous: the host may queue frames
 * before the provider has taken the open request, and their descriptors wait
 * behind it on the connection. The provider consumes frames strictly in
 * sequence from 1 and publishes the last consumed sequence number in `done`;
 * the host reuses the space of every frame up to `done`. Everything a window
 * holds is released with its two descriptors: closing them (close, rollback,
 * host or provider death) frees the queued payloads exactly once.
 *
 * Only the host writes the ring and its client fields; only the provider
 * writes `done`. Neither trusts what the other writes: the provider checks
 * every descriptor against its own sequence and the sealed arena size, and the
 * host checks `done` and its slot records before using them. */
#ifndef ZORN_WINDOW_FRAME_H
#define ZORN_WINDOW_FRAME_H

#include <errno.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Qualifier of the shared functions below. The host defines it before the
 * include so that, like every service, they stay uninstrumented in sanitizer
 * builds (zorn_native.h, ZORN_SERVICE). */
#ifndef ZORN_WINDOW_FN
#define ZORN_WINDOW_FN static inline
#endif

/* A private protocol change increments this; a peer of another version is
 * refused with EPROTO, never served with a reinterpreted request. Version 1
 * was the single-packet frame of A78. */
#define ZORN_WINDOW_PROTOCOL UINT32_C(3)
#define ZORN_WINDOW_ARENA_MAGIC UINT32_C(0x4657525A) /* "ZRWF" */
/* Ring offsets, slot sizes and the header are multiples of 64 KiB, a multiple
 * of every Linux page size, so a frame's range can be mapped on its own. */
#define ZORN_WINDOW_ALIGN UINT64_C(65536)
#define ZORN_WINDOW_ARENA_HEADER ZORN_WINDOW_ALIGN
/* At most this many frames are queued per window; one more is -EAGAIN. */
#define ZORN_WINDOW_SLOTS 32u
/* Defaults of ZORN_WINDOW_FRAME_BUDGET (host, per window) and
 * ZORN_WINDOW_PROVIDER_BUDGET (provider, all windows together). */
#define ZORN_WINDOW_BUDGET_DEFAULT (UINT64_C(256) << 20)
#define ZORN_WINDOW_PROVIDER_BUDGET_DEFAULT (UINT64_C(4) << 30)
/* Larger configured budgets are refused, so no size or offset arithmetic below
 * can overflow 64 bits. */
#define ZORN_WINDOW_BUDGET_MAX (UINT64_C(1) << 40)

/* Linux UAPI values, for C17 translation units without _GNU_SOURCE. */
#ifndef F_ADD_SEALS
#define F_ADD_SEALS 1033
#endif
#ifndef F_GET_SEALS
#define F_GET_SEALS 1034
#endif
#ifndef F_SEAL_SEAL
#define F_SEAL_SEAL 0x0001
#endif
#ifndef F_SEAL_SHRINK
#define F_SEAL_SHRINK 0x0002
#endif
#ifndef F_SEAL_GROW
#define F_SEAL_GROW 0x0004
#endif
#ifndef MFD_CLOEXEC
#define MFD_CLOEXEC 0x0001u
#endif
#ifndef MFD_ALLOW_SEALING
#define MFD_ALLOW_SEALING 0x0002u
#endif
/* A sealed size keeps every mapping of the arena backed: neither side can
 * make the other fault by truncating it. */
#define ZORN_WINDOW_ARENA_SEALS (F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW)

enum {
    ZORN_WINDOW_OPEN, ZORN_WINDOW_PRESS, ZORN_WINDOW_RELEASE, ZORN_WINDOW_RESIZE, ZORN_WINDOW_CLOSE,
    ZORN_WINDOW_ERROR, ZORN_WINDOW_FRAME, ZORN_WINDOW_SET_RELATIVE, ZORN_WINDOW_OBSERVED_OPEN = 9
};
enum {
    ZORN_WINDOW_MOTION = 6, ZORN_WINDOW_REL_MOTION, ZORN_WINDOW_BUTTON_PRESS,
    ZORN_WINDOW_BUTTON_RELEASE, ZORN_WINDOW_WHEEL, ZORN_WINDOW_RELATIVE_RESULT
};
typedef struct {
    uint32_t type, enabled;
} zorn_window_relative_msg_t;

_Static_assert(sizeof(zorn_window_relative_msg_t) == 8, "window relative message layout");

/* Host to provider, once, carrying the arena descriptor as SCM_RIGHTS. */
typedef struct {
    uint32_t type, width, height, protocol;
} zorn_window_open_msg_t;

/* Host to provider, once per frame, without descriptors. */
typedef struct {
    uint32_t type, width, height, stride;
    uint64_t seq;    /* 1 for the first frame of the connection, then consecutive */
    uint64_t offset; /* ring offset of the first pixel byte */
    uint64_t length; /* height * stride, exactly */
} zorn_window_frame_msg_t;

typedef struct {
    uint64_t offset, size; /* size is the aligned length the frame occupies */
} zorn_window_slot_t;

typedef struct {
    uint32_t magic, protocol;
    uint64_t capacity;                       /* ring bytes after the header */
    uint64_t seq;                            /* host: last sequence number queued */
    zorn_window_slot_t slots[ZORN_WINDOW_SLOTS]; /* host: ring space of seq % ZORN_WINDOW_SLOTS */
    _Alignas(64) _Atomic uint64_t done;      /* provider: last sequence number consumed */
} zorn_window_arena_t;

_Static_assert(sizeof(zorn_window_open_msg_t) == 16, "window open message layout");
_Static_assert(sizeof(zorn_window_frame_msg_t) == 40, "window frame message layout");
_Static_assert(sizeof(zorn_window_arena_t) <= ZORN_WINDOW_ARENA_HEADER, "window arena header fits");
/* Tests outside C (tests/e2e/linux-language/frame-transport.sh) read seq and done at these offsets. */
_Static_assert(offsetof(zorn_window_arena_t, seq) == 16 && offsetof(zorn_window_arena_t, slots) == 24 &&
               offsetof(zorn_window_arena_t, done) == 576, "window arena field offsets");
/* Both processes map the same `done`; it must not depend on a process-local lock. */
_Static_assert(ATOMIC_LONG_LOCK_FREE == 2 && sizeof(uint64_t) == sizeof(long), "lock-free shared counter");

ZORN_WINDOW_FN uint64_t zorn_window_round(uint64_t n)
{
    return (n + ZORN_WINDOW_ALIGN - 1) / ZORN_WINDOW_ALIGN * ZORN_WINDOW_ALIGN;
}

/* The ring capacity for a configured budget, or 0 if the budget is unusable. */
ZORN_WINDOW_FN uint64_t zorn_window_capacity(uint64_t budget)
{
    return budget && budget <= ZORN_WINDOW_BUDGET_MAX ? zorn_window_round(budget) : 0;
}

/* Parses a positive decimal byte count; anything else gives fallback. */
ZORN_WINDOW_FN uint64_t zorn_window_parse_budget(const char *text, uint64_t fallback)
{
    uint64_t value = 0;
    if (!text || !*text) return fallback;
    for (; *text; text++) {
        if (*text < '0' || *text > '9') return fallback;
        value = value * 10u + (uint64_t)(*text - '0');
        if (value > ZORN_WINDOW_BUDGET_MAX) return fallback;
    }
    return value ? value : fallback;
}

/* §10.6.17 representation: the exact byte count of a tightly packed RGBA
 * frame, whose stride is width * 4, or the negative errno of the first failed
 * check. A valid count fits 32 bits, so the stride does too. (Results are
 * returned, not stored through pointers, to keep callers' stack frames small.) */
ZORN_WINDOW_FN int64_t zorn_window_geometry(uint32_t width, uint32_t height)
{
    if (!width || !height) return -EINVAL;
    const uint64_t s = (uint64_t)width * 4u; /* below 2^34 */
    if (height > UINT64_MAX / s) return -EOVERFLOW;
    const uint64_t n = s * height;
    if (n > UINT32_MAX) return -EMSGSIZE; /* not one Bytes value */
    return (int64_t)n;
}

/* Chooses ring space for a frame of `size` (aligned) bytes, given the host's
 * last queued sequence number `seq` and the provider's `done`. Space at
 * offset 0 is preferred, so a window that keeps up reuses the start of its
 * arena. Returns the ring offset, -ENOSPC if the frame can never fit, -EAGAIN
 * while queued frames occupy the space or every slot, or -EPROTO if the shared
 * records are inconsistent. The capacity is at most ZORN_WINDOW_BUDGET_MAX
 * rounded up, so an offset is never negative as int64_t. */
ZORN_WINDOW_FN int64_t zorn_window_reserve(const zorn_window_slot_t *slots, uint64_t capacity, uint64_t seq,
                                        uint64_t done, uint64_t size)
{
    if (capacity > zorn_window_round(ZORN_WINDOW_BUDGET_MAX)) return -EPROTO;
    if (size > capacity) return -ENOSPC;
    if (done > seq || seq - done > ZORN_WINDOW_SLOTS) return -EPROTO;
    if (seq == done) return 0;
    if (seq - done == ZORN_WINDOW_SLOTS) return -EAGAIN;
    const zorn_window_slot_t oldest = slots[(done + 1) % ZORN_WINDOW_SLOTS];
    const zorn_window_slot_t newest = slots[seq % ZORN_WINDOW_SLOTS];
    if (oldest.offset > capacity || oldest.size > capacity - oldest.offset ||
        newest.offset > capacity || newest.size > capacity - newest.offset)
        return -EPROTO;
    const uint64_t end = newest.offset + newest.size;
    if (newest.offset >= oldest.offset) {
        /* Queued frames occupy [oldest, end): free space is before and after. */
        if (size <= oldest.offset) return 0;
        if (size <= capacity - end) return (int64_t)end;
        return -EAGAIN;
    }
    /* The queue wrapped: free space lies between its end and its start. */
    if (end > oldest.offset || size > oldest.offset - end) return -EAGAIN;
    return (int64_t)end;
}

/* The provider's check of one frame descriptor against the connection's
 * arena and its own sequence: 0 if the frame may be consumed, else -EPROTO. */
ZORN_WINDOW_FN int zorn_window_check_frame(const zorn_window_frame_msg_t *m, uint64_t capacity, uint64_t done)
{
    const int64_t length = zorn_window_geometry(m->width, m->height);
    if (m->type != ZORN_WINDOW_FRAME || m->seq != done + 1 || length < 0 ||
        m->stride != (uint64_t)m->width * 4u || m->length != (uint64_t)length || m->offset % ZORN_WINDOW_ALIGN ||
        m->offset > capacity || m->length > capacity - m->offset)
        return -EPROTO;
    return 0;
}

#ifdef ZORN_WINDOW_RECEIVER
/* Receiving side, shared by the display process and the transport test peer.
 * Needs <sys/socket.h>, <sys/mman.h>, <sys/stat.h>, <fcntl.h> and <unistd.h>. */
typedef struct {
    unsigned char *base; /* the whole mapped arena */
    size_t size;
    uint64_t capacity, done;
    uint32_t width, height; /* requested window size */
    int view_fd;
} zorn_window_rx_t;

/* Closes every descriptor of a received control message. */
ZORN_WINDOW_FN void zorn_window_rx_drop_fds(struct msghdr *m)
{
    for (struct cmsghdr *c = CMSG_FIRSTHDR(m); c; c = CMSG_NXTHDR(m, c)) {
        if (c->cmsg_level != SOL_SOCKET || c->cmsg_type != SCM_RIGHTS) continue;
        size_t n = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        for (size_t i = 0; i < n; i++) {
            int fd;
            memcpy(&fd, CMSG_DATA(c) + i * sizeof fd, sizeof fd);
            (void)close(fd);
        }
    }
}

/* Takes the open request and maps its arena. `limit` bounds the arena's ring
 * capacity. Returns 0, or a positive errno for the terminal event: EPROTO for
 * a malformed or foreign request, EINVAL for unusable window dimensions,
 * ENOSPC for an arena over the limit and EIO for a failed mapping.
 *
 * The host does not wait for this check before presenting, so the arena may
 * already hold queued frames: `seq` is any count the host can reach before
 * the first is consumed (at most ZORN_WINDOW_SLOTS), while `done`, which only
 * the provider writes, must still be 0. Those frames are then consumed from
 * sequence number 1 like any other. */
ZORN_WINDOW_FN int zorn_window_rx_open(int fd, uint64_t limit, zorn_window_rx_t *rx)
{
    rx->view_fd = -1;
    zorn_window_open_msg_t open = {0};
    _Alignas(struct cmsghdr) unsigned char control[CMSG_SPACE(2 * sizeof(int))];
    struct iovec vec = {&open, sizeof open};
    struct msghdr m = {.msg_iov = &vec, .msg_iovlen = 1, .msg_control = control, .msg_controllen = sizeof control};
    ssize_t n = recvmsg(fd, &m, MSG_TRUNC | MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
    if (n < 0) return EPROTO;
    int arena = -1, view = -1, result = 0;
    struct cmsghdr *c = CMSG_FIRSTHDR(&m);
    size_t descriptors = open.type == ZORN_WINDOW_OBSERVED_OPEN ? 2 : 1;
    if (!(m.msg_flags & MSG_CTRUNC) && c && c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS &&
        c->cmsg_len == CMSG_LEN(descriptors * sizeof(int)) && !CMSG_NXTHDR(&m, c)) {
        memcpy(&arena, CMSG_DATA(c), sizeof arena);
        if (descriptors == 2) memcpy(&view, CMSG_DATA(c) + sizeof arena, sizeof view);
    } else {
        zorn_window_rx_drop_fds(&m);
    }
    if (n != (ssize_t)sizeof open || (m.msg_flags & MSG_TRUNC) ||
        (open.type != ZORN_WINDOW_OPEN && open.type != ZORN_WINDOW_OBSERVED_OPEN) ||
        open.protocol != ZORN_WINDOW_PROTOCOL || arena < 0 ||
        (open.type == ZORN_WINDOW_OBSERVED_OPEN && view < 0)) {
        result = EPROTO;
        goto out;
    }
    if (view >= 0) {
        int type;
        socklen_t len = sizeof type;
        struct sockaddr_un peer;
        socklen_t peer_len = sizeof peer;
        struct stat view_stat, transport_stat;
        if (getsockopt(view, SOL_SOCKET, SO_TYPE, &type, &len) < 0 || len != sizeof type ||
            type != SOCK_SEQPACKET || getpeername(view, (struct sockaddr *)&peer, &peer_len) < 0 ||
            peer.sun_family != AF_UNIX || fstat(view, &view_stat) < 0 || fstat(fd, &transport_stat) < 0 ||
            (view_stat.st_dev == transport_stat.st_dev && view_stat.st_ino == transport_stat.st_ino)) {
            result = EPROTO;
            goto out;
        }
    }
    if (!open.width || open.width > 0xffffffu || !open.height || open.height > 0xffffffu) {
        result = EINVAL;
        goto out;
    }
    struct stat st;
    int seals = fcntl(arena, F_GET_SEALS);
    if (fstat(arena, &st) < 0 || !S_ISREG(st.st_mode) || seals < 0 ||
        (seals & (F_SEAL_SHRINK | F_SEAL_GROW)) != (F_SEAL_SHRINK | F_SEAL_GROW) ||
        st.st_size < (off_t)(ZORN_WINDOW_ARENA_HEADER + ZORN_WINDOW_ALIGN) ||
        (uint64_t)st.st_size > ZORN_WINDOW_ARENA_HEADER + ZORN_WINDOW_BUDGET_MAX ||
        ((uint64_t)st.st_size - ZORN_WINDOW_ARENA_HEADER) % ZORN_WINDOW_ALIGN) {
        result = EPROTO;
        goto out;
    }
    const uint64_t capacity = (uint64_t)st.st_size - ZORN_WINDOW_ARENA_HEADER;
    if (capacity > limit) {
        result = ENOSPC;
        goto out;
    }
    void *base = mmap(NULL, (size_t)st.st_size, PROT_READ | PROT_WRITE, MAP_SHARED, arena, 0);
    if (base == MAP_FAILED) {
        result = EIO;
        goto out;
    }
    const zorn_window_arena_t *header = base;
    if (header->magic != ZORN_WINDOW_ARENA_MAGIC || header->protocol != ZORN_WINDOW_PROTOCOL ||
        header->capacity != capacity || header->seq > ZORN_WINDOW_SLOTS ||
        atomic_load_explicit(&header->done, memory_order_relaxed) != 0) {
        (void)munmap(base, (size_t)st.st_size);
        result = EPROTO;
        goto out;
    }
    *rx = (zorn_window_rx_t){.base = base, .size = (size_t)st.st_size, .capacity = capacity,
                           .width = open.width, .height = open.height, .view_fd = view};
    view = -1;
out:
    if (arena >= 0) (void)close(arena);
    if (view >= 0) (void)close(view);
    return result;
}

/* Takes the next frame descriptor. Returns 1 with *frame and its validated
 * pixels, 0 if none is queued, -1 at end of stream, or -EPROTO for a
 * malformed message (any descriptor it carried is closed). */
ZORN_WINDOW_FN int zorn_window_rx_frame(int fd, const zorn_window_rx_t *rx, zorn_window_frame_msg_t *frame,
                                     const unsigned char **pixels)
{
    _Alignas(struct cmsghdr) unsigned char control[CMSG_SPACE(sizeof(int))];
    struct iovec vec = {frame, sizeof *frame};
    struct msghdr m = {.msg_iov = &vec, .msg_iovlen = 1, .msg_control = control, .msg_controllen = sizeof control};
    ssize_t n = recvmsg(fd, &m, MSG_TRUNC | MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
    if (n < 0) return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR ? 0 : -1;
    if (n == 0) return -1;
    if (m.msg_controllen || (m.msg_flags & (MSG_CTRUNC | MSG_TRUNC)) || n != (ssize_t)sizeof *frame) {
        zorn_window_rx_drop_fds(&m);
        return -EPROTO;
    }
    if (zorn_window_check_frame(frame, rx->capacity, rx->done) < 0) return -EPROTO;
    *pixels = rx->base + ZORN_WINDOW_ARENA_HEADER + frame->offset;
    return 1;
}

/* Returns a consumed frame's ring space to the host. */
ZORN_WINDOW_FN void zorn_window_rx_release(zorn_window_rx_t *rx, uint64_t seq)
{
    rx->done = seq;
    atomic_store_explicit(&((zorn_window_arena_t *)rx->base)->done, seq, memory_order_release);
}

ZORN_WINDOW_FN void zorn_window_rx_close(zorn_window_rx_t *rx)
{
    if (rx->base) (void)munmap(rx->base, rx->size);
    if (rx->view_fd >= 0) (void)close(rx->view_fd);
    rx->view_fd = -1;
    rx->base = NULL;
}
#endif

#endif
