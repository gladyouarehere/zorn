#define _XOPEN_SOURCE 700

#ifdef __linux__
#include "zorn_host_base.h"
#include "zorn_platform.h"
#include "zorn_resource.h"

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

typedef zorn_handle_t (*listen_fn)(zorn_ctx_t *, uint16_t);
typedef zorn_handle_t (*accept_fn)(zorn_ctx_t *, zorn_handle_t);
typedef int64_t (*query_fn)(zorn_ctx_t *, zorn_handle_t);
typedef int64_t (*read_fn)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t, size_t);
typedef int64_t (*write_fn)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, size_t, size_t);
typedef bool (*close_fn)(zorn_ctx_t *, zorn_handle_t);
typedef int64_t (*watch_fn)(zorn_ctx_t *, zorn_handle_t, uint64_t);
typedef int64_t (*next_fn)(zorn_ctx_t *);
typedef void (*wait_fn)(zorn_ctx_t *, uint32_t);

typedef struct {
    listen_fn listen;
    accept_fn accept;
    query_fn port, accept_error;
    read_fn read;
    write_fn write;
    close_fn close_listener, close;
    watch_fn watch_listener, watch_read, watch_write;
    next_fn next;
    wait_fn wait;
} tcp_t;

static zorn_fnptr_t resolve(const char *name, const char *sig, const char *cap)
{
    size_t count, i = 0;
    const zorn_platform_import_t *registry = zorn_platform_imports(&count);
    while (i < count && strcmp(registry[i].name, name) != 0) ++i;
    assert(i < count);
    const zorn_import_t wanted = {registry[i].name, sig, cap};
    const char *other = strcmp(cap, "tcp") == 0 ? "poll" : "tcp";
    zorn_fnptr_t slot = NULL;
    zorn_platform_error_t err = {0};
    assert(!zorn_platform_resolve(&wanted, 1, &other, 1, false, &slot, &err));
    assert(err.code && strcmp(err.code, "E_CAP_NOT_GRANTED") == 0);
    assert(zorn_platform_resolve(&wanted, 1, &cap, 1, false, &slot, &err));
    return slot;
}

#define LISTENER "Handle<TcpListener>"
#define STREAM "Handle<TcpStream>"
#define IMPORT(name, args, cap, ret) resolve(#name, "fn " #name "(" args ") caps [" cap "] -> " ret, cap)

static tcp_t resolve_tcp(void)
{
    return (tcp_t){
        .listen = (listen_fn)IMPORT(zorn_tcp_listen, "u16", "tcp", LISTENER),
        .port = (query_fn)IMPORT(zorn_tcp_port, LISTENER, "tcp", "i64"),
        .accept = (accept_fn)IMPORT(zorn_tcp_accept, LISTENER, "tcp", STREAM),
        .accept_error = (query_fn)IMPORT(zorn_tcp_accept_error, LISTENER, "tcp", "i64"),
        .read = (read_fn)IMPORT(zorn_tcp_read, STREAM ", inout Bytes, usize, usize", "tcp", "i64"),
        .write = (write_fn)IMPORT(zorn_tcp_write, STREAM ", in Bytes, usize, usize", "tcp", "i64"),
        .close_listener = (close_fn)IMPORT(zorn_tcp_close_listener, LISTENER, "tcp", "bool"),
        .close = (close_fn)IMPORT(zorn_tcp_close, STREAM, "tcp", "bool"),
        .watch_listener = (watch_fn)IMPORT(zorn_poll_watch_tcp_listener, LISTENER ", u64", "tcp", "i64"),
        .watch_read = (watch_fn)IMPORT(zorn_poll_watch_tcp_read, STREAM ", u64", "tcp", "i64"),
        .watch_write = (watch_fn)IMPORT(zorn_poll_watch_tcp_write, STREAM ", u64", "tcp", "i64"),
        .next = (next_fn)IMPORT(zorn_poll_next, "", "poll", "i64"),
        .wait = (wait_fn)IMPORT(zorn_poll_wait, "u32", "poll", "void"),
    };
}

