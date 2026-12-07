/* Closed-loop load driver for the sysio poll fan-in and Unix RPC tiers (see README.md).
 *
 *   driver fanin PORT CONNS WARMUP MESSAGES SIZE
 *   driver rpc PATH METHOD CLIENTS WARMUP REQUESTS
 *
 * Every connection keeps exactly one message or request in flight. The driver
 * checks every echoed byte and every reply, records latency from the send to the
 * complete response, and prints one JSON object. Any mismatch exits nonzero. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define MAX_CONNS 1024
#define MAX_SIZE 4096
#define LINE_MAX_BYTES 65536

struct conn {
    int fd;
    uint64_t seq;       /* messages completed on this connection */
    uint64_t started;   /* send time of the message in flight */
    int busy;           /* one message in flight */
    size_t have;        /* bytes of the reply received so far */
    char id[48];        /* RPC request id in flight */
    unsigned char buf[LINE_MAX_BYTES];
};

static struct conn *conns;
static int nconns;
static int epfd;
static uint64_t *latencies;
static uint64_t recorded, target, sent, completed, payload_bytes;
static int recording;

static void die(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    fputs("driver: ", stderr);
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
    exit(1);
}

static uint64_t now_ns(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}

static uint64_t parse_u64(const char *s, uint64_t max)
{
    char *end;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (!*s || *end || errno || v > max) die("invalid number: %s", s);
    return v;
}

static void write_exact(int fd, const void *p, size_t n)
{
    /* One small message per idle connection: the send buffer is empty, so a short
     * write would be a fault of the environment, not backpressure to wait out. */
    ssize_t w;
    do w = send(fd, p, n, MSG_NOSIGNAL); while (w < 0 && errno == EINTR);
    if (w != (ssize_t)n) die("short send on idle connection: %zd of %zu (%s)", w, n, strerror(errno));
}

static void watch(int fd, int index)
{
    struct epoll_event ev = {.events = EPOLLIN | EPOLLRDHUP, .data.u32 = (uint32_t)index};
    if (epoll_ctl(epfd, EPOLL_CTL_ADD, fd, &ev) < 0) die("epoll_ctl: %s", strerror(errno));
}

static void nonblocking(int fd)
{
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0) die("fcntl: %s", strerror(errno));
}

static int cmp_u64(const void *a, const void *b)
{
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}

static uint64_t rank(uint64_t num, uint64_t den)
{
    /* Nearest rank: the ceil(q * n)-th smallest sample. */
    uint64_t index = (recorded * num + den - 1) / den;
    return latencies[index ? index - 1 : 0];
}

static void finish_one(struct conn *c)
{
    uint64_t done = now_ns();
    if (recording) latencies[recorded++] = done - c->started;
    c->busy = 0;
    c->have = 0;
    c->seq++;
    completed++;
}

/* ---- fan-in echo ------------------------------------------------------- */

static size_t msg_size;

static unsigned char pattern_byte(int index, uint64_t seq, size_t j)
{
    return (unsigned char)(((uint64_t)index * 31u + seq * 7u + j * 13u + 1u) & 0xffu);
}

static void fanin_send(int index)
{
    struct conn *c = &conns[index];
    unsigned char msg[MAX_SIZE];
    for (size_t j = 0; j < msg_size; ++j) msg[j] = pattern_byte(index, c->seq, j);
    c->busy = 1;
    c->have = 0;
    c->started = now_ns();
    write_exact(c->fd, msg, msg_size);
    sent++;
}

static void fanin_readable(int index)
{
    struct conn *c = &conns[index];
    for (;;) {
        if (!c->busy) die("connection %d: unsolicited bytes", index);
        ssize_t r = recv(c->fd, c->buf + c->have, msg_size - c->have, 0);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
        if (r < 0) die("connection %d: recv: %s", index, strerror(errno));
        if (r == 0) die("connection %d: server closed the connection", index);
        for (ssize_t j = 0; j < r; ++j)
            if (c->buf[c->have + (size_t)j] != pattern_byte(index, c->seq, c->have + (size_t)j))
                die("connection %d: echoed byte %zu differs", index, c->have + (size_t)j);
        c->have += (size_t)r;
        if (c->have < msg_size) continue;
        payload_bytes += msg_size;
        finish_one(c);
        if (sent < target) fanin_send(index);
        return;
    }
}

