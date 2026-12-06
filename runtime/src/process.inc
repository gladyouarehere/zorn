#include "agentlang_host_base.h"

#ifdef __linux__
#include <fcntl.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/uio.h>
#ifndef SO_PEERCRED
#define SO_PEERCRED 17
#endif

static struct sockaddr_un process_address;
static socklen_t process_address_len;

__attribute__((constructor)) static void process_init_address(void)
{
    const char *path = getenv("AGENTLANG_PROCESS_SOCKET");
    if (!path || path[0] != '/') return;
    size_t n = strlen(path);
    if (n >= sizeof process_address.sun_path) return;
    process_address.sun_family = AF_UNIX;
    memcpy(process_address.sun_path, path, n + 1);
    process_address_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + n + 1);
}

AL_SERVICE static al_resource_slot_t *process_slot(al_ctx_t *ctx, al_handle_t h)
{
    if (al_resource_fd(ctx, AL_RESOURCE_PROCESS, h) < 0) return NULL;
    return &((al_ctx_host_t *)ctx->host)->resources->slots[h.index - AL_RESOURCE_INDEX_BASE];
}

AL_SERVICE static __attribute__((noinline)) bool process_submit(int fd, const al_bytes_t *path,
                                                                 const al_bytes_t *argv)
{
    uint32_t header[2] = {path->len, argv->len};
    struct iovec vec[3] = {{header, sizeof header}, {path->data, path->len}, {argv->data, argv->len}};
    return syscall(SYS_writev, fd, vec, 3) == (long)(sizeof header + path->len + argv->len);
}