static int checked_fd(zorn_ctx_t *ctx, unsigned kind, zorn_handle_t handle)
{
    assert(zorn_resource_token(handle));
    int fd = zorn_resource_fd(ctx, kind, handle);
    int flags = fcntl(fd, F_GETFL);
    assert(flags >= 0 && (flags & O_NONBLOCK) && fcntl(fd, F_GETFD) == FD_CLOEXEC);
    return fd;
}

static void expect_closed(int fd)
{
    assert(fcntl(fd, F_GETFD) == -1 && errno == EBADF);
}

static void ready(int fd, short events)
{
    struct pollfd p = {.fd = fd, .events = events};
    assert(poll(&p, 1, 1000) == 1 && (p.revents & events));
}

typedef struct {
    zorn_handle_t handle;
    int fd;
    uint16_t port;
} listener_t;

static listener_t open_listener(const tcp_t *tcp, zorn_ctx_t *ctx)
{
    zorn_handle_t handle = tcp->listen(ctx, 0);
    int fd = checked_fd(ctx, ZORN_RESOURCE_TCP_LISTENER, handle);
    int64_t port = tcp->port(ctx, handle);
    assert(port > 0 && port <= UINT16_MAX);
    struct sockaddr_in bound = {0};
    socklen_t len = sizeof bound;
    assert(getsockname(fd, (struct sockaddr *)&bound, &len) == 0);
    assert(bound.sin_family == AF_INET && bound.sin_addr.s_addr == htonl(INADDR_LOOPBACK));
    assert(bound.sin_port == htons((uint16_t)port));
    return (listener_t){handle, fd, (uint16_t)port};
}

static int connect_peer(uint16_t port, int receive_buffer)
{
    int peer = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    assert(peer >= 0);
    if (receive_buffer)
        assert(setsockopt(peer, SOL_SOCKET, SO_RCVBUF, &receive_buffer, sizeof receive_buffer) == 0);
    struct sockaddr_in dest = {.sin_family = AF_INET, .sin_port = htons(port),
                               .sin_addr = {.s_addr = htonl(INADDR_LOOPBACK)}};
    if (connect(peer, (const struct sockaddr *)&dest, sizeof dest) != 0) {
        assert(errno == EINPROGRESS);
        ready(peer, POLLOUT);
        int error = 0;
        socklen_t len = sizeof error;
        assert(getsockopt(peer, SOL_SOCKET, SO_ERROR, &error, &len) == 0 && !error);
    }
    return peer;
}

static zorn_handle_t accept_stream(const tcp_t *tcp, zorn_ctx_t *ctx, listener_t listener)
{
    ready(listener.fd, POLLIN);
    zorn_handle_t stream = tcp->accept(ctx, listener.handle);
    int64_t error = tcp->accept_error(ctx, listener.handle);
    assert(zorn_resource_token(stream) && error == 0);
    return stream;
}

static void expect_accept_error(const tcp_t *tcp, zorn_ctx_t *ctx, zorn_handle_t listener, int expected)
{
    zorn_handle_t stream = tcp->accept(ctx, listener);
    int64_t error = tcp->accept_error(ctx, listener);
    assert(!stream.index && !stream.gen && error == -expected);
}

static void expect_bad_stream(const tcp_t *tcp, zorn_ctx_t *ctx, zorn_handle_t handle)
{
    uint8_t byte = 0;
    zorn_bytes_t buf = {&byte, 1, 1};
    assert(tcp->read(ctx, handle, &buf, 0, 1) == -EBADF);
    assert(tcp->write(ctx, handle, &buf, 0, 1) == -EBADF);
    assert(tcp->watch_read(ctx, handle, 7) == -EBADF);
    assert(tcp->watch_write(ctx, handle, 7) == -EBADF);
    assert(!tcp->close(ctx, handle));
}

