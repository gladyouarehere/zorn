#include "zorn_host_base.h"

#ifdef __linux__
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>

ZORN_SERVICE static zorn_resource_slot_t *tcp_listener(zorn_ctx_t *ctx, zorn_handle_t h)
{
    if (zorn_resource_fd(ctx, ZORN_RESOURCE_TCP_LISTENER, h) < 0) return NULL;
    return &((zorn_ctx_host_t *)ctx->host)->resources->slots[h.index - ZORN_RESOURCE_INDEX_BASE];
}

ZORN_SERVICE static zorn_handle_t zorn_tcp_listen(zorn_ctx_t *ctx, uint16_t port)
{
    long fd = syscall(SYS_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return (zorn_handle_t){0};
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(port),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (syscall(SYS_bind, fd, &addr, sizeof addr) < 0 || syscall(SYS_listen, fd, 128) < 0) {
        (void)syscall(SYS_close, fd);
        return (zorn_handle_t){0};
    }
    return zorn_resource_adopt(ctx, ZORN_RESOURCE_TCP_LISTENER, (int)fd);
}

ZORN_SERVICE static int64_t zorn_tcp_port(zorn_ctx_t *ctx, zorn_handle_t h)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_TCP_LISTENER, h);
    if (fd < 0) return -EBADF;
    struct sockaddr_in addr = {0};
    socklen_t len = sizeof addr;
    if (syscall(SYS_getsockname, fd, &addr, &len) < 0) return -(int64_t)errno;
    return ntohs(addr.sin_port);
}

ZORN_SERVICE static zorn_handle_t zorn_tcp_accept(zorn_ctx_t *ctx, zorn_handle_t h)
{
    zorn_resource_slot_t *listener = tcp_listener(ctx, h);
    if (!listener) return (zorn_handle_t){0};
    long fd = syscall(SYS_accept4, listener->fd, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
    if (fd < 0) {
        listener->accept_error = -errno;
        return (zorn_handle_t){0};
    }
    zorn_handle_t stream = zorn_resource_adopt(ctx, ZORN_RESOURCE_TCP_STREAM, (int)fd);
    listener->accept_error = stream.gen ? 0 : -EMFILE;
    return stream;
}

ZORN_SERVICE static int64_t zorn_tcp_accept_error(zorn_ctx_t *ctx, zorn_handle_t h)
{
    zorn_resource_slot_t *listener = tcp_listener(ctx, h);
    return listener ? listener->accept_error : -EBADF;
}

ZORN_SERVICE static int64_t zorn_tcp_read(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *buf,
                                       uint64_t start, uint64_t count)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_TCP_STREAM, h);
    if (fd < 0) return -EBADF;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (!count) return 0;
    long n = syscall(SYS_recvfrom, fd, buf->data + start, (size_t)count, MSG_DONTWAIT, NULL, NULL);
    return n < 0 ? -(int64_t)errno : (int64_t)n;
}

ZORN_SERVICE static int64_t zorn_tcp_write(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *buf,
                                        uint64_t start, uint64_t count)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_TCP_STREAM, h);
    if (fd < 0) return -EBADF;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (!count) return 0;
    long n = syscall(SYS_sendto, fd, buf->data + start, (size_t)count,
                     MSG_DONTWAIT | MSG_NOSIGNAL, NULL, 0);
    return n < 0 ? -(int64_t)errno : (int64_t)n;
}
#else
ZORN_SERVICE static zorn_handle_t zorn_tcp_listen(zorn_ctx_t *ctx, uint16_t port)
{ (void)ctx; (void)port; return (zorn_handle_t){0}; }
ZORN_SERVICE static int64_t zorn_tcp_port(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
ZORN_SERVICE static zorn_handle_t zorn_tcp_accept(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return (zorn_handle_t){0}; }
ZORN_SERVICE static int64_t zorn_tcp_accept_error(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
ZORN_SERVICE static int64_t zorn_tcp_read(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *buf,
                                       uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
ZORN_SERVICE static int64_t zorn_tcp_write(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *buf,
                                        uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
#endif

ZORN_SERVICE static bool zorn_tcp_close_listener(zorn_ctx_t *ctx, zorn_handle_t h)
{
    return zorn_resource_close(ctx, ZORN_RESOURCE_TCP_LISTENER, h);
}

ZORN_SERVICE static bool zorn_tcp_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    return zorn_resource_close(ctx, ZORN_RESOURCE_TCP_STREAM, h);
}

ZORN_SERVICE static int64_t zorn_poll_watch_tcp_listener(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{
    return zorn_resources_poll_watch(ctx, ZORN_RESOURCE_TCP_LISTENER, h, id, POLLIN);
}

ZORN_SERVICE static int64_t zorn_poll_watch_tcp_read(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{
    return zorn_resources_poll_watch(ctx, ZORN_RESOURCE_TCP_STREAM, h, id, POLLIN);
}

ZORN_SERVICE static int64_t zorn_poll_watch_tcp_write(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{
    return zorn_resources_poll_watch(ctx, ZORN_RESOURCE_TCP_STREAM, h, id, POLLOUT);
}