AL_SERVICE static al_handle_t al_process_start(al_ctx_t *ctx, const al_bytes_t *path, const al_bytes_t *argv)
{
    al_resources_t *table = ((al_ctx_host_t *)ctx->host)->resources;
    if (table->process_forbidden || !process_address_len || !path->len || path->len > 4096 ||
        argv->len > 8192 || path->data[0] != '/') return (al_handle_t){0};
    const volatile unsigned char *p = path->data;
    for (uint32_t i = 0; i < path->len; i++) if (!p[i]) return (al_handle_t){0};
    p = argv->data;
    unsigned args = 0;
    for (uint32_t i = 0; i < argv->len; i++) if (!p[i] && ++args > 64) return (al_handle_t){0};
    if (argv->len && p[argv->len - 1]) return (al_handle_t){0};
    long fd = syscall(SYS_socket, AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return (al_handle_t){0};
    struct { pid_t pid; uid_t uid; gid_t gid; } peer;
    socklen_t peer_len = sizeof peer;
    if (syscall(SYS_connect, fd, &process_address, process_address_len) < 0 ||
        syscall(SYS_getsockopt, fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len) < 0 ||
        peer_len != sizeof peer || peer.uid != (uid_t)syscall(SYS_geteuid) ||
        !process_submit((int)fd, path, argv)) {
        (void)syscall(SYS_close, fd);
        return (al_handle_t){0};
    }
    al_handle_t h = al_resource_adopt(ctx, AL_RESOURCE_PROCESS, (int)fd);
    if (h.gen) process_slot(ctx, h)->process_status = -EINPROGRESS;
    return h;
}

AL_SERVICE static bool process_nonblocking(int fd)
{
    long flags = syscall(SYS_fcntl, fd, F_GETFL);
    return flags >= 0 && syscall(SYS_fcntl, fd, F_SETFL, flags | O_NONBLOCK) >= 0;
}

/* Receive at most one broker event; the slot owns any descriptors accepted here. */
AL_SERVICE static int64_t process_receive(al_ctx_t *ctx, al_resource_slot_t *s)
{
    if (!s->process_ready && s->process_status != -EINPROGRESS) return s->process_status;
    if (s->process_ready && s->process_status) return s->process_status;
    al_resources_t *table = ((al_ctx_host_t *)ctx->host)->resources;
    table->process_scratch.result = 0;
    table->process_scratch.vec = (struct iovec){&table->process_scratch.result, sizeof(int32_t)};
    table->process_scratch.msg = (struct msghdr){
        .msg_iov = &table->process_scratch.vec, .msg_iovlen = 1,
        .msg_control = table->process_scratch.control,
        .msg_controllen = sizeof table->process_scratch.control};
    struct msghdr *msg = &table->process_scratch.msg;
    long n = syscall(SYS_recvmsg, s->fd, msg, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
    if (n < 0) {
        if (errno == EAGAIN || errno == EWOULDBLOCK) return s->process_ready ? 0 : -EINPROGRESS;
        if (errno == EINTR) return -EINTR;
        s->process_status = -errno;
        return s->process_status;
    }
    int32_t result = table->process_scratch.result;
    struct cmsghdr *c = CMSG_FIRSTHDR(msg);
    int fd0 = -1, fd1 = -1, fd2 = -1;
    size_t count = 0;
    if (c && c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS &&
        c->cmsg_len >= CMSG_LEN(0)) {
        count = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        if (count > 3) count = 3;
        const unsigned char *data = CMSG_DATA(c);
        if (count > 0) memcpy(&fd0, data, sizeof fd0);
        if (count > 1) memcpy(&fd1, data + sizeof fd0, sizeof fd1);
        if (count > 2) memcpy(&fd2, data + sizeof fd0 + sizeof fd1, sizeof fd2);
    }
    bool valid = n == (long)sizeof result && !(msg->msg_flags & (MSG_TRUNC | MSG_CTRUNC));
    if (valid && !s->process_ready && result == 0 && count == 3) {
        if (process_nonblocking(fd0) && process_nonblocking(fd1) && process_nonblocking(fd2)) {
            s->process_fds[0] = fd0;
            s->process_fds[1] = fd1;
            s->process_fds[2] = fd2;
            s->process_ready = true;
            s->process_status = 0;
            return 0;
        }
    } else if (valid && count == 0 && ((!s->process_ready && result < 0) ||
                                      (s->process_ready && result > 0))) {
        s->process_status = result;
        return result;
    }
    if (fd0 >= 0) (void)syscall(SYS_close, fd0);
    if (fd1 >= 0) (void)syscall(SYS_close, fd1);
    if (fd2 >= 0) (void)syscall(SYS_close, fd2);
    s->process_status = n == 0 ? -EPIPE : -EPROTO;
    return s->process_status;
}

AL_SERVICE static int64_t al_process_status(al_ctx_t *ctx, al_handle_t h)
{
    al_resource_slot_t *s = process_slot(ctx, h);
    if (!s) return -EBADF;
    bool was_ready = s->process_ready;
    int64_t status = process_receive(ctx, s);
    if (!was_ready && s->process_ready && status == 0) status = process_receive(ctx, s);
    return status;
}

AL_SERVICE static int64_t process_transfer(al_ctx_t *ctx, al_handle_t h, const al_bytes_t *buf,
                                            uint64_t start, uint64_t count, unsigned which)
{
    al_resource_slot_t *s = process_slot(ctx, h);
    if (!s) return -EBADF;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (!count) return 0;
    if (!s->process_ready) {
        int64_t status = process_receive(ctx, s);
        if (status) return status;
    }
    int fd = s->process_fds[which];
    if (fd < 0 || (which == 0 && s->stdin_closing)) return -EPIPE;
    long n = which == 0 ? AL_SYS_WRITE(fd, buf->data + start, (size_t)count)
                        : AL_SYS_READ(fd, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : n;
}

AL_SERVICE static int64_t al_process_write(al_ctx_t *ctx, al_handle_t h, const al_bytes_t *buf,
                                             uint64_t start, uint64_t count)
{
    return process_transfer(ctx, h, buf, start, count, 0);
}

AL_SERVICE static int64_t al_process_stdout(al_ctx_t *ctx, al_handle_t h, al_bytes_t *buf,
                                              uint64_t start, uint64_t count)
{
    return process_transfer(ctx, h, buf, start, count, 1);
}

AL_SERVICE static int64_t al_process_stderr(al_ctx_t *ctx, al_handle_t h, al_bytes_t *buf,
                                              uint64_t start, uint64_t count)
{
    return process_transfer(ctx, h, buf, start, count, 2);
}

AL_SERVICE static int64_t al_process_close_stdin(al_ctx_t *ctx, al_handle_t h)
{
    al_resource_slot_t *s = process_slot(ctx, h);
    if (!s) return -EBADF;
    if (!s->process_ready) {
        int64_t status = process_receive(ctx, s);
        if (status) return status;
    }
    if (s->process_fds[0] < 0 || s->stdin_closing) return -EPIPE;
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    if (t->trial && !s->born) {
        s->stdin_closing = true;
        return 0;
    }
    (void)syscall(SYS_close, s->process_fds[0]);
    s->process_fds[0] = -1;
    return 0;
}
#else
AL_SERVICE static al_handle_t al_process_start(al_ctx_t *ctx, const al_bytes_t *path, const al_bytes_t *argv)
{ (void)ctx; (void)path; (void)argv; return (al_handle_t){0}; }
AL_SERVICE static int64_t al_process_status(al_ctx_t *ctx, al_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
AL_SERVICE static int64_t al_process_write(al_ctx_t *ctx, al_handle_t h, const al_bytes_t *buf,
                                             uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
AL_SERVICE static int64_t al_process_stdout(al_ctx_t *ctx, al_handle_t h, al_bytes_t *buf,
                                              uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
AL_SERVICE static int64_t al_process_stderr(al_ctx_t *ctx, al_handle_t h, al_bytes_t *buf,
                                              uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
AL_SERVICE static int64_t al_process_close_stdin(al_ctx_t *ctx, al_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
#endif

AL_SERVICE static bool al_process_close(al_ctx_t *ctx, al_handle_t h)
{
    return al_resource_close(ctx, AL_RESOURCE_PROCESS, h);
}