static void check_windows(const tcp_t *tcp, zorn_ctx_t *ctx, zorn_handle_t stream, zorn_bytes_t *buf)
{
    zorn_bytes_t empty = {0};
    assert(tcp->read(ctx, stream, &empty, 0, 0) == 0);
    assert(tcp->write(ctx, stream, &empty, 0, 0) == 0);
    assert(tcp->read(ctx, stream, buf, buf->len, 0) == 0);
    assert(tcp->write(ctx, stream, buf, buf->len, 0) == 0);
    const size_t bad[][2] = {{buf->len, 1}, {buf->len + 1, 0}, {1, SIZE_MAX}, {SIZE_MAX, 1}};
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; ++i) {
        assert(tcp->read(ctx, stream, buf, bad[i][0], bad[i][1]) == -EINVAL);
        assert(tcp->write(ctx, stream, buf, bad[i][0], bad[i][1]) == -EINVAL);
    }
}

static void transfer_and_watch(const tcp_t *tcp, zorn_ctx_t *ctx)
{
    listener_t listener = open_listener(tcp, ctx);
    expect_accept_error(tcp, ctx, listener.handle, EAGAIN);
    assert(tcp->watch_listener(ctx, listener.handle, 0) == -EINVAL);
    assert(tcp->watch_listener(ctx, listener.handle, 1) == 0 && tcp->next(ctx) == 0);
    int peer = connect_peer(listener.port, 0);
    ready(listener.fd, POLLIN);
    assert(tcp->next(ctx) == 1 && tcp->next(ctx) == 0);
    zorn_handle_t stream = accept_stream(tcp, ctx, listener);
    int fd = checked_fd(ctx, ZORN_RESOURCE_TCP_STREAM, stream);

    expect_bad_stream(tcp, ctx, listener.handle);
    expect_accept_error(tcp, ctx, stream, EBADF);
    assert(tcp->port(ctx, stream) == -EBADF && !tcp->close_listener(ctx, stream));
    assert(tcp->watch_listener(ctx, stream, 1) == -EBADF);

    const uint8_t msg[] = {0, 0x80, 0xff, '\n', 0x1f};
    uint8_t storage[sizeof msg + 3] = {[0] = 0x5a, [sizeof msg + 1] = 0xa5, [sizeof msg + 2] = 0x55};
    zorn_bytes_t buf = {storage, sizeof storage - 1, sizeof storage};
    assert(tcp->read(ctx, stream, &buf, 0, 1) == -EAGAIN);
    check_windows(tcp, ctx, stream, &buf);
    assert(tcp->watch_read(ctx, stream, 2) == 0);
    assert(tcp->watch_write(ctx, stream, 2) == -EEXIST);
    assert(tcp->watch_write(ctx, stream, 3) == 0);
    ready(fd, POLLOUT);
    assert(tcp->next(ctx) == 3 && tcp->next(ctx) == 0);

    for (size_t i = 0; i < sizeof msg;) {
        ready(peer, POLLOUT);
        ssize_t sent = send(peer, msg + i, sizeof msg - i, 0);
        assert(sent > 0);
        i += (size_t)sent;
    }
    ready(fd, POLLIN);
    assert(tcp->next(ctx) == 2 && tcp->next(ctx) == 0);
    for (size_t i = 0; i < sizeof msg;) {
        ready(fd, POLLIN);
        int64_t n = tcp->read(ctx, stream, &buf, 1 + i, sizeof msg - i);
        assert(n > 0 && (uint64_t)n <= sizeof msg - i);
        i += (size_t)n;
    }
    assert(memcmp(storage + 1, msg, sizeof msg) == 0);
    assert(storage[0] == 0x5a && storage[sizeof msg + 1] == 0xa5 && storage[sizeof msg + 2] == 0x55);
    assert(shutdown(peer, SHUT_WR) == 0);
    ready(fd, POLLIN);
    assert(tcp->read(ctx, stream, &buf, 0, buf.len) == 0);

    for (size_t i = 0; i < sizeof msg;) {
        ready(fd, POLLOUT);
        int64_t n = tcp->write(ctx, stream, &buf, 1 + i, sizeof msg - i);
        assert(n > 0 && (uint64_t)n <= sizeof msg - i);
        i += (size_t)n;
    }
    uint8_t echo[sizeof msg];
    for (size_t i = 0; i < sizeof echo;) {
        ready(peer, POLLIN);
        ssize_t n = recv(peer, echo + i, sizeof echo - i, 0);
        assert(n > 0);
        i += (size_t)n;
    }
    assert(memcmp(echo, msg, sizeof msg) == 0);

    assert(tcp->watch_read(ctx, stream, 2) == 0 && tcp->watch_write(ctx, stream, 3) == 0);
    assert(tcp->close(ctx, stream));
    expect_closed(fd);
    expect_bad_stream(tcp, ctx, stream);
    /* Reuse IDs before polling, so lazy removal of stale watches cannot pass. */
    assert(tcp->watch_listener(ctx, listener.handle, 2) == 0);
    assert(tcp->watch_listener(ctx, listener.handle, 3) == 0);
    int pending = connect_peer(listener.port, 0);
    ready(listener.fd, POLLIN);
    assert(tcp->close_listener(ctx, listener.handle));
    expect_closed(listener.fd);
    assert(tcp->port(ctx, listener.handle) == -EBADF && !tcp->close_listener(ctx, listener.handle));
    expect_accept_error(tcp, ctx, listener.handle, EBADF);
    assert(tcp->watch_listener(ctx, listener.handle, 1) == -EBADF);
    listener_t replacement = open_listener(tcp, ctx);
    assert(tcp->watch_listener(ctx, replacement.handle, 2) == 0);
    assert(tcp->watch_listener(ctx, replacement.handle, 3) == 0 && tcp->next(ctx) == 0);
    assert(tcp->close_listener(ctx, replacement.handle));
    assert(close(pending) == 0 && close(peer) == 0);
}