/* ---- Unix NDJSON RPC --------------------------------------------------- */

static const char *rpc_method;

static void rpc_send(int index)
{
    struct conn *c = &conns[index];
    char line[256];
    snprintf(c->id, sizeof c->id, "c%d-%llu", index, (unsigned long long)c->seq);
    const char *params = strcmp(rpc_method, "state") == 0 ? "{\"path\":\"mode\"}" : "{}";
    int len = snprintf(line, sizeof line, "{\"v\":1,\"id\":\"%s\",\"method\":\"%s\",\"params\":%s}\n",
                       c->id, rpc_method, params);
    c->busy = 1;
    c->have = 0;
    c->started = now_ns();
    write_exact(c->fd, line, (size_t)len);
    sent++;
}

static void rpc_check(int index, const char *line, size_t len)
{
    struct conn *c = &conns[index];
    char key[80];
    snprintf(key, sizeof key, "\"id\":\"%s\"", c->id);
    if (!memmem(line, len, key, strlen(key))) die("connection %d: reply lacks %s: %.*s", index, key, (int)len, line);
    if (!memmem(line, len, "\"ok\":true", 9)) die("connection %d: reply not ok: %.*s", index, (int)len, line);
    const char *field = strcmp(rpc_method, "state") == 0 ? "\"value\":" : "\"pid\":";
    if (!memmem(line, len, field, strlen(field))) die("connection %d: reply lacks %s: %.*s", index, field, (int)len, line);
    if (line[0] != '{' || line[len - 1] != '}') die("connection %d: reply is not one object: %.*s", index, (int)len, line);
}

static void rpc_readable(int index)
{
    struct conn *c = &conns[index];
    for (;;) {
        if (c->have == sizeof c->buf) die("connection %d: reply longer than %d bytes", index, LINE_MAX_BYTES);
        ssize_t r = recv(c->fd, c->buf + c->have, sizeof c->buf - c->have, 0);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
        if (r < 0) die("connection %d: recv: %s", index, strerror(errno));
        if (r == 0) die("connection %d: server closed the connection", index);
        if (!c->busy) die("connection %d: unsolicited reply", index);
        unsigned char *nl = memchr(c->buf + c->have, '\n', (size_t)r);
        c->have += (size_t)r;
        if (!nl) continue;
        size_t len = (size_t)(nl - c->buf);
        if (len + 1 != c->have) die("connection %d: more than one reply line", index);
        rpc_check(index, (const char *)c->buf, len);
        payload_bytes += len + 1;
        finish_one(c);
        if (sent < target) rpc_send(index);
        return;
    }
}

/* ---- common closed loop ------------------------------------------------ */

static void phase(uint64_t count, int record, void (*send_one)(int), void (*readable)(int))
{
    target = sent + count;
    uint64_t goal = completed + count;
    recording = record;
    for (int i = 0; i < nconns && sent < target; ++i) send_one(i);
    struct epoll_event events[256];
    while (completed < goal) {
        int n = epoll_wait(epfd, events, 256, 30000);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) die("epoll_wait: %s", strerror(errno));
        if (n == 0) die("no progress for 30 s (%llu of %llu complete)", (unsigned long long)completed,
                        (unsigned long long)goal);
        for (int i = 0; i < n; ++i) readable((int)events[i].data.u32);
    }
    for (int i = 0; i < nconns; ++i)
        if (conns[i].busy) die("connection %d still busy after the phase", i);
}

static void report(const char *unit, uint64_t count, uint64_t elapsed)
{
    qsort(latencies, recorded, sizeof *latencies, cmp_u64);
    printf("{\"%s\":%llu,\"connections\":%d,\"payload_bytes\":%llu,\"elapsed_ns\":%llu,"
           "\"per_second\":%.3f,\"latency_ns\":{\"p50\":%llu,\"p95\":%llu,\"p99\":%llu,\"p99_9\":%llu}}\n",
           unit, (unsigned long long)count, nconns, (unsigned long long)payload_bytes,
           (unsigned long long)elapsed, (double)count * 1e9 / (double)elapsed,
           (unsigned long long)rank(50, 100), (unsigned long long)rank(95, 100),
           (unsigned long long)rank(99, 100), (unsigned long long)rank(999, 1000));
}

