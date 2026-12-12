/* Bounded desktop-session imports. The provider process owns the compositor
 * connection; nothing here waits, allocates a packet-sized object or retains a
 * pointer into cell memory. DESIGN §10.6.23 (A112). */
#include "zorn_resource.h"
#include "zorn_host_trial.h"
#include "desktop.h"
#ifdef __linux__
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <sys/un.h>
#ifndef SO_PEERCRED
#define SO_PEERCRED 17
#endif

#define ZORN_RESOURCE_DESKTOP 0x44534b01u
#define ZORN_DESKTOP_SESSIONS 16u
/* Control packets (HELLO/STATUS) drained before one call returns a batch. */
#define ZORN_DESKTOP_CONTROL_MAX 8u

static struct sockaddr_un desktop_address;
static socklen_t desktop_address_len;
static uint64_t desktop_batch_budget;
static uint64_t desktop_submit_budget;
typedef struct {
    int fd;
    uint64_t epoch;
    uint64_t limit;
} desktop_session_t;
static desktop_session_t desktop_sessions[ZORN_DESKTOP_SESSIONS];
static bool desktop_sessions_ready;

/* A malformed or non-positive value keeps the default, as for the window and
 * sound budgets; the cap bounds every length below. */
static uint64_t desktop_budget(const char *value, uint64_t fallback)
{
    if (!value || !*value) return fallback;
    uint64_t n = 0;
    for (const char *p = value; *p; p++) {
        if (*p < '0' || *p > '9') return fallback;
        uint64_t digit = (uint64_t)(*p - '0');
        if (n > (ZORN_DESKTOP_BUDGET_MAX - digit) / 10) return fallback;
        n = n * 10 + digit;
    }
    return n ? n : fallback;
}

/* The launcher resolves the endpoint before any cell starts, after it has
 * published its private runtime directory. This runs on the host thread, never
 * on a cell stack: `getenv` resolves through an IFUNC in some libc builds and
 * the managed stack-bound qualification could not bound it here. Idempotent. */
static void zorn_desktop_init_endpoint(void)
{
    if (desktop_address_len) return;
    const char *path = getenv("ZORN_DESKTOP_SOCKET");
    const char *dir = getenv("ZORN_HOST_RUNTIME_DIR");
    const char suffix[] = "/zorn-desktop.sock";
    size_t n;
    desktop_batch_budget = desktop_budget(getenv("ZORN_DESKTOP_BATCH_BUDGET"),
                                          ZORN_DESKTOP_BATCH_BUDGET_DEFAULT);
    desktop_submit_budget = desktop_budget(getenv("ZORN_DESKTOP_SUBMIT_BUDGET"),
                                           ZORN_DESKTOP_SUBMIT_BUDGET_DEFAULT);
    if (path && *path) {
        n = strlen(path);
        if (path[0] != '/' || n >= sizeof desktop_address.sun_path) return;
        memcpy(desktop_address.sun_path, path, n + 1);
    } else {
        if (!dir || dir[0] != '/') dir = getenv("XDG_RUNTIME_DIR");
        if (!dir || dir[0] != '/') return;
        n = strlen(dir);
        if (n + sizeof suffix > sizeof desktop_address.sun_path) return;
        memcpy(desktop_address.sun_path, dir, n);
        memcpy(desktop_address.sun_path + n, suffix, sizeof suffix);
        n += sizeof suffix - 1;
    }
    desktop_address.sun_family = AF_UNIX;
    desktop_address_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + n + 1);
}

/* The epoch cache is host-owned, never cell state: a rolled-back or migrated
 * cell keeps using the same connection, and close drops the entry. */
static desktop_session_t *desktop_session(int fd, bool create)
{
    if (!desktop_sessions_ready) {
        for (size_t i = 0; i < ZORN_DESKTOP_SESSIONS; i++) desktop_sessions[i].fd = -1;
        desktop_sessions_ready = true;
    }
    for (size_t i = 0; i < ZORN_DESKTOP_SESSIONS; i++) {
        if (desktop_sessions[i].fd == fd) return &desktop_sessions[i];
        if (create && desktop_sessions[i].fd < 0) {
            desktop_sessions[i] = (desktop_session_t){.fd = fd};
            return &desktop_sessions[i];
        }
    }
    return NULL;
}