static volatile sig_atomic_t saw_sigpipe;

static void on_sigpipe(int signum)
{
    (void)signum;
    saw_sigpipe = 1;
}

static void backpressure_and_sigpipe(const tcp_t *tcp, zorn_ctx_t *ctx)
{
    listener_t listener = open_listener(tcp, ctx);
    int small = 4096;
    int peer = connect_peer(listener.port, small);
    zorn_handle_t stream = accept_stream(tcp, ctx, listener);
    int fd = checked_fd(ctx, ZORN_RESOURCE_TCP_STREAM, stream);
    assert(setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &small, sizeof small) == 0);
    static uint8_t payload[256 * 1024];
    const zorn_bytes_t buf = {payload, sizeof payload, sizeof payload};
    bool short_write = false;
    int64_t n = 0;
    for (unsigned i = 0; i < 64; ++i) {
        n = tcp->write(ctx, stream, &buf, 0, buf.len);
        if (n == -EAGAIN) break;
        assert(n > 0 && (uint64_t)n <= buf.len);
        short_write |= (uint64_t)n < buf.len;
    }
    assert(n == -EAGAIN && short_write);

    const struct linger reset = {.l_onoff = 1, .l_linger = 0};
    assert(setsockopt(peer, SOL_SOCKET, SO_LINGER, &reset, sizeof reset) == 0);
    assert(close(peer) == 0);
    ready(fd, POLLERR | POLLHUP);
    struct sigaction action = {.sa_handler = on_sigpipe}, previous;
    sigset_t pipe_signal, previous_mask;
    assert(sigemptyset(&action.sa_mask) == 0 && sigaction(SIGPIPE, &action, &previous) == 0);
    assert(sigemptyset(&pipe_signal) == 0 && sigaddset(&pipe_signal, SIGPIPE) == 0);
    assert(sigprocmask(SIG_UNBLOCK, &pipe_signal, &previous_mask) == 0);
    /* The first write may consume ECONNRESET; EPIPE exercises SIGPIPE suppression. */
    for (unsigned i = 0; i < 4; ++i) {
        n = tcp->write(ctx, stream, &buf, 0, 1);
        if (n == -EPIPE) break;
        assert(n == -ECONNRESET);
    }
    assert(n == -EPIPE && !saw_sigpipe);
    assert(sigprocmask(SIG_SETMASK, &previous_mask, NULL) == 0);
    assert(sigaction(SIGPIPE, &previous, NULL) == 0);
    assert(tcp->close(ctx, stream) && tcp->close_listener(ctx, listener.handle));
}