static void run(uint64_t warmup, uint64_t count, const char *unit, void (*send_one)(int), void (*readable)(int))
{
    latencies = calloc(count ? count : 1, sizeof *latencies);
    if (!latencies) die("out of memory");
    phase(warmup, 0, send_one, readable);
    payload_bytes = 0;
    uint64_t start = now_ns();
    phase(count, 1, send_one, readable);
    uint64_t elapsed = now_ns() - start;
    if (recorded != count) die("recorded %llu of %llu samples", (unsigned long long)recorded, (unsigned long long)count);
    for (int i = 0; i < nconns; ++i)
        if (close(conns[i].fd) < 0) die("close: %s", strerror(errno));
    report(unit, count, elapsed);
}

int main(int argc, char **argv)
{
    if (argc == 7 && strcmp(argv[1], "fanin") == 0) {
        uint16_t port = (uint16_t)parse_u64(argv[2], 65535);
        nconns = (int)parse_u64(argv[3], MAX_CONNS);
        uint64_t warmup = parse_u64(argv[4], UINT64_MAX / 2), count = parse_u64(argv[5], UINT64_MAX / 2);
        msg_size = (size_t)parse_u64(argv[6], MAX_SIZE);
        if (!nconns || !msg_size || warmup < (uint64_t)nconns || !count) die("need CONNS >= 1, SIZE >= 1, WARMUP >= CONNS");
        conns = calloc((size_t)nconns, sizeof *conns);
        epfd = epoll_create1(EPOLL_CLOEXEC);
        if (!conns || epfd < 0) die("setup failed");
        struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(port)};
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        for (int i = 0; i < nconns; ++i) {
            int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
            int one = 1;
            if (fd < 0 || connect(fd, (struct sockaddr *)&addr, sizeof addr) < 0)
                die("connect %d: %s", i, strerror(errno));
            if (setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one) < 0) die("TCP_NODELAY: %s", strerror(errno));
            nonblocking(fd);
            conns[i].fd = fd;
            watch(fd, i);
        }
        run(warmup, count, "messages", fanin_send, fanin_readable);
        return 0;
    }
    if (argc == 7 && strcmp(argv[1], "rpc") == 0) {
        rpc_method = argv[3];
        if (strcmp(rpc_method, "ping") != 0 && strcmp(rpc_method, "state") != 0) die("METHOD is ping or state");
        nconns = (int)parse_u64(argv[4], MAX_CONNS);
        uint64_t warmup = parse_u64(argv[5], UINT64_MAX / 2), count = parse_u64(argv[6], UINT64_MAX / 2);
        if (!nconns || warmup < (uint64_t)nconns || !count) die("need CLIENTS >= 1, WARMUP >= CLIENTS");
        conns = calloc((size_t)nconns, sizeof *conns);
        epfd = epoll_create1(EPOLL_CLOEXEC);
        if (!conns || epfd < 0) die("setup failed");
        struct sockaddr_un addr = {.sun_family = AF_UNIX};
        if (strlen(argv[2]) >= sizeof addr.sun_path) die("socket path too long");
        strcpy(addr.sun_path, argv[2]);
        for (int i = 0; i < nconns; ++i) {
            int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
            if (fd < 0 || connect(fd, (struct sockaddr *)&addr, sizeof addr) < 0)
                die("connect %d: %s", i, strerror(errno));
            nonblocking(fd);
            conns[i].fd = fd;
            watch(fd, i);
        }
        run(warmup, count, "requests", rpc_send, rpc_readable);
        return 0;
    }
    fputs("usage: driver fanin PORT CONNS WARMUP MESSAGES SIZE | rpc PATH METHOD CLIENTS WARMUP REQUESTS\n", stderr);
    return 2;
}