static void desktop_forget(int fd)
{
    for (size_t i = 0; i < ZORN_DESKTOP_SESSIONS; i++)
        if (desktop_sessions[i].fd == fd) desktop_sessions[i] = (desktop_session_t){.fd = -1};
}

static void desktop_close_fd(long fd)
{
    (void)syscall(SYS_close, fd);
}

ZORN_SERVICE static zorn_handle_t zorn_desktop_open(zorn_ctx_t *ctx)
{
    /* A retained candidate's trial must not touch the live anchor session. */
    if (zorn_host_trial_active(ctx)) return (zorn_handle_t){0};
    if (!desktop_address_len) return (zorn_handle_t){0};
    long fd = syscall(SYS_socket, AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return (zorn_handle_t){0};
    /* One budget-sized packet must fit even when the peer is briefly busy; a
     * full queue then reports EAGAIN instead of EMSGSIZE. */
    const int send_buffer = (int)(desktop_submit_budget < ZORN_DESKTOP_BUDGET_MAX / 2 ?
                                  2 * desktop_submit_budget : ZORN_DESKTOP_BUDGET_MAX);
    struct { pid_t pid; uid_t uid; gid_t gid; } peer;
    socklen_t peer_len = sizeof peer;
    if (syscall(SYS_setsockopt, fd, SOL_SOCKET, SO_SNDBUF, &send_buffer, sizeof send_buffer) < 0 ||
        syscall(SYS_connect, fd, &desktop_address, desktop_address_len) < 0 ||
        syscall(SYS_getsockopt, fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len) < 0 ||
        peer_len != sizeof peer || peer.uid != (uid_t)syscall(SYS_geteuid)) {
        desktop_close_fd(fd);
        return (zorn_handle_t){0};
    }
    if (!desktop_session((int)fd, true)) {
        desktop_close_fd(fd);
        return (zorn_handle_t){0};
    }
    zorn_handle_t handle = zorn_resource_adopt(ctx, ZORN_RESOURCE_DESKTOP, (int)fd);
    if (!handle.gen) desktop_forget((int)fd);
    return handle;
}

ZORN_SERVICE static int64_t zorn_desktop_events(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *batch,
                                             uint64_t start, uint64_t count)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_DESKTOP, h);
    if (start > batch->len || count > batch->len - start || !count) return -EINVAL;
    /* A trial reads only the supervisor's pinned replay batches, never the
     * live anchor socket (the handle name is cloned from the active state). */
    if (zorn_host_trial_active(ctx)) {
        const unsigned char *data = NULL;
        uint64_t len = 0;
        if (count > desktop_batch_budget) count = desktop_batch_budget;
        if (!zorn_host_trial_batch(ctx, &data, &len, count)) return -EAGAIN;
        if (len > count) return -ENOSPC;
        if (len) memcpy(batch->data + start, data, (size_t)len);
        return (int64_t)len;
    }
    if (fd < 0) return -EBADF;
    if (count > desktop_batch_budget) count = desktop_batch_budget;
    desktop_session_t *session = desktop_session(fd, true);
    if (!session) return -ENOSPC;
    for (unsigned control = 0; control <= ZORN_DESKTOP_CONTROL_MAX; control++) {
        zorn_desktop_msg_t msg;
        struct iovec vec[2] = {{&msg, sizeof msg}, {batch->data + start, (size_t)count}};
        struct msghdr m = {.msg_iov = vec, .msg_iovlen = 2};
        long n = syscall(SYS_recvmsg, fd, &m, MSG_DONTWAIT | MSG_TRUNC);
        if (n < 0) {
            if (errno == EINTR) continue;
            return errno == EAGAIN || errno == EWOULDBLOCK ? -EAGAIN : -(int64_t)errno;
        }
        /* A zero-length packet is EOF for SOCK_SEQPACKET. */
        if (n == 0) return -EPIPE;
        if ((size_t)n < sizeof msg) return -EPROTO;
        if (msg.protocol != ZORN_DESKTOP_PROTOCOL) return -EPROTO;
        if (msg.type == ZORN_DESKTOP_HELLO) {
            if (msg.len || msg.status) return -EPROTO;
            if (msg.epoch) session->epoch = msg.epoch;
            if (msg.limit) session->limit = msg.limit;
            continue;
        }
        if (msg.type == ZORN_DESKTOP_STATUS) {
            if (msg.len || msg.status >= 0) return -EPROTO;
            if (msg.epoch) session->epoch = msg.epoch;
            return msg.status;
        }
        if (msg.type != ZORN_DESKTOP_BATCH || msg.status) return -EPROTO;
        uint64_t payload = (uint64_t)n - sizeof msg;
        if (msg.len != payload || !payload) return -EPROTO;
        if (msg.epoch) session->epoch = msg.epoch;
        if (msg.limit) session->limit = msg.limit;
        /* Refuse rather than hand the caller a truncated batch. */
        if (payload > count) return -ENOSPC;
        return (int64_t)payload;
    }
    return -EAGAIN;
}