static void rollback(const tcp_t *tcp, zorn_ctx_t *ctx, zorn_resources_t *table)
{
    listener_t listener = open_listener(tcp, ctx);
    int peer = connect_peer(listener.port, 0);
    zorn_handle_t stream = accept_stream(tcp, ctx, listener);
    int fd = checked_fd(ctx, ZORN_RESOURCE_TCP_STREAM, stream);
    assert(tcp->watch_write(ctx, stream, 10) == 0);
    uint64_t now = zorn_platform_clock_refresh();
    tcp->wait(ctx, 1000);
    const uint64_t deadline = table->poll.wait_deadline_ns;
    assert(table->poll.waiting && deadline == now + UINT64_C(1000000000));
    expect_accept_error(tcp, ctx, listener.handle, EAGAIN);

    int rejected_peer = connect_peer(listener.port, 0);
    zorn_resources_begin(table);
    assert(tcp->close(ctx, stream) && fcntl(fd, F_GETFD) == FD_CLOEXEC);
    expect_bad_stream(tcp, ctx, stream);
    assert(tcp->next(ctx) == 0);
    zorn_handle_t rejected = accept_stream(tcp, ctx, listener);
    int rejected_fd = checked_fd(ctx, ZORN_RESOURCE_TCP_STREAM, rejected);
    assert(tcp->watch_write(ctx, rejected, 11) == 0);
    assert(tcp->close_listener(ctx, listener.handle) && fcntl(listener.fd, F_GETFD) == FD_CLOEXEC);
    assert(tcp->port(ctx, listener.handle) == -EBADF);
    tcp->wait(ctx, 0);
    zorn_resources_finish(table, false);

    expect_closed(rejected_fd);
    assert(tcp->port(ctx, listener.handle) == listener.port);
    assert(tcp->accept_error(ctx, listener.handle) == -EAGAIN);
    expect_accept_error(tcp, ctx, listener.handle, EAGAIN);
    assert(table->poll.waiting && table->poll.wait_deadline_ns == deadline);
    assert(tcp->watch_write(ctx, stream, 11) == 0);
    ready(fd, POLLOUT);
    assert(tcp->next(ctx) == 10 && tcp->next(ctx) == 11 && tcp->next(ctx) == 0);
    int replacement_peer = connect_peer(listener.port, 0);
    zorn_handle_t replacement = accept_stream(tcp, ctx, listener);
    expect_bad_stream(tcp, ctx, rejected);
    assert(tcp->close(ctx, replacement));
    assert(tcp->close(ctx, stream) && tcp->close_listener(ctx, listener.handle));
    assert(close(replacement_peer) == 0 && close(rejected_peer) == 0 && close(peer) == 0);
}

static void exhausted_table(const tcp_t *tcp, zorn_ctx_t *ctx, zorn_resources_t *table)
{
    listener_t listener = open_listener(tcp, ctx);
    /* Retire the unused slots to exhaust the host table without changing the OS fd limit. */
    for (unsigned i = 0; i < ZORN_RESOURCE_LIMIT; ++i)
        if (!table->slots[i].kind) table->slots[i].gen = UINT32_MAX - 1;
    zorn_handle_t overflow = tcp->listen(ctx, 0);
    assert(!overflow.index && !overflow.gen);
    int peer = connect_peer(listener.port, 0);
    ready(listener.fd, POLLIN);
    expect_accept_error(tcp, ctx, listener.handle, EMFILE);
    assert(tcp->close_listener(ctx, listener.handle) && close(peer) == 0);
}
#endif

int main(void)
{
#ifdef __linux__
    alarm(10);
    const tcp_t tcp = resolve_tcp();
    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    transfer_and_watch(&tcp, &ctx);
    backpressure_and_sigpipe(&tcp, &ctx);
    rollback(&tcp, &ctx, &table);
    exhausted_table(&tcp, &ctx, &table);
    zorn_resources_destroy(&table);
    alarm(0);
#endif
    return 0;
}
