#define _XOPEN_SOURCE 700
#include "zorn_platform.h"
#include "zorn_native.h"
#include "zorn_resource.h"
#include "../../providers/event/event.h"

#include <errno.h>
#include <dlfcn.h>
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <poll.h>
#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include "../../providers/sound/client.inc"
#include "../../providers/window/client.inc"

/* Every provider is reachable from cell code. Its native stack use must be
 * boundable from machine code; staged records never call the external sink
 * on the cell stack. */

/* ==== Clock ================================================================== */

static _Atomic uint64_t clock_published;

ZORN_SERVICE static uint64_t clock_read_published(void)
{
    return atomic_load_explicit(&clock_published, memory_order_acquire);
}

ZORN_SERVICE static void clock_publish(uint64_t now)
{
    uint64_t old = atomic_load_explicit(&clock_published, memory_order_relaxed);
    while (old < now &&
           !atomic_compare_exchange_weak_explicit(&clock_published, &old, now,
                                                  memory_order_release, memory_order_relaxed)) {
    }
}

ZORN_SERVICE static uint64_t zorn_clock_now_ns(zorn_ctx_t *ctx)
{
    (void)ctx;
    struct timespec ts;
#ifdef __linux__
    if (syscall(SYS_clock_gettime, CLOCK_MONOTONIC, &ts) != 0)
#else
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
#endif
        return clock_read_published();
    uint64_t now = (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
    clock_publish(now);
    return now;
}

uint64_t zorn_platform_clock_refresh(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
        return atomic_load_explicit(&clock_published, memory_order_relaxed);
    uint64_t now = (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
    clock_publish(now);
    return now;
}

/* ==== Log ==================================================================== */

static void stderr_sink(void *user, const char *bytes, size_t len)
{
    (void)user;
    flockfile(stderr);
    if (len != 0) fwrite(bytes, 1, len, stderr);
    fputc('\n', stderr);
    funlockfile(stderr);
}

static zorn_platform_log_sink_t log_sink = stderr_sink;
static void *sink_user;

void zorn_platform_set_log_sink(zorn_platform_log_sink_t fn, void *user)
{
    log_sink = fn ? fn : stderr_sink;
    sink_user = user;
}

/* Per-thread record buffer for one guarded activation (DESIGN.md §8.5): 64 KiB
 * in all, each record taking a 5-byte header (kind, then the payload length as a
 * native-endian uint32_t) followed by its payload: the string bytes, or the raw
 * 8-byte int64_t/double. Once a record has been dropped, every later record of
 * the activation is dropped too, so the delivered lines are a gap-free prefix. */
enum { LOG_CAPACITY = 64 * 1024, LOG_HEADER = 5 };
enum { LOG_REC_STR = 1, LOG_REC_I64, LOG_REC_F64, LOG_REC_OUT };

static _Thread_local struct {
    size_t used; /* committed bytes; updated last */
    uint64_t dropped;
    unsigned char bytes[LOG_CAPACITY];
} log_buf;

ZORN_SERVICE static unsigned char *log_begin(unsigned char kind, size_t len)
{
    size_t room = LOG_CAPACITY - log_buf.used;
    if (log_buf.dropped != 0 || room < LOG_HEADER || len > room - LOG_HEADER) {
        ++log_buf.dropped;
        return NULL;
    }
    unsigned char *p = log_buf.bytes + log_buf.used;
    uint32_t n = (uint32_t)len;
    p[0] = kind;
    memcpy(p + 1, &n, sizeof n);
    return p + LOG_HEADER;
}

ZORN_SERVICE static void log_commit(size_t len)
{
    /* A nonlocal exit before this store leaves only uncommitted bytes. */
    atomic_signal_fence(memory_order_release);
    log_buf.used += LOG_HEADER + len;
}

ZORN_SERVICE static void zorn_log_str(zorn_ctx_t *ctx, zorn_str_t str)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_STR, str.len);
    if (p) {
        if (str.len != 0) memcpy(p, str.ptr, str.len);
        log_commit(str.len);
    }
}

/* println (DESIGN.md §10.6.1): one output record, staged like a log record. */
ZORN_SERVICE static void zorn_stdout_line(zorn_ctx_t *ctx, zorn_str_t str)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_OUT, str.len);
    if (p) {
        if (str.len != 0) memcpy(p, str.ptr, str.len);
        log_commit(str.len);
    }
}

ZORN_SERVICE static void zorn_log_i64(zorn_ctx_t *ctx, int64_t n)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_I64, sizeof n);
    if (p) {
        /* Keep scalar copies constant-width; no indexed copy from the cell stack. */
        memcpy(p, &n, sizeof n);
        log_commit(sizeof n);
    }
}

ZORN_SERVICE static void zorn_log_f64(zorn_ctx_t *ctx, double x)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_F64, sizeof x);
    if (p) {
        memcpy(p, &x, sizeof x);
        log_commit(sizeof x);
    }
}

/* The program's standard output (DESIGN.md §10.6.1). Write failures are ignored. */
static int output_fd = STDOUT_FILENO;
static int error_fd = STDERR_FILENO;

void zorn_platform_set_stderr_fd(int fd)
{
    error_fd = fd;
}

/* Bounds checks precede pointer arithmetic, including on an empty Bytes. */
ZORN_SERVICE static bool stream_range(const zorn_bytes_t *buf, uint64_t start, uint64_t count)
{
    return start <= buf->len && count <= buf->len - start;
}
#include "tcp.inc"
#include "files.inc"
#include "process.inc"