ZORN_SERVICE static int64_t zorn_desktop_submit(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *proposal,
                                             uint64_t start, uint64_t count, uint64_t release_epoch)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_DESKTOP, h);
    if (start > proposal->len || count > proposal->len - start || !count) return -EINVAL;
    /* Trial output is captured by the host and never reaches the anchor. */
    if (zorn_host_trial_active(ctx))
        return zorn_host_trial_submit(ctx, proposal->data + start, count, desktop_submit_budget) ? 0 : -ENOSPC;
    if (fd < 0) return -EBADF;
    const desktop_session_t *session = desktop_session(fd, true);
    if (count > desktop_submit_budget || (session && session->limit && count > session->limit)) return -ENOSPC;
    if (session && session->epoch && release_epoch != session->epoch) return -ESTALE;
    const zorn_desktop_msg_t msg = {ZORN_DESKTOP_SUBMIT, 0, (uint32_t)count,
                                    ZORN_DESKTOP_PROTOCOL, release_epoch, 0};
    struct iovec vec[2] = {{(void *)&msg, sizeof msg}, {proposal->data + start, (size_t)count}};
    const struct msghdr m = {.msg_iov = vec, .msg_iovlen = 2};
    long n = syscall(SYS_sendmsg, fd, &m, MSG_DONTWAIT | MSG_NOSIGNAL);
    if (n < 0) return errno == EAGAIN || errno == EWOULDBLOCK ? -EAGAIN : -(int64_t)errno;
    return n == (long)(sizeof msg + count) ? 0 : -EIO;
}

/* The published release epoch, learned from HELLO and every BATCH. Zero means
 * no epoch has been observed on this session yet. */
ZORN_SERVICE static uint64_t zorn_desktop_epoch(zorn_ctx_t *ctx, zorn_handle_t h)
{
    if (zorn_host_trial_active(ctx)) return zorn_host_trial_epoch(ctx);
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_DESKTOP, h);
    if (fd < 0) return 0;
    const desktop_session_t *session = desktop_session(fd, true);
    return session ? session->epoch : 0;
}

ZORN_SERVICE static bool zorn_desktop_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    /* The cloned handle names the live session; a trial may not close it. */
    if (zorn_host_trial_active(ctx)) return true;
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_DESKTOP, h);
    if (fd < 0) return false;
    const zorn_desktop_msg_t msg = {ZORN_DESKTOP_CLOSE, 0, 0, ZORN_DESKTOP_PROTOCOL, 0, 0};
    (void)syscall(SYS_sendto, fd, &msg, sizeof msg, MSG_DONTWAIT | MSG_NOSIGNAL, NULL, 0);
    desktop_forget(fd);
    return zorn_resource_close(ctx, ZORN_RESOURCE_DESKTOP, h);
}
#else
static void zorn_desktop_init_endpoint(void) {}
ZORN_SERVICE static zorn_handle_t zorn_desktop_open(zorn_ctx_t *ctx) { (void)ctx; return (zorn_handle_t){0}; }
ZORN_SERVICE static int64_t zorn_desktop_events(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *batch,
                                             uint64_t start, uint64_t count)
{
    (void)ctx; (void)h; (void)batch; (void)start; (void)count; return -EBADF;
}
ZORN_SERVICE static int64_t zorn_desktop_submit(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *proposal,
                                             uint64_t start, uint64_t count, uint64_t release_epoch)
{
    (void)ctx; (void)h; (void)proposal; (void)start; (void)count; (void)release_epoch; return -EBADF;
}
ZORN_SERVICE static uint64_t zorn_desktop_epoch(zorn_ctx_t *ctx, zorn_handle_t h) { (void)ctx; (void)h; return 0; }
ZORN_SERVICE static bool zorn_desktop_close(zorn_ctx_t *ctx, zorn_handle_t h) { (void)ctx; (void)h; return false; }
#endif
