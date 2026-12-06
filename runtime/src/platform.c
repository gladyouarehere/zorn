#define _XOPEN_SOURCE 700
#include "agentlang_platform.h"
#include "agentlang_native.h"
#include "agentlang_resource.h"
#include "../../providers/event/event.h"

#include <errno.h>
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

AL_SERVICE static uint64_t al_clock_now_ns(al_ctx_t *ctx)
{
    (void)ctx;
    return atomic_load_explicit(&clock_published, memory_order_acquire);
}

uint64_t al_platform_clock_refresh(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
        return atomic_load_explicit(&clock_published, memory_order_relaxed);
    uint64_t now = (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
    uint64_t old = atomic_load_explicit(&clock_published, memory_order_relaxed);
    while (old < now &&
           !atomic_compare_exchange_weak_explicit(&clock_published, &old, now,
                                                  memory_order_release, memory_order_relaxed)) {
    }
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

static al_platform_log_sink_t log_sink = stderr_sink;
static void *sink_user;

void al_platform_set_log_sink(al_platform_log_sink_t fn, void *user)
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

AL_SERVICE static unsigned char *log_begin(unsigned char kind, size_t len)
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

AL_SERVICE static void log_commit(size_t len)
{
    /* A nonlocal exit before this store leaves only uncommitted bytes. */
    atomic_signal_fence(memory_order_release);
    log_buf.used += LOG_HEADER + len;
}

AL_SERVICE static void al_log_str(al_ctx_t *ctx, al_str_t str)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_STR, str.len);
    if (p) {
        if (str.len != 0) memcpy(p, str.ptr, str.len);
        log_commit(str.len);
    }
}

/* println (DESIGN.md §10.6.1): one output record, staged like a log record. */
AL_SERVICE static void al_stdout_line(al_ctx_t *ctx, al_str_t str)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_OUT, str.len);
    if (p) {
        if (str.len != 0) memcpy(p, str.ptr, str.len);
        log_commit(str.len);
    }
}

AL_SERVICE static void al_log_i64(al_ctx_t *ctx, int64_t n)
{
    (void)ctx;
    unsigned char *p = log_begin(LOG_REC_I64, sizeof n);
    if (p) {
        /* Keep scalar copies constant-width; no indexed copy from the cell stack. */
        memcpy(p, &n, sizeof n);
        log_commit(sizeof n);
    }
}

AL_SERVICE static void al_log_f64(al_ctx_t *ctx, double x)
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

void al_platform_set_stderr_fd(int fd)
{
    error_fd = fd;
}

/* Bounds checks precede pointer arithmetic, including on an empty Bytes. */
AL_SERVICE static bool stream_range(const al_bytes_t *buf, uint64_t start, uint64_t count)
{
    return start <= buf->len && count <= buf->len - start;
}
#include "tcp.inc"
#include "files.inc"
#include "process.inc"