ZORN_SERVICE static int64_t zorn_stdin_read(zorn_ctx_t *ctx, zorn_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (count == 0) return 0;
    ssize_t n = ZORN_SYS_READ(STDIN_FILENO, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : n;
}

ZORN_SERVICE static int64_t stream_write(int fd, const zorn_bytes_t *buf, uint64_t start, uint64_t count)
{
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (count == 0) return 0;
    ssize_t n = ZORN_SYS_WRITE(fd, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : n;
}

ZORN_SERVICE static int64_t zorn_stdout_write(zorn_ctx_t *ctx, const zorn_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    return stream_write(output_fd, buf, start, count);
}

ZORN_SERVICE static int64_t zorn_stderr_write(zorn_ctx_t *ctx, const zorn_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    return stream_write(error_fd, buf, start, count);
}

ZORN_SERVICE static int64_t stream_wait_writable(int fd, uint32_t timeout_ms)
{
    if (fd < 0) return -EBADF;
    if (timeout_ms > INT_MAX) return -EINVAL;
    struct pollfd stream = {.fd = fd, .events = POLLOUT};
    long ready = ZORN_SYS_POLL(&stream, 1, (int)timeout_ms);
    if (ready < 0) return -(int64_t)errno;
    if (stream.revents & POLLNVAL) return -EBADF;
    return ready;
}

ZORN_SERVICE static int64_t zorn_stdout_wait_writable(zorn_ctx_t *ctx, uint32_t timeout_ms)
{
    (void)ctx;
    return stream_wait_writable(output_fd, timeout_ms);
}

ZORN_SERVICE static int64_t zorn_stderr_wait_writable(zorn_ctx_t *ctx, uint32_t timeout_ms)
{
    (void)ctx;
    return stream_wait_writable(error_fd, timeout_ms);
}

void zorn_platform_set_output_fd(int fd)
{
    output_fd = fd;
}

static void write_all(int fd, const unsigned char *bytes, size_t len)
{
    while (len != 0) {
        ssize_t n = write(fd, bytes, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return;
        bytes += n;
        len -= (size_t)n;
    }
}

static void deliver_output(const unsigned char *bytes, size_t len)
{
    write_all(output_fd, bytes, len);
    write_all(output_fd, (const unsigned char *)"\n", 1);
}

static void deliver_formatted(const char *buf, int len, size_t cap)
{
    if (len >= 0 && (size_t)len < cap) log_sink(sink_user, buf, (size_t)len);
}

void zorn_platform_log_flush(void)
{
    const size_t used = log_buf.used;
    const uint64_t dropped = log_buf.dropped;
    size_t at = 0;
    while (used - at >= LOG_HEADER) {
        const unsigned char *p = log_buf.bytes + at;
        uint32_t n;
        memcpy(&n, p + 1, sizeof n);
        const unsigned char *payload = p + LOG_HEADER;
        char buf[64];
        if (p[0] == LOG_REC_STR) {
            log_sink(sink_user, (const char *)payload, n);
        } else if (p[0] == LOG_REC_OUT) {
            deliver_output(payload, n);
        } else if (p[0] == LOG_REC_I64) {
            int64_t v;
            memcpy(&v, payload, sizeof v);
            deliver_formatted(buf, snprintf(buf, sizeof buf, "%" PRId64, v), sizeof buf);
        } else if (p[0] == LOG_REC_F64) {
            double v;
            memcpy(&v, payload, sizeof v);
            deliver_formatted(buf, snprintf(buf, sizeof buf, "%.*g", DBL_DECIMAL_DIG, v), sizeof buf);
        }
        at += LOG_HEADER + (size_t)n;
    }
    if (dropped != 0) {
        char buf[64];
        deliver_formatted(buf, snprintf(buf, sizeof buf, "zorn: %" PRIu64 " log records dropped",
                                        dropped), sizeof buf);
    }
    log_buf.used = 0;
    log_buf.dropped = 0;
}

/* ==== Program arguments ====================================================== */

/* The host's --arg values (DESIGN.md §10.6.5), with their lengths computed on the
 * host side so that the providers below make no libc call. They live as long as the process. */
static const char *const *arg_values;
static const size_t *arg_lens;
static size_t arg_total;

bool zorn_platform_set_args(size_t count, const char *const *values)
{
    size_t *lens = NULL;
    if (count != 0) {
        lens = calloc(count, sizeof *lens);
        if (!lens) return false;
        for (size_t i = 0; i < count; ++i) lens[i] = strlen(values[i]);
    }
    free((void *)arg_lens);
    arg_values = values;
    arg_lens = lens;
    arg_total = count;
    return true;
}

ZORN_SERVICE static size_t zorn_arg_count(zorn_ctx_t *ctx)
{
    (void)ctx;
    return arg_total;
}

ZORN_SERVICE static size_t zorn_arg_len(zorn_ctx_t *ctx, size_t i)
{
    (void)ctx;
    return i < arg_total ? arg_lens[i] : 0;
}

ZORN_SERVICE static uint8_t zorn_arg_byte(zorn_ctx_t *ctx, size_t i, size_t j)
{
    (void)ctx;
    return i < arg_total && j < arg_lens[i] ? (uint8_t)arg_values[i][j] : 0;
}


/* ==== Readiness and timers =================================================== */

ZORN_SERVICE static int64_t zorn_poll_watch_event(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t id)
{
    return zorn_resources_poll_watch(ctx, ZORN_RESOURCE_EVENT, h, id, POLLIN);
}

ZORN_SERVICE static int64_t zorn_poll_timer(zorn_ctx_t *ctx, uint64_t id, uint32_t ms)
{
    return zorn_resources_poll_timer(ctx, id, ms, clock_read_published());
}

ZORN_SERVICE static bool zorn_poll_cancel(zorn_ctx_t *ctx, uint64_t id)
{
    return zorn_resources_poll_cancel(ctx, id);
}

ZORN_SERVICE static int64_t zorn_poll_next(zorn_ctx_t *ctx)
{
    return zorn_resources_poll_next(ctx, clock_read_published());
}

ZORN_SERVICE static void zorn_poll_wait(zorn_ctx_t *ctx, uint32_t ms)
{
    zorn_resources_poll_wait(ctx, ms, clock_read_published());
}

/* ==== Math =================================================================== */

/* floor/ceil on the IEEE representation: bit-exact with C floor/ceil for every
 * non-NaN input (signed zeros preserved), and a NaN for a NaN. */
ZORN_SERVICE static float bits_to_f32(uint32_t u)
{
    float x;
    memcpy(&x, &u, sizeof x);
    return x;
}

ZORN_SERVICE static double bits_to_f64(uint64_t u)
{
    double x;
    memcpy(&x, &u, sizeof x);
    return x;
}

/* up selects ceil; otherwise floor. */
ZORN_SERVICE static float round_f32(float x, bool up)
{
    uint32_t u;
    memcpy(&u, &x, sizeof u);
    const bool neg = (u >> 31) != 0;
    const int e = (int)((u >> 23) & 0xffu) - 127;
    if (e >= 23) return x; /* integral, infinite or NaN */
    if (e < 0) {           /* |x| < 1 */
        if ((u << 1) == 0) return x;
        if (neg) return up ? -0.0f : -1.0f;
        return up ? 1.0f : 0.0f;
    }
    const uint32_t frac = UINT32_C(0x007fffff) >> e;
    if ((u & frac) == 0) return x;
    if (neg != up) u += frac; /* away from zero; a carry into the exponent is exact */
    return bits_to_f32(u & ~frac);
}

ZORN_SERVICE static double round_f64(double x, bool up)
{
    uint64_t u;
    memcpy(&u, &x, sizeof u);
    const bool neg = (u >> 63) != 0;
    const int e = (int)((u >> 52) & 0x7ffu) - 1023;
    if (e >= 52) return x;
    if (e < 0) {
        if ((u << 1) == 0) return x;
        if (neg) return up ? -0.0 : -1.0;
        return up ? 1.0 : 0.0;
    }
    const uint64_t frac = UINT64_C(0x000fffffffffffff) >> e;
    if ((u & frac) == 0) return x;
    if (neg != up) u += frac;
    return bits_to_f64(u & ~frac);
}

ZORN_SERVICE static float zorn_floor_f32(zorn_ctx_t *ctx, float x) { (void)ctx; return round_f32(x, false); }
ZORN_SERVICE static float zorn_ceil_f32(zorn_ctx_t *ctx, float x) { (void)ctx; return round_f32(x, true); }
ZORN_SERVICE static double zorn_floor_f64(zorn_ctx_t *ctx, double x) { (void)ctx; return round_f64(x, false); }
ZORN_SERVICE static double zorn_ceil_f64(zorn_ctx_t *ctx, double x) { (void)ctx; return round_f64(x, true); }

/* platform.o is compiled with -fno-math-errno, so these are single instructions. */
ZORN_SERVICE static float zorn_sqrt_f32(zorn_ctx_t *ctx, float x) { (void)ctx; return sqrtf(x); }
ZORN_SERVICE static double zorn_sqrt_f64(zorn_ctx_t *ctx, double x) { (void)ctx; return sqrt(x); }

#define PARAMS(...) ((const zorn_platform_param_t[]){__VA_ARGS__, {NULL, NULL}})
#define LOG_IMPORT(type, param, mode, doc) \
    {"zorn_log_" #type, "fn zorn_log_" #type "(" param ") caps [log] -> void", "log", \
     (zorn_fnptr_t)zorn_log_##type, doc, PARAMS({mode, #type}), "void", false}
#define MATH_IMPORT(op, type, doc) \
    {"zorn_" #op "_" #type, "fn zorn_" #op "_" #type "(" #type ") -> " #type, NULL, \
     (zorn_fnptr_t)zorn_##op##_##type, doc, PARAMS({"value", #type}), #type, false}
#define STREAM_IMPORT(stream, op, mode, doc) \
    {"zorn_" #stream "_" #op, "fn zorn_" #stream "_" #op "(" mode " Bytes, usize, usize) caps [" #stream "] -> i64", \
     #stream, (zorn_fnptr_t)zorn_##stream##_##op, doc, PARAMS({mode, "Bytes"}, {"value", "usize"}, {"value", "usize"}), \
     "i64", true}
#define EVENT_HANDLE "Handle<EventCounter>"
#define TCP_LISTENER "Handle<TcpListener>"
#define TCP_STREAM "Handle<TcpStream>"
#define CHILD_HANDLE "Handle<Child>"

static const zorn_platform_import_t imports[] = {
    {"zorn_clock_now_ns", "fn zorn_clock_now_ns() caps [clock] -> u64", "clock",
     (zorn_fnptr_t)zorn_clock_now_ns, "Read monotonic time in nanoseconds.", NULL, "u64", false},
    LOG_IMPORT(str, "in str", "in", "Write a UTF-8 log record."),
    LOG_IMPORT(i64, "i64", "value", "Write a signed integer log record."),
    LOG_IMPORT(f64, "f64", "value", "Write a floating-point log record."),
    {"zorn_stdout_line", "fn zorn_stdout_line(in str) caps [stdout] -> void", "stdout",
     (zorn_fnptr_t)zorn_stdout_line, "Write a UTF-8 line to standard output.", PARAMS({"in", "str"}), "void", false},
    STREAM_IMPORT(stdin, read, "inout", "Read bytes from standard input."),
    STREAM_IMPORT(stdout, write, "in", "Write bytes to standard output."),
    STREAM_IMPORT(stderr, write, "in", "Write bytes to standard error."),
    {"zorn_stdout_wait_writable", "fn zorn_stdout_wait_writable(u32) caps [stdout] -> i64", "stdout",
     (zorn_fnptr_t)zorn_stdout_wait_writable, "Wait up to a timeout in milliseconds for standard output to become writable.",
     PARAMS({"value", "u32"}), "i64", true},
    {"zorn_stderr_wait_writable", "fn zorn_stderr_wait_writable(u32) caps [stderr] -> i64", "stderr",
     (zorn_fnptr_t)zorn_stderr_wait_writable, "Wait up to a timeout in milliseconds for standard error to become writable.",
     PARAMS({"value", "u32"}), "i64", true},
    {"zorn_arg_count", "fn zorn_arg_count() caps [args] -> usize", "args",
     (zorn_fnptr_t)zorn_arg_count, "Count the program arguments.", NULL, "usize", false},
    {"zorn_arg_len", "fn zorn_arg_len(usize) caps [args] -> usize", "args",
     (zorn_fnptr_t)zorn_arg_len, "Return the byte length of a program argument, or 0 past the last.",
     PARAMS({"value", "usize"}), "usize", false},
    {"zorn_arg_byte", "fn zorn_arg_byte(usize, usize) caps [args] -> u8", "args",
     (zorn_fnptr_t)zorn_arg_byte, "Return one byte of a program argument, or 0 out of range.",
     PARAMS({"value", "usize"}, {"value", "usize"}), "u8", false},
    {"zorn_event_open", "fn zorn_event_open() caps [event] -> " EVENT_HANDLE, "event",
     (zorn_fnptr_t)zorn_event_open, "Open a nonblocking event counter, or return an invalid handle.",
     NULL, EVENT_HANDLE, false},
    {"zorn_event_add", "fn zorn_event_add(" EVENT_HANDLE ", u64) caps [event] -> i64", "event",
     (zorn_fnptr_t)zorn_event_add, "Add to an event counter; return 0 or a negative errno.",
     PARAMS({"value", EVENT_HANDLE}, {"value", "u64"}), "i64", false},
    {"zorn_event_take", "fn zorn_event_take(" EVENT_HANDLE ") caps [event] -> i64", "event",
     (zorn_fnptr_t)zorn_event_take, "Take and reset an event counter; return the count (at most INT64_MAX) or a negative errno.",
     PARAMS({"value", EVENT_HANDLE}), "i64", false},
    {"zorn_event_close", "fn zorn_event_close(" EVENT_HANDLE ") caps [event] -> bool", "event",
     (zorn_fnptr_t)zorn_event_close, "Close an event counter; return false if the handle is stale.",
     PARAMS({"value", EVENT_HANDLE}), "bool", false},
    {"zorn_poll_watch_event", "fn zorn_poll_watch_event(" EVENT_HANDLE ", u64) caps [event] -> i64", "event",
     (zorn_fnptr_t)zorn_poll_watch_event, "Watch an event counter for one readable notification.",
     PARAMS({"value", EVENT_HANDLE}, {"value", "u64"}), "i64", false},
    {"zorn_poll_timer", "fn zorn_poll_timer(u64, u32) caps [poll] -> i64", "poll",
     (zorn_fnptr_t)zorn_poll_timer, "Register a one-shot monotonic timer.",
     PARAMS({"value", "u64"}, {"value", "u32"}), "i64", false},
    {"zorn_poll_cancel", "fn zorn_poll_cancel(u64) caps [poll] -> bool", "poll",
     (zorn_fnptr_t)zorn_poll_cancel, "Cancel a pending readiness or timer notification.",
     PARAMS({"value", "u64"}), "bool", false},
    {"zorn_poll_next", "fn zorn_poll_next() caps [poll] -> i64", "poll",
     (zorn_fnptr_t)zorn_poll_next, "Take the lowest ready identifier without blocking.", NULL, "i64", false},
    {"zorn_poll_wait", "fn zorn_poll_wait(u32) caps [poll] -> void", "poll",
     (zorn_fnptr_t)zorn_poll_wait, "Wait between activations for readiness or a timeout.",
     PARAMS({"value", "u32"}), "void", false},
#include "../../providers/sound/imports.inc"
#include "../../providers/window/imports.inc"
    {"zorn_tcp_listen", "fn zorn_tcp_listen(u16) caps [tcp] -> " TCP_LISTENER, "tcp",
     (zorn_fnptr_t)zorn_tcp_listen, "Listen on loopback, or return an invalid handle.",
     PARAMS({"value", "u16"}), TCP_LISTENER, false},
    {"zorn_tcp_port", "fn zorn_tcp_port(" TCP_LISTENER ") caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_tcp_port, "Return the listener's port, or a negative errno.",
     PARAMS({"value", TCP_LISTENER}), "i64", false},
    {"zorn_tcp_accept", "fn zorn_tcp_accept(" TCP_LISTENER ") caps [tcp] -> " TCP_STREAM, "tcp",
     (zorn_fnptr_t)zorn_tcp_accept, "Accept one connection, or return an invalid handle.",
     PARAMS({"value", TCP_LISTENER}), TCP_STREAM, false},
    {"zorn_tcp_accept_error", "fn zorn_tcp_accept_error(" TCP_LISTENER ") caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_tcp_accept_error, "Return the last accept result, or a negative errno.",
     PARAMS({"value", TCP_LISTENER}), "i64", false},
    {"zorn_tcp_read", "fn zorn_tcp_read(" TCP_STREAM ", inout Bytes, usize, usize) caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_tcp_read, "Read bytes from a TCP stream without blocking.",
     PARAMS({"value", TCP_STREAM}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"zorn_tcp_write", "fn zorn_tcp_write(" TCP_STREAM ", in Bytes, usize, usize) caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_tcp_write, "Write bytes to a TCP stream without blocking.",
     PARAMS({"value", TCP_STREAM}, {"in", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"zorn_tcp_close_listener", "fn zorn_tcp_close_listener(" TCP_LISTENER ") caps [tcp] -> bool", "tcp",
     (zorn_fnptr_t)zorn_tcp_close_listener, "Close a TCP listener; return false if the handle is stale.",
     PARAMS({"value", TCP_LISTENER}), "bool", false},
    {"zorn_tcp_close", "fn zorn_tcp_close(" TCP_STREAM ") caps [tcp] -> bool", "tcp",
     (zorn_fnptr_t)zorn_tcp_close, "Close a TCP stream; return false if the handle is stale.",
     PARAMS({"value", TCP_STREAM}), "bool", false},
    {"zorn_poll_watch_tcp_listener", "fn zorn_poll_watch_tcp_listener(" TCP_LISTENER ", u64) caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_poll_watch_tcp_listener, "Watch a TCP listener for one readable notification.",
     PARAMS({"value", TCP_LISTENER}, {"value", "u64"}), "i64", false},
    {"zorn_poll_watch_tcp_read", "fn zorn_poll_watch_tcp_read(" TCP_STREAM ", u64) caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_poll_watch_tcp_read, "Watch a TCP stream for one readable notification.",
     PARAMS({"value", TCP_STREAM}, {"value", "u64"}), "i64", false},
    {"zorn_poll_watch_tcp_write", "fn zorn_poll_watch_tcp_write(" TCP_STREAM ", u64) caps [tcp] -> i64", "tcp",
     (zorn_fnptr_t)zorn_poll_watch_tcp_write, "Watch a TCP stream for one writable notification.",
     PARAMS({"value", TCP_STREAM}, {"value", "u64"}), "i64", false},
#include "files_imports.inc"
    {"zorn_process_start", "fn zorn_process_start(in Bytes, in Bytes) caps [process] -> " CHILD_HANDLE, "process",
     (zorn_fnptr_t)zorn_process_start, "Start a child asynchronously using an absolute path and NUL-separated arguments.",
     PARAMS({"in", "Bytes"}, {"in", "Bytes"}), CHILD_HANDLE, false},
    {"zorn_process_status", "fn zorn_process_status(" CHILD_HANDLE ") caps [process] -> i64", "process",
     (zorn_fnptr_t)zorn_process_status, "Return the child status without blocking.", PARAMS({"value", CHILD_HANDLE}), "i64", false},
    {"zorn_process_write", "fn zorn_process_write(" CHILD_HANDLE ", in Bytes, usize, usize) caps [process] -> i64", "process",
     (zorn_fnptr_t)zorn_process_write, "Write bytes to child standard input without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"in", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"zorn_process_stdout", "fn zorn_process_stdout(" CHILD_HANDLE ", inout Bytes, usize, usize) caps [process] -> i64", "process",
     (zorn_fnptr_t)zorn_process_stdout, "Read bytes from child standard output without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"zorn_process_stderr", "fn zorn_process_stderr(" CHILD_HANDLE ", inout Bytes, usize, usize) caps [process] -> i64", "process",
     (zorn_fnptr_t)zorn_process_stderr, "Read bytes from child standard error without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"zorn_process_close_stdin", "fn zorn_process_close_stdin(" CHILD_HANDLE ") caps [process] -> i64", "process",
     (zorn_fnptr_t)zorn_process_close_stdin, "Close child standard input.", PARAMS({"value", CHILD_HANDLE}), "i64", false},
    {"zorn_process_close", "fn zorn_process_close(" CHILD_HANDLE ") caps [process] -> bool", "process",
     (zorn_fnptr_t)zorn_process_close, "Close the child and request its termination.", PARAMS({"value", CHILD_HANDLE}), "bool", false},
    MATH_IMPORT(sqrt, f32, "Return the square root."),
    MATH_IMPORT(floor, f32, "Round down to an integer."),
    MATH_IMPORT(ceil, f32, "Round up to an integer."),
    MATH_IMPORT(sqrt, f64, "Return the square root."),
    MATH_IMPORT(floor, f64, "Round down to an integer."),
    MATH_IMPORT(ceil, f64, "Round up to an integer."),
};

static const char *const caps[] = {"args", "clock", "event", "files", "log", "poll", "process", "sound", "stderr", "stdin", "stdout", "tcp", "window"};

enum { NATIVE_IMPORT_MAX = 4096, NATIVE_PARAM_MAX = 128, NATIVE_TEXT_MAX = 4096 };
enum { NATIVE_ADAPTER_MAX = 256, NATIVE_HANDLE_MAX = 4096 };
#define NATIVE_HANDLE_BASE UINT32_C(0x40000000)

/* A loaded adapter generation. Nothing here is unloaded after validation: an
 * admitted call may finish on it, a foreign library may hold a wrapper address
 * it passed out, and live handles name objects its code created. */
typedef struct {
    void *handle;
    const zorn_platform_import_t *imports;
    size_t count;
    uint64_t generation;
    bool published;
    bool reloadable; /* exports zorn_native_adapter_abi() == ZORN_NATIVE_ADAPTER_ABI */
    bool callbacks;  /* exports zorn_native_callbacks_init */
} native_adapter_t;

static native_adapter_t native_adapters[NATIVE_ADAPTER_MAX];
static size_t native_adapter_count;
static uint64_t native_current; /* published generation, 0: none */
static uint64_t native_staged;  /* staged generation, 0: none */
static uint64_t native_next_generation = 1;
static _Atomic bool native_callbacks_bound;

static native_adapter_t *native_adapter_slot(uint64_t generation)
{
    if (!generation) return NULL;
    for (size_t i = 0; i < native_adapter_count; i++)
        if (native_adapters[i].generation == generation) return &native_adapters[i];
    return NULL;
}

static const native_adapter_t *native_adapter_current(void)
{
    return native_adapter_slot(native_current);
}

/* Passed to every adapter generation: the table itself is process state, so
 * replacing a DSO cannot fork handle identity. */
static const zorn_native_handle_api_t native_handle_api = {
    ZORN_NATIVE_HANDLE_ABI, sizeof native_handle_api,
    zorn_native_handle_put, zorn_native_handle_get, zorn_native_handle_invalidate
};

static bool native_text(const char *s)
{
    return s && strnlen(s, NATIVE_TEXT_MAX) < NATIVE_TEXT_MAX;
}

static bool native_ident(const char *s, size_t n)
{
    if (!n) return false;
    bool start = true;
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c == ':' && !start && i + 1 < n && s[i + 1] == ':') {
            start = true;
            i++;
        } else if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_' ||
                   (!start && c >= '0' && c <= '9')) {
            start = false;
        } else return false;
    }
    return !start;
}

static bool native_type(const char *type)
{
    static const char *const scalar[] = {
        "bool", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "usize", "f32", "f64"
    };
    if (!native_text(type)) return false;
    for (size_t i = 0; i < sizeof scalar / sizeof scalar[0]; i++)
        if (strcmp(type, scalar[i]) == 0) return true;
    size_t n = strlen(type);
    return n > 8 && strncmp(type, "Handle<", 7) == 0 && type[n - 1] == '>' &&
           native_ident(type + 7, n - 8);
}

static bool native_entry_valid(const zorn_platform_import_t *p)
{
    if (!native_text(p->name) || !native_ident(p->name, strlen(p->name)) ||
        !native_text(p->sig) || !native_text(p->doc) || !native_text(p->cap) ||
        strcmp(p->cap, "native") || !p->fn || p->run_once || !native_text(p->ret) ||
        (strcmp(p->ret, "void") && !native_type(p->ret))) return false;
    char sig[NATIVE_TEXT_MAX];
    int written = snprintf(sig, sizeof sig, "fn %s(", p->name);
    if (written < 0 || (size_t)written >= sizeof sig) return false;
    size_t used = (size_t)written;
    if (p->params) {
        size_t i;
        for (i = 0; i < NATIVE_PARAM_MAX && p->params[i].mode; i++) {
            const zorn_platform_param_t *param = &p->params[i];
            if (!native_text(param->mode) || !native_text(param->type)) return false;
            bool in = strcmp(param->mode, "in") == 0, inout = strcmp(param->mode, "inout") == 0;
            if (in) {
                if (strcmp(param->type, "str") && strcmp(param->type, "Bytes")) return false;
            } else {
                if (!inout && strcmp(param->mode, "value")) return false;
                if (!native_type(param->type) && !(inout && strcmp(param->type, "Bytes") == 0)) return false;
            }
            written = snprintf(sig + used, sizeof sig - used, "%s%s%s", i ? ", " : "",
                               in ? "in " : inout ? "inout " : "", param->type);
            if (written < 0 || (size_t)written >= sizeof sig - used) return false;
            used += (size_t)written;
        }
        if (i == NATIVE_PARAM_MAX || p->params[i].type) return false;
    }
    written = snprintf(sig + used, sizeof sig - used, ") caps [native] -> %s", p->ret);
    return written >= 0 && (size_t)written < sizeof sig - used && strcmp(sig, p->sig) == 0;
}

static bool native_table_valid(const zorn_platform_import_t *table, size_t count)
{
    if (count > NATIVE_IMPORT_MAX || (count && !table)) return false;
    for (size_t i = 0; i < count; i++) {
        if (!native_entry_valid(&table[i])) return false;
        for (size_t j = 0; j < sizeof imports / sizeof imports[0]; j++)
            if (strcmp(table[i].name, imports[j].name) == 0) return false;
        for (size_t j = 0; j < i; j++)
            if (strcmp(table[i].name, table[j].name) == 0) return false;
    }
    return true;
}

/* Open and validate one adapter without admitting it to the registry. */
static bool native_adapter_open(const char *path, const char **error, native_adapter_t *out)
{
    *error = "invalid native adapter";
    if (!path || path[0] != '/') return false;
    void *handle = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!handle) { *error = dlerror(); return false; }
    void *symbol = dlsym(handle, ZORN_NATIVE_IMPORTS_SYMBOL);
    const zorn_platform_import_t *(*get_imports)(size_t *) = NULL;
    memcpy(&get_imports, &symbol, sizeof get_imports);
    if (!get_imports) { *error = "missing " ZORN_NATIVE_IMPORTS_SYMBOL; dlclose(handle); return false; }
    size_t count = 0;
    const zorn_platform_import_t *table = get_imports(&count);
    if (!native_table_valid(table, count)) {
        *error = "malformed native adapter import table";
        dlclose(handle);
        return false;
    }
    symbol = dlsym(handle, ZORN_NATIVE_CALLBACKS_SYMBOL);
    bool callbacks = symbol != NULL;
    symbol = dlsym(handle, ZORN_NATIVE_ADAPTER_ABI_SYMBOL);
    uint32_t (*abi)(void) = NULL;
    memcpy(&abi, &symbol, sizeof abi);
    bool reloadable = abi && abi() == ZORN_NATIVE_ADAPTER_ABI;
    symbol = dlsym(handle, ZORN_NATIVE_HANDLES_SYMBOL);
    int (*handle_api)(const zorn_native_handle_api_t *) = NULL;
    memcpy(&handle_api, &symbol, sizeof handle_api);
    if (handle_api && handle_api(&native_handle_api) != 0) {
        *error = "native adapter rejected the handle API";
        dlclose(handle);
        return false;
    }
    *out = (native_adapter_t){.handle = handle, .imports = table, .count = count,
                              .reloadable = reloadable, .callbacks = callbacks};
    return true;
}

/* Admit a validated adapter. Failure closes it before any code of it ran. */
static bool native_adapter_register(native_adapter_t *adapter, const char **error)
{
    if (native_adapter_count == NATIVE_ADAPTER_MAX || !native_next_generation) {
        *error = "too many native adapter generations";
        dlclose(adapter->handle);
        return false;
    }
    adapter->generation = native_next_generation++;
    native_adapters[native_adapter_count++] = *adapter;
    return true;
}

bool zorn_platform_load_native(const char *path, const char **error)
{
    if (native_current) {
        *error = "a native adapter is already loaded";
        return false;
    }
    native_adapter_t adapter;
    if (!native_adapter_open(path, error, &adapter)) return false;
    if (!native_adapter_register(&adapter, error)) return false;
    native_adapters[native_adapter_count - 1].published = true;
    native_current = native_adapters[native_adapter_count - 1].generation;
    return true;
}

bool zorn_platform_has_native(void)
{
    return native_adapter_current() != NULL;
}

uint64_t zorn_platform_native_generation(void)
{
    return native_current;
}

bool zorn_platform_native_patch_supported(void)
{
    const native_adapter_t *current = native_adapter_current();
    return current && current->reloadable && !current->callbacks &&
           !atomic_load_explicit(&native_callbacks_bound, memory_order_acquire);
}

bool zorn_platform_native_stage(const char *path, uint64_t base_generation,
                                uint64_t *generation, const char **error)
{
    if (generation) *generation = 0;
    const native_adapter_t *current = native_adapter_current();
    if (!current) {
        *error = "no native adapter is loaded";
        return false;
    }
    if (!current->reloadable) {
        *error = "the running native adapter is not reload-capable";
        return false;
    }
    if (current->callbacks || atomic_load_explicit(&native_callbacks_bound, memory_order_acquire)) {
        *error = "native callbacks are registered for the process lifetime";
        return false;
    }
    if (!base_generation || base_generation != native_current) {
        *error = "the native adapter generation changed";
        return false;
    }
    if (native_staged) {
        *error = "another native adapter generation is staged";
        return false;
    }
    native_adapter_t adapter;
    if (!native_adapter_open(path, error, &adapter)) return false;
    if (!adapter.reloadable) {
        *error = "the candidate native adapter is not reload-capable";
        dlclose(adapter.handle);
        return false;
    }
    if (adapter.callbacks) {
        *error = "the candidate native adapter exports process-lifetime callbacks";
        dlclose(adapter.handle);
        return false;
    }
    if (!native_adapter_register(&adapter, error)) return false;
    uint64_t staged = native_adapters[native_adapter_count - 1].generation;
    native_staged = staged;
    if (generation) *generation = staged;
    return true;
}

bool zorn_platform_native_publish(uint64_t generation)
{
    native_adapter_t *adapter = native_adapter_slot(generation);
    if (!adapter || generation != native_staged) return false;
    adapter->published = true;
    native_current = generation;
    native_staged = 0;
    return true;
}

bool zorn_platform_native_select(uint64_t generation)
{
    const native_adapter_t *adapter = native_adapter_slot(generation);
    if (!adapter || !adapter->published) return false;
    native_current = generation;
    return true;
}

void zorn_platform_native_discard(uint64_t generation)
{
    if (generation && generation == native_staged) native_staged = 0;
    /* The DSO stays loaded: a discarded candidate may have run during
     * probation or handed a wrapper address to foreign code. */
}

int zorn_platform_init_callbacks(const zorn_callback_host_t *host, bool *present)
{
    const native_adapter_t *current = native_adapter_current();
    void *symbol = current ? dlsym(current->handle, ZORN_NATIVE_CALLBACKS_SYMBOL) : NULL;
    int (*init)(const zorn_callback_host_t *) = NULL;
    memcpy(&init, &symbol, sizeof init);
    *present = init != NULL;
    if (!init || !host) return 0;
    /* Registration and its tokens live for the process lifetime, even when a
     * later bind fails, so replacement is refused from here on. */
    atomic_store_explicit(&native_callbacks_bound, true, memory_order_release);
    return init(host);
}

const zorn_platform_import_t *zorn_platform_imports(size_t *count)
{
    *count = sizeof imports / sizeof imports[0];
    return imports;
}

const char *const *zorn_platform_caps(size_t *count)
{
    *count = sizeof caps / sizeof caps[0];
    return caps;
}

const char *zorn_platform_cap_doc(const char *name)
{
    if (strcmp(name, "args") == 0) return "Read the program's command-line arguments.";
    if (strcmp(name, "clock") == 0) return "Read the monotonic clock.";
    if (strcmp(name, "event") == 0) return "Use nonblocking Linux event counters.";
    if (strcmp(name, "files") == 0) return "Access files beneath the configured directory.";
    if (strcmp(name, "log") == 0) return "Write to the host log sink.";
    if (strcmp(name, "poll") == 0) return "Wait for bounded readiness and timer notifications.";
    if (strcmp(name, "process") == 0) return "Execute native child processes with explicitly granted authority.";
    if (strcmp(name, "sound") == 0) return "Play bounded PCM audio through the Linux sound provider.";
    if (strcmp(name, "stderr") == 0) return "Write to the program's standard error.";
    if (strcmp(name, "stdin") == 0) return "Read from the program's standard input.";
    if (strcmp(name, "stdout") == 0) return "Write to the program's standard output.";
    if (strcmp(name, "tcp") == 0) return "Serve nonblocking TCP connections on IPv4 loopback.";
    if (strcmp(name, "window") == 0) return "Open Linux windows and receive input events.";
    return NULL;
}

static bool string_field(zorn_json_t *json, const char *key, const char *value)
{
    return zorn_json_key(json, key) && zorn_json_string(json, value);
}

static bool write_import(zorn_json_t *json, const zorn_platform_import_t *import)
{
    if (!(zorn_json_object_begin(json) && string_field(json, "name", import->name) &&
          string_field(json, "sig", import->sig) && zorn_json_key(json, "cap") &&
          (import->cap ? zorn_json_string(json, import->cap) : zorn_json_null(json)) &&
          zorn_json_key(json, "params") && zorn_json_array_begin(json))) return false;
    for (const zorn_platform_param_t *p = import->params; p && p->mode; ++p)
        if (!(zorn_json_object_begin(json) && string_field(json, "mode", p->mode) &&
              string_field(json, "type", p->type) && zorn_json_object_end(json))) return false;
    return zorn_json_array_end(json) && string_field(json, "ret", import->ret) &&
           string_field(json, "doc", import->doc) &&
           (!import->run_once || (zorn_json_key(json, "run_once") && zorn_json_bool(json, true))) &&
           zorn_json_object_end(json);
}

bool zorn_platform_write_manifest(zorn_json_t *json)
{
    if (!(zorn_json_object_begin(json) && string_field(json, "platform", "zorn-host") &&
          zorn_json_key(json, "abi_version") && zorn_json_u64(json, ZORN_RT_ABI_VERSION) &&
          zorn_json_key(json, "caps") && zorn_json_array_begin(json))) return false;
    for (size_t i = 0; i < sizeof caps / sizeof caps[0]; ++i)
        if (!(zorn_json_object_begin(json) && string_field(json, "name", caps[i]) &&
              string_field(json, "doc", zorn_platform_cap_doc(caps[i])) && zorn_json_object_end(json)))
            return false;
    if (!(zorn_json_array_end(json) && zorn_json_key(json, "imports") && zorn_json_array_begin(json))) return false;
    for (size_t i = 0; i < sizeof imports / sizeof imports[0]; ++i)
        if (!write_import(json, &imports[i])) return false;
    return zorn_json_array_end(json) && zorn_json_object_end(json);
}

static bool same(const char *a, const char *b)
{
    return a == b || (a && b && strcmp(a, b) == 0);
}

/* ==== Stable native handles ================================================= */

/* Identity outlives any single adapter generation: the slot keeps its own copy
 * of the nominal name and the pointer stays owned by the provider. */
typedef struct {
    void *ptr;
    uint32_t gen;
    bool live;
    char *type;
} native_handle_slot_t;

static native_handle_slot_t native_handles[NATIVE_HANDLE_MAX];
static atomic_flag native_handle_lock = ATOMIC_FLAG_INIT;

static void native_handle_enter(zorn_ctx_t *ctx)
{
    for (unsigned i = 0; i < 10000; ++i)
        if (!atomic_flag_test_and_set_explicit(&native_handle_lock, memory_order_acquire)) return;
    zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
}

static void native_handle_leave(void)
{
    atomic_flag_clear_explicit(&native_handle_lock, memory_order_release);
}

zorn_handle_t zorn_native_handle_put(zorn_ctx_t *ctx, void *ptr, const char *type)
{
    if (!ptr) return (zorn_handle_t){0};
    if (!native_text(type)) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    zorn_handle_t h = {0};
    bool wrong_type = false;
    native_handle_enter(ctx);
    for (uint32_t i = 0; i < NATIVE_HANDLE_MAX; ++i)
        if (native_handles[i].live && native_handles[i].ptr == ptr) {
            if (strcmp(native_handles[i].type, type)) wrong_type = true;
            else h = (zorn_handle_t){NATIVE_HANDLE_BASE + i, native_handles[i].gen};
            break;
        }
    if (!wrong_type && !h.gen) for (uint32_t i = 0; i < NATIVE_HANDLE_MAX; ++i)
        if (!native_handles[i].live && native_handles[i].gen != UINT32_MAX) {
            native_handles[i].type = strdup(type);
            if (!native_handles[i].type) break;
            native_handles[i].ptr = ptr;
            native_handles[i].live = true;
            ++native_handles[i].gen;
            h = (zorn_handle_t){NATIVE_HANDLE_BASE + i, native_handles[i].gen};
            break;
        }
    native_handle_leave();
    if (wrong_type) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    if (!h.gen) zorn_trap(ctx, ZORN_TRAP_OOM, 0);
    return h;
}

void *zorn_native_handle_get(zorn_ctx_t *ctx, zorn_handle_t handle, const char *type)
{
    if (!handle.index && !handle.gen) return NULL;
    if (!native_text(type)) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    void *ptr = NULL;
    native_handle_enter(ctx);
    uint32_t i = handle.index - NATIVE_HANDLE_BASE;
    if (i < NATIVE_HANDLE_MAX && native_handles[i].live && native_handles[i].gen == handle.gen &&
        !strcmp(native_handles[i].type, type)) ptr = native_handles[i].ptr;
    native_handle_leave();
    if (!ptr) zorn_trap(ctx, ZORN_TRAP_STALE_HANDLE, 0);
    return ptr;
}

void zorn_native_handle_invalidate(zorn_ctx_t *ctx, zorn_handle_t handle, const char *type)
{
    if (!native_text(type)) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    native_handle_enter(ctx);
    uint32_t i = handle.index - NATIVE_HANDLE_BASE;
    if (i < NATIVE_HANDLE_MAX && native_handles[i].live && native_handles[i].gen == handle.gen &&
        !strcmp(native_handles[i].type, type)) {
        native_handles[i].live = false;
        native_handles[i].ptr = NULL;
        free(native_handles[i].type);
        native_handles[i].type = NULL;
    }
    native_handle_leave();
}

/* ==== Import resolution ===================================================== */

bool zorn_platform_resolve_at(uint64_t generation, const zorn_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, zorn_fnptr_t *slots_out, zorn_platform_error_t *err)
{
    const native_adapter_t *adapter = generation ? native_adapter_slot(generation) : native_adapter_current();
    /* A generation is resolvable only while published or staged. A discarded
     * candidate keeps its DSO loaded but provides no imports. */
    if (adapter && !adapter->published && adapter != native_adapter_slot(native_staged)) adapter = NULL;
    for (uint32_t i = 0; i < wanted_count; ++i) {
        const zorn_import_t *w = &wanted[i];
        const zorn_platform_import_t *p = NULL;
        for (size_t j = 0; j < sizeof imports / sizeof imports[0]; ++j) {
            if (same(imports[j].name, w->name)) { p = &imports[j]; break; }
        }
        if (!p && adapter) {
            for (size_t j = 0; j < adapter->count; ++j) {
                if (same(adapter->imports[j].name, w->name)) { p = &adapter->imports[j]; break; }
            }
        }
        const char *code = NULL;
        if (!p || !same(p->sig, w->sig) || !same(p->cap, w->cap) ||
            (p->run_once && !allow_run_once)) {
            code = "E_IMPORT_UNAVAILABLE";
        } else if (p->cap) {
            uint32_t j = 0;
            while (j < granted_count && !same(p->cap, granted[j])) ++j;
            if (j == granted_count) code = "E_CAP_NOT_GRANTED";
        }
        if (code) {
            if (err) *err = (zorn_platform_error_t){code, w->name, p ? p->sig : NULL, w->sig};
            return false;
        }
        slots_out[i] = p->fn;
    }
    return true;
}

bool zorn_platform_resolve(const zorn_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, zorn_fnptr_t *slots_out, zorn_platform_error_t *err)
{
    return zorn_platform_resolve_at(0, wanted, wanted_count, granted, granted_count,
                                    allow_run_once, slots_out, err);
}