AL_SERVICE static int64_t al_stdin_read(al_ctx_t *ctx, al_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (count == 0) return 0;
    ssize_t n = AL_SYS_READ(STDIN_FILENO, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : n;
}

AL_SERVICE static int64_t stream_write(int fd, const al_bytes_t *buf, uint64_t start, uint64_t count)
{
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (count == 0) return 0;
    ssize_t n = AL_SYS_WRITE(fd, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : n;
}

AL_SERVICE static int64_t al_stdout_write(al_ctx_t *ctx, const al_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    return stream_write(output_fd, buf, start, count);
}

AL_SERVICE static int64_t al_stderr_write(al_ctx_t *ctx, const al_bytes_t *buf, uint64_t start, uint64_t count)
{
    (void)ctx;
    return stream_write(error_fd, buf, start, count);
}

AL_SERVICE static int64_t stream_wait_writable(int fd, uint32_t timeout_ms)
{
    if (fd < 0) return -EBADF;
    if (timeout_ms > INT_MAX) return -EINVAL;
    struct pollfd stream = {.fd = fd, .events = POLLOUT};
#ifdef __linux__
    long ready = syscall(SYS_poll, &stream, 1, (int)timeout_ms);
#else
    int ready = poll(&stream, 1, (int)timeout_ms);
#endif
    if (ready < 0) return -(int64_t)errno;
    if (stream.revents & POLLNVAL) return -EBADF;
    return ready;
}

AL_SERVICE static int64_t al_stdout_wait_writable(al_ctx_t *ctx, uint32_t timeout_ms)
{
    (void)ctx;
    return stream_wait_writable(output_fd, timeout_ms);
}

AL_SERVICE static int64_t al_stderr_wait_writable(al_ctx_t *ctx, uint32_t timeout_ms)
{
    (void)ctx;
    return stream_wait_writable(error_fd, timeout_ms);
}

void al_platform_set_output_fd(int fd)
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

void al_platform_log_flush(void)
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
        deliver_formatted(buf, snprintf(buf, sizeof buf, "agentlang: %" PRIu64 " log records dropped",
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

bool al_platform_set_args(size_t count, const char *const *values)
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

AL_SERVICE static size_t al_arg_count(al_ctx_t *ctx)
{
    (void)ctx;
    return arg_total;
}

AL_SERVICE static size_t al_arg_len(al_ctx_t *ctx, size_t i)
{
    (void)ctx;
    return i < arg_total ? arg_lens[i] : 0;
}

AL_SERVICE static uint8_t al_arg_byte(al_ctx_t *ctx, size_t i, size_t j)
{
    (void)ctx;
    return i < arg_total && j < arg_lens[i] ? (uint8_t)arg_values[i][j] : 0;
}


/* ==== Readiness and timers =================================================== */

AL_SERVICE static int64_t al_poll_watch_event(al_ctx_t *ctx, al_handle_t h, uint64_t id)
{
    return al_resources_poll_watch(ctx, AL_RESOURCE_EVENT, h, id, POLLIN);
}

AL_SERVICE static int64_t al_poll_timer(al_ctx_t *ctx, uint64_t id, uint32_t ms)
{
    return al_resources_poll_timer(ctx, id, ms, al_clock_now_ns(ctx));
}

AL_SERVICE static bool al_poll_cancel(al_ctx_t *ctx, uint64_t id)
{
    return al_resources_poll_cancel(ctx, id);
}

AL_SERVICE static int64_t al_poll_next(al_ctx_t *ctx)
{
    return al_resources_poll_next(ctx, al_clock_now_ns(ctx));
}

AL_SERVICE static void al_poll_wait(al_ctx_t *ctx, uint32_t ms)
{
    al_resources_poll_wait(ctx, ms, al_clock_now_ns(ctx));
}

/* ==== Math =================================================================== */

/* floor/ceil on the IEEE representation: bit-exact with C floor/ceil for every
 * non-NaN input (signed zeros preserved), and a NaN for a NaN. */
AL_SERVICE static float bits_to_f32(uint32_t u)
{
    float x;
    memcpy(&x, &u, sizeof x);
    return x;
}

AL_SERVICE static double bits_to_f64(uint64_t u)
{
    double x;
    memcpy(&x, &u, sizeof x);
    return x;
}

/* up selects ceil; otherwise floor. */
AL_SERVICE static float round_f32(float x, bool up)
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

AL_SERVICE static double round_f64(double x, bool up)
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

AL_SERVICE static float al_floor_f32(al_ctx_t *ctx, float x) { (void)ctx; return round_f32(x, false); }
AL_SERVICE static float al_ceil_f32(al_ctx_t *ctx, float x) { (void)ctx; return round_f32(x, true); }
AL_SERVICE static double al_floor_f64(al_ctx_t *ctx, double x) { (void)ctx; return round_f64(x, false); }
AL_SERVICE static double al_ceil_f64(al_ctx_t *ctx, double x) { (void)ctx; return round_f64(x, true); }

/* platform.o is compiled with -fno-math-errno, so these are single instructions. */
AL_SERVICE static float al_sqrt_f32(al_ctx_t *ctx, float x) { (void)ctx; return sqrtf(x); }
AL_SERVICE static double al_sqrt_f64(al_ctx_t *ctx, double x) { (void)ctx; return sqrt(x); }

#define PARAMS(...) ((const al_platform_param_t[]){__VA_ARGS__, {NULL, NULL}})
#define LOG_IMPORT(type, param, mode, doc) \
    {"al_log_" #type, "fn al_log_" #type "(" param ") caps [log] -> void", "log", \
     (al_fnptr_t)al_log_##type, doc, PARAMS({mode, #type}), "void", false}
#define MATH_IMPORT(op, type, doc) \
    {"al_" #op "_" #type, "fn al_" #op "_" #type "(" #type ") -> " #type, NULL, \
     (al_fnptr_t)al_##op##_##type, doc, PARAMS({"value", #type}), #type, false}
#define STREAM_IMPORT(stream, op, mode, doc) \
    {"al_" #stream "_" #op, "fn al_" #stream "_" #op "(" mode " Bytes, usize, usize) caps [" #stream "] -> i64", \
     #stream, (al_fnptr_t)al_##stream##_##op, doc, PARAMS({mode, "Bytes"}, {"value", "usize"}, {"value", "usize"}), \
     "i64", true}
#define EVENT_HANDLE "Handle<EventCounter>"
#define TCP_LISTENER "Handle<TcpListener>"
#define TCP_STREAM "Handle<TcpStream>"
#define CHILD_HANDLE "Handle<Child>"

static const al_platform_import_t imports[] = {
    {"al_clock_now_ns", "fn al_clock_now_ns() caps [clock] -> u64", "clock",
     (al_fnptr_t)al_clock_now_ns, "Read monotonic time in nanoseconds.", NULL, "u64", false},
    LOG_IMPORT(str, "in str", "in", "Write a UTF-8 log record."),
    LOG_IMPORT(i64, "i64", "value", "Write a signed integer log record."),
    LOG_IMPORT(f64, "f64", "value", "Write a floating-point log record."),
    {"al_stdout_line", "fn al_stdout_line(in str) caps [stdout] -> void", "stdout",
     (al_fnptr_t)al_stdout_line, "Write a UTF-8 line to standard output.", PARAMS({"in", "str"}), "void", false},
    STREAM_IMPORT(stdin, read, "inout", "Read bytes from standard input."),
    STREAM_IMPORT(stdout, write, "in", "Write bytes to standard output."),
    STREAM_IMPORT(stderr, write, "in", "Write bytes to standard error."),
    {"al_stdout_wait_writable", "fn al_stdout_wait_writable(u32) caps [stdout] -> i64", "stdout",
     (al_fnptr_t)al_stdout_wait_writable, "Wait up to a timeout in milliseconds for standard output to become writable.",
     PARAMS({"value", "u32"}), "i64", true},
    {"al_stderr_wait_writable", "fn al_stderr_wait_writable(u32) caps [stderr] -> i64", "stderr",
     (al_fnptr_t)al_stderr_wait_writable, "Wait up to a timeout in milliseconds for standard error to become writable.",
     PARAMS({"value", "u32"}), "i64", true},
    {"al_arg_count", "fn al_arg_count() caps [args] -> usize", "args",
     (al_fnptr_t)al_arg_count, "Count the program arguments.", NULL, "usize", false},
    {"al_arg_len", "fn al_arg_len(usize) caps [args] -> usize", "args",
     (al_fnptr_t)al_arg_len, "Return the byte length of a program argument, or 0 past the last.",
     PARAMS({"value", "usize"}), "usize", false},
    {"al_arg_byte", "fn al_arg_byte(usize, usize) caps [args] -> u8", "args",
     (al_fnptr_t)al_arg_byte, "Return one byte of a program argument, or 0 out of range.",
     PARAMS({"value", "usize"}, {"value", "usize"}), "u8", false},
    {"al_event_open", "fn al_event_open() caps [event] -> " EVENT_HANDLE, "event",
     (al_fnptr_t)al_event_open, "Open a nonblocking event counter, or return an invalid handle.",
     NULL, EVENT_HANDLE, false},
    {"al_event_add", "fn al_event_add(" EVENT_HANDLE ", u64) caps [event] -> i64", "event",
     (al_fnptr_t)al_event_add, "Add to an event counter; return 0 or a negative errno.",
     PARAMS({"value", EVENT_HANDLE}, {"value", "u64"}), "i64", false},
    {"al_event_take", "fn al_event_take(" EVENT_HANDLE ") caps [event] -> i64", "event",
     (al_fnptr_t)al_event_take, "Take and reset an event counter; return the count (at most INT64_MAX) or a negative errno.",
     PARAMS({"value", EVENT_HANDLE}), "i64", false},
    {"al_event_close", "fn al_event_close(" EVENT_HANDLE ") caps [event] -> bool", "event",
     (al_fnptr_t)al_event_close, "Close an event counter; return false if the handle is stale.",
     PARAMS({"value", EVENT_HANDLE}), "bool", false},
    {"al_poll_watch_event", "fn al_poll_watch_event(" EVENT_HANDLE ", u64) caps [event] -> i64", "event",
     (al_fnptr_t)al_poll_watch_event, "Watch an event counter for one readable notification.",
     PARAMS({"value", EVENT_HANDLE}, {"value", "u64"}), "i64", false},
    {"al_poll_timer", "fn al_poll_timer(u64, u32) caps [poll] -> i64", "poll",
     (al_fnptr_t)al_poll_timer, "Register a one-shot monotonic timer.",
     PARAMS({"value", "u64"}, {"value", "u32"}), "i64", false},
    {"al_poll_cancel", "fn al_poll_cancel(u64) caps [poll] -> bool", "poll",
     (al_fnptr_t)al_poll_cancel, "Cancel a pending readiness or timer notification.",
     PARAMS({"value", "u64"}), "bool", false},
    {"al_poll_next", "fn al_poll_next() caps [poll] -> i64", "poll",
     (al_fnptr_t)al_poll_next, "Take the lowest ready identifier without blocking.", NULL, "i64", false},
    {"al_poll_wait", "fn al_poll_wait(u32) caps [poll] -> void", "poll",
     (al_fnptr_t)al_poll_wait, "Wait between activations for readiness or a timeout.",
     PARAMS({"value", "u32"}), "void", false},
#include "../../providers/sound/imports.inc"
#include "../../providers/window/imports.inc"
    {"al_tcp_listen", "fn al_tcp_listen(u16) caps [tcp] -> " TCP_LISTENER, "tcp",
     (al_fnptr_t)al_tcp_listen, "Listen on loopback, or return an invalid handle.",
     PARAMS({"value", "u16"}), TCP_LISTENER, false},
    {"al_tcp_port", "fn al_tcp_port(" TCP_LISTENER ") caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_tcp_port, "Return the listener's port, or a negative errno.",
     PARAMS({"value", TCP_LISTENER}), "i64", false},
    {"al_tcp_accept", "fn al_tcp_accept(" TCP_LISTENER ") caps [tcp] -> " TCP_STREAM, "tcp",
     (al_fnptr_t)al_tcp_accept, "Accept one connection, or return an invalid handle.",
     PARAMS({"value", TCP_LISTENER}), TCP_STREAM, false},
    {"al_tcp_accept_error", "fn al_tcp_accept_error(" TCP_LISTENER ") caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_tcp_accept_error, "Return the last accept result, or a negative errno.",
     PARAMS({"value", TCP_LISTENER}), "i64", false},
    {"al_tcp_read", "fn al_tcp_read(" TCP_STREAM ", inout Bytes, usize, usize) caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_tcp_read, "Read bytes from a TCP stream without blocking.",
     PARAMS({"value", TCP_STREAM}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"al_tcp_write", "fn al_tcp_write(" TCP_STREAM ", in Bytes, usize, usize) caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_tcp_write, "Write bytes to a TCP stream without blocking.",
     PARAMS({"value", TCP_STREAM}, {"in", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"al_tcp_close_listener", "fn al_tcp_close_listener(" TCP_LISTENER ") caps [tcp] -> bool", "tcp",
     (al_fnptr_t)al_tcp_close_listener, "Close a TCP listener; return false if the handle is stale.",
     PARAMS({"value", TCP_LISTENER}), "bool", false},
    {"al_tcp_close", "fn al_tcp_close(" TCP_STREAM ") caps [tcp] -> bool", "tcp",
     (al_fnptr_t)al_tcp_close, "Close a TCP stream; return false if the handle is stale.",
     PARAMS({"value", TCP_STREAM}), "bool", false},
    {"al_poll_watch_tcp_listener", "fn al_poll_watch_tcp_listener(" TCP_LISTENER ", u64) caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_poll_watch_tcp_listener, "Watch a TCP listener for one readable notification.",
     PARAMS({"value", TCP_LISTENER}, {"value", "u64"}), "i64", false},
    {"al_poll_watch_tcp_read", "fn al_poll_watch_tcp_read(" TCP_STREAM ", u64) caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_poll_watch_tcp_read, "Watch a TCP stream for one readable notification.",
     PARAMS({"value", TCP_STREAM}, {"value", "u64"}), "i64", false},
    {"al_poll_watch_tcp_write", "fn al_poll_watch_tcp_write(" TCP_STREAM ", u64) caps [tcp] -> i64", "tcp",
     (al_fnptr_t)al_poll_watch_tcp_write, "Watch a TCP stream for one writable notification.",
     PARAMS({"value", TCP_STREAM}, {"value", "u64"}), "i64", false},
#include "files_imports.inc"
    {"al_process_start", "fn al_process_start(in Bytes, in Bytes) caps [process] -> " CHILD_HANDLE, "process",
     (al_fnptr_t)al_process_start, "Start a child asynchronously using an absolute path and NUL-separated arguments.",
     PARAMS({"in", "Bytes"}, {"in", "Bytes"}), CHILD_HANDLE, false},
    {"al_process_status", "fn al_process_status(" CHILD_HANDLE ") caps [process] -> i64", "process",
     (al_fnptr_t)al_process_status, "Return the child status without blocking.", PARAMS({"value", CHILD_HANDLE}), "i64", false},
    {"al_process_write", "fn al_process_write(" CHILD_HANDLE ", in Bytes, usize, usize) caps [process] -> i64", "process",
     (al_fnptr_t)al_process_write, "Write bytes to child standard input without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"in", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"al_process_stdout", "fn al_process_stdout(" CHILD_HANDLE ", inout Bytes, usize, usize) caps [process] -> i64", "process",
     (al_fnptr_t)al_process_stdout, "Read bytes from child standard output without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"al_process_stderr", "fn al_process_stderr(" CHILD_HANDLE ", inout Bytes, usize, usize) caps [process] -> i64", "process",
     (al_fnptr_t)al_process_stderr, "Read bytes from child standard error without blocking.",
     PARAMS({"value", CHILD_HANDLE}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}), "i64", false},
    {"al_process_close_stdin", "fn al_process_close_stdin(" CHILD_HANDLE ") caps [process] -> i64", "process",
     (al_fnptr_t)al_process_close_stdin, "Close child standard input.", PARAMS({"value", CHILD_HANDLE}), "i64", false},
    {"al_process_close", "fn al_process_close(" CHILD_HANDLE ") caps [process] -> bool", "process",
     (al_fnptr_t)al_process_close, "Close the child and request its termination.", PARAMS({"value", CHILD_HANDLE}), "bool", false},
    MATH_IMPORT(sqrt, f32, "Return the square root."),
    MATH_IMPORT(floor, f32, "Round down to an integer."),
    MATH_IMPORT(ceil, f32, "Round up to an integer."),
    MATH_IMPORT(sqrt, f64, "Return the square root."),
    MATH_IMPORT(floor, f64, "Round down to an integer."),
    MATH_IMPORT(ceil, f64, "Round up to an integer."),
};

static const char *const caps[] = {"args", "clock", "event", "files", "log", "poll", "process", "sound", "stderr", "stdin", "stdout", "tcp", "window"};

const al_platform_import_t *al_platform_imports(size_t *count)
{
    *count = sizeof imports / sizeof imports[0];
    return imports;
}

const char *const *al_platform_caps(size_t *count)
{
    *count = sizeof caps / sizeof caps[0];
    return caps;
}

const char *al_platform_cap_doc(const char *name)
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

static bool string_field(al_json_t *json, const char *key, const char *value)
{
    return al_json_key(json, key) && al_json_string(json, value);
}

static bool write_import(al_json_t *json, const al_platform_import_t *import)
{
    if (!(al_json_object_begin(json) && string_field(json, "name", import->name) &&
          string_field(json, "sig", import->sig) && al_json_key(json, "cap") &&
          (import->cap ? al_json_string(json, import->cap) : al_json_null(json)) &&
          al_json_key(json, "params") && al_json_array_begin(json))) return false;
    for (const al_platform_param_t *p = import->params; p && p->mode; ++p)
        if (!(al_json_object_begin(json) && string_field(json, "mode", p->mode) &&
              string_field(json, "type", p->type) && al_json_object_end(json))) return false;
    return al_json_array_end(json) && string_field(json, "ret", import->ret) &&
           string_field(json, "doc", import->doc) &&
           (!import->run_once || (al_json_key(json, "run_once") && al_json_bool(json, true))) &&
           al_json_object_end(json);
}

bool al_platform_write_manifest(al_json_t *json)
{
    if (!(al_json_object_begin(json) && string_field(json, "platform", "agentlang-host") &&
          al_json_key(json, "abi_version") && al_json_u64(json, AL_RT_ABI_VERSION) &&
          al_json_key(json, "caps") && al_json_array_begin(json))) return false;
    for (size_t i = 0; i < sizeof caps / sizeof caps[0]; ++i)
        if (!(al_json_object_begin(json) && string_field(json, "name", caps[i]) &&
              string_field(json, "doc", al_platform_cap_doc(caps[i])) && al_json_object_end(json)))
            return false;
    if (!(al_json_array_end(json) && al_json_key(json, "imports") && al_json_array_begin(json))) return false;
    for (size_t i = 0; i < sizeof imports / sizeof imports[0]; ++i)
        if (!write_import(json, &imports[i])) return false;
    return al_json_array_end(json) && al_json_object_end(json);
}

static bool same(const char *a, const char *b)
{
    return a == b || (a && b && strcmp(a, b) == 0);
}

bool al_platform_resolve(const al_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, al_fnptr_t *slots_out, al_platform_error_t *err)
{
    for (uint32_t i = 0; i < wanted_count; ++i) {
        const al_import_t *w = &wanted[i];
        const al_platform_import_t *p = NULL;
        for (size_t j = 0; j < sizeof imports / sizeof imports[0]; ++j) {
            if (same(imports[j].name, w->name)) { p = &imports[j]; break; }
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
            if (err) *err = (al_platform_error_t){code, w->name, p ? p->sig : NULL, w->sig};
            return false;
        }
        slots_out[i] = p->fn;
    }
    return true;
}
