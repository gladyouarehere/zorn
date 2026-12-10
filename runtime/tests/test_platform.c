#define _XOPEN_SOURCE 700
#include "zorn_platform.h"
#include "zorn_host_base.h"
#include "zorn_resource.h"
#include <assert.h>
#include <errno.h>
#include <signal.h>
#include <float.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <fcntl.h>
#include <unistd.h>

enum { CEIL_F64, SQRT_F32, FLOOR_F64, CEIL_F32, SQRT_F64, FLOOR_F32 };
static const zorn_import_t math_imports[] = {
    [SQRT_F32] = {"zorn_sqrt_f32", "fn zorn_sqrt_f32(f32) -> f32", NULL},
    [FLOOR_F32] = {"zorn_floor_f32", "fn zorn_floor_f32(f32) -> f32", NULL},
    [CEIL_F32] = {"zorn_ceil_f32", "fn zorn_ceil_f32(f32) -> f32", NULL},
    [SQRT_F64] = {"zorn_sqrt_f64", "fn zorn_sqrt_f64(f64) -> f64", NULL},
    [FLOOR_F64] = {"zorn_floor_f64", "fn zorn_floor_f64(f64) -> f64", NULL},
    [CEIL_F64] = {"zorn_ceil_f64", "fn zorn_ceil_f64(f64) -> f64", NULL},
};

enum { LOG_STR, LOG_I64, LOG_F64 };
static const zorn_import_t log_imports[] = {
    [LOG_STR] = {"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> void", "log"},
    [LOG_I64] = {"zorn_log_i64", "fn zorn_log_i64(i64) caps [log] -> void", "log"},
    [LOG_F64] = {"zorn_log_f64", "fn zorn_log_f64(f64) caps [log] -> void", "log"},
};

static zorn_platform_error_t reject(const zorn_import_t *wanted, const char *const *grants,
                                  uint32_t count, const char *code) {
    zorn_fnptr_t slot = NULL;
    zorn_platform_error_t err = {0};
    assert(!zorn_platform_resolve(wanted, 1, grants, count, false, &slot, &err));
    assert(err.code && strcmp(err.code, code) == 0);
    assert(err.name && strcmp(err.name, wanted->name) == 0);
    return err;
}

static void diagnostics(void) {
    const char *const grants[] = {"log", "clock"};
    const zorn_import_t *log = &log_imports[LOG_STR], *pure = &math_imports[SQRT_F32];
    const struct { zorn_import_t wanted; const char *expected; } cases[] = {
        {{"zorn_sin_f64", "fn zorn_sin_f64(f64) -> f64", NULL}, NULL},
        {{log->name, "fn zorn_log_str(in str) caps [log] ->\tvoid", log->cap}, log->sig},
        {{log->name, log->sig, "clock"}, log->sig},
        {{log->name, log->sig, NULL}, log->sig},
        {{pure->name, pure->sig, "log"}, pure->sig},
    };
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; ++i) {
        const zorn_platform_error_t err = reject(&cases[i].wanted, grants, 2, "E_IMPORT_UNAVAILABLE");
        const char *expected = cases[i].expected;
        assert(expected ? err.expected_sig && strcmp(err.expected_sig, expected) == 0
                        : !err.expected_sig);
        assert(err.actual_sig && strcmp(err.actual_sig, cases[i].wanted.sig) == 0);
    }
}

#define CHECK_MATH(T, W, MIN, MAX, EDGE, ROOT_TWO, ROOT_MIN, ROOT_MAX) do { \
    T (*sqrt_slot)(zorn_ctx_t *, T) = (T (*)(zorn_ctx_t *, T))ctx.imports[SQRT_##W]; \
    T (*floor_slot)(zorn_ctx_t *, T) = (T (*)(zorn_ctx_t *, T))ctx.imports[FLOOR_##W]; \
    T (*ceil_slot)(zorn_ctx_t *, T) = (T (*)(zorn_ctx_t *, T))ctx.imports[CEIL_##W]; \
    T (*const unary[])(zorn_ctx_t *, T) = {sqrt_slot, floor_slot, ceil_slot}; \
    for (size_t i = 0; i < sizeof unary / sizeof unary[0]; ++i) { \
        T pos_zero = unary[i](&ctx, (T)0.0), neg_zero = unary[i](&ctx, (T)-0.0); \
        assert(pos_zero == 0 && !signbit(pos_zero)); \
        assert(neg_zero == 0 && signbit(neg_zero)); \
        assert(unary[i](&ctx, INFINITY) == INFINITY); \
        assert(isnan(unary[i](&ctx, NAN))); \
    } \
    assert(sqrt_slot(&ctx, (T)2.0) == (ROOT_TWO)); \
    assert(sqrt_slot(&ctx, MIN) == (ROOT_MIN)); \
    assert(sqrt_slot(&ctx, MAX) == (ROOT_MAX)); \
    assert(isnan(sqrt_slot(&ctx, -MIN))); \
    assert(isnan(sqrt_slot(&ctx, -INFINITY))); \
    assert(floor_slot(&ctx, -INFINITY) == -INFINITY); \
    assert(ceil_slot(&ctx, -INFINITY) == -INFINITY); \
    assert(floor_slot(&ctx, MAX) == MAX && floor_slot(&ctx, -MAX) == -MAX); \
    assert(ceil_slot(&ctx, MAX) == MAX && ceil_slot(&ctx, -MAX) == -MAX); \
    assert(floor_slot(&ctx, EDGE) == (EDGE) - (T)0.5); \
    assert(ceil_slot(&ctx, EDGE) == (EDGE) + (T)0.5); \
    assert(floor_slot(&ctx, -EDGE) == -(EDGE) - (T)0.5); \
    assert(ceil_slot(&ctx, -EDGE) == -(EDGE) + (T)0.5); \
    T lo = floor_slot(&ctx, MIN), hi = ceil_slot(&ctx, -MIN); \
    assert(lo == 0 && !signbit(lo)); \
    assert(hi == 0 && signbit(hi)); \
    assert(floor_slot(&ctx, -MIN) == -1 && ceil_slot(&ctx, MIN) == 1); \
} while (0)

static void pure_math(void) {
    zorn_fnptr_t slots[sizeof math_imports / sizeof math_imports[0]] = {0};
    zorn_ctx_t ctx = {.imports = slots};
    zorn_platform_error_t err = {0};
    assert(zorn_platform_resolve(math_imports, sizeof slots / sizeof slots[0], NULL, 0, false, slots, &err));
    /* The largest positive fractional inputs still round in opposite directions. */
    CHECK_MATH(float, F32, FLT_TRUE_MIN, FLT_MAX, 0x1.fffffep22f,
               0x1.6a09e6p0f, 0x1.6a09e6p-75f, 0x1.fffffep63f);
    CHECK_MATH(double, F64, DBL_TRUE_MIN, DBL_MAX, 0x1.fffffffffffffp51,
               0x1.6a09e667f3bcdp0, 0x1p-537, 0x1.fffffffffffffp511);
}

typedef struct {
    size_t calls, len;
    char bytes[64];
    char first[64];
    size_t first_len;
} capture_t;

static void capture_log(void *user, const char *bytes, size_t len) {
    capture_t *capture = user;
    size_t kept = len < sizeof capture->bytes ? len : sizeof capture->bytes - 1;
    if (kept) memcpy(capture->bytes, bytes, kept);
    capture->bytes[kept] = '\0';
    capture->len = len;
    if (capture->calls == 0) {
        memcpy(capture->first, capture->bytes, kept + 1);
        capture->first_len = len;
    }
    ++capture->calls;
}

/* Records every delivery in order for the ordering checks. */
typedef struct {
    size_t calls;
    char text[8][64];
    size_t len[8];
} ordered_t;

static void ordered_log(void *user, const char *bytes, size_t len) {
    ordered_t *o = user;
    assert(o->calls < 8 && len < sizeof o->text[0]);
    if (len) memcpy(o->text[o->calls], bytes, len);
    o->text[o->calls][len] = '\0';
    o->len[o->calls++] = len;
}

static uint64_t monotonic_ns(void) {
    struct timespec now;
    assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    return (uint64_t)now.tv_sec * UINT64_C(1000000000) + (uint64_t)now.tv_nsec;
}

static void grant_contexts(void) {
    const char clock[] = "clock", name[] = "zorn_clock_now_ns";
    const char sig[] = "fn zorn_clock_now_ns() caps [clock] -> u64";
    const zorn_import_t clock_import = {name, sig, clock};
    const char *const clock_grants[] = {clock}, *const log_grants[] = {"log"};
    zorn_fnptr_t clock_slot = NULL, log_slots[sizeof log_imports / sizeof log_imports[0]] = {0};
    zorn_ctx_t clock_ctx = {.imports = &clock_slot}, log_ctx = {.imports = log_slots};
    zorn_platform_error_t err = {0};

    reject(&clock_import, NULL, 0, "E_CAP_NOT_GRANTED");
    assert(zorn_platform_resolve(&clock_import, 1, clock_grants, 1, false, &clock_slot, &err));
    reject(&log_imports[LOG_STR], clock_grants, 1, "E_CAP_NOT_GRANTED");
    assert(zorn_platform_resolve(log_imports, sizeof log_slots / sizeof log_slots[0],
                               log_grants, 1, false, log_slots, &err));
    reject(&log_imports[LOG_STR], clock_grants, 1, "E_CAP_NOT_GRANTED");
    reject(&clock_import, log_grants, 1, "E_CAP_NOT_GRANTED");

    uint64_t (*clock_now)(zorn_ctx_t *) = (uint64_t (*)(zorn_ctx_t *))clock_ctx.imports[0];
    uint64_t published = clock_now(&clock_ctx);
    uint64_t before = monotonic_ns();
    uint64_t sample = zorn_platform_clock_refresh();
    uint64_t now = clock_now(&clock_ctx);
    assert(published <= now && before <= sample && sample <= now && now <= monotonic_ns());
    for (int i = 0; i < 1000; ++i) {
        zorn_platform_clock_refresh();
        uint64_t next = clock_now(&clock_ctx);
        assert(now <= next && next <= monotonic_ns());
        now = next;
    }
    /* No guard refresh occurs here: the import itself must sample the clock. */
    bool sub_ms = false;
    for (int attempt = 0; attempt < 100 && !sub_ms; ++attempt) {
        uint64_t start = clock_now(&clock_ctx);
        uint64_t work = monotonic_ns();
        while (monotonic_ns() - work < UINT64_C(10000)) {}
        uint64_t end = clock_now(&clock_ctx);
        assert(end >= start);
        sub_ms = end > start && end - start < UINT64_C(1000000);
    }
    assert(sub_ms);


    void (*log_str)(zorn_ctx_t *, zorn_str_t) = (void (*)(zorn_ctx_t *, zorn_str_t))log_ctx.imports[LOG_STR];
    void (*log_i64)(zorn_ctx_t *, int64_t) = (void (*)(zorn_ctx_t *, int64_t))log_ctx.imports[LOG_I64];
    void (*log_f64)(zorn_ctx_t *, double) = (void (*)(zorn_ctx_t *, double))log_ctx.imports[LOG_F64];
    const char bytes[] = {'a', '\0', 'b', 'x'};
    const char integer[] = "-9223372036854775808";

    /* Providers buffer; only the flush delivers, in order. */
    ordered_t o = {0};
    zorn_platform_set_log_sink(ordered_log, &o);
    zorn_platform_log_flush();
    assert(o.calls == 0);
    log_str(&log_ctx, (zorn_str_t){bytes, 3});
    log_str(&log_ctx, (zorn_str_t){bytes, 0});
    log_str(&log_ctx, (zorn_str_t){NULL, 0});
    log_i64(&log_ctx, INT64_MIN);
    log_f64(&log_ctx, -1.25);
    log_i64(&log_ctx, 42);
    assert(o.calls == 0);
    zorn_platform_log_flush();
    assert(o.calls == 6);
    assert(o.len[0] == 3 && memcmp(o.text[0], bytes, 3) == 0);
    assert(o.len[1] == 0 && o.len[2] == 0);
    assert(o.len[3] == sizeof integer - 1 && strcmp(o.text[3], integer) == 0);
    char *end;
    assert(strtod(o.text[4], &end) == -1.25 && end == o.text[4] + o.len[4]);
    assert(strcmp(o.text[5], "42") == 0);
    zorn_platform_log_flush();
    assert(o.calls == 6);

    /* Overflow: the first record that does not fit and every later one are
     * dropped, even one that would fit; one loss line follows the prefix. */
    capture_t log = {0};
    zorn_platform_set_log_sink(capture_log, &log);
    static char big[1000];
    memset(big, 'z', sizeof big);
    size_t sent = 0;
    for (; sent < 200; ++sent) log_str(&log_ctx, (zorn_str_t){big, sizeof big});
    log_i64(&log_ctx, 7); /* would fit in the 211-byte tail, but follows a loss */
    static char huge[70000];
    log_str(&log_ctx, (zorn_str_t){huge, sizeof huge});
    assert(log.calls == 0);
    zorn_platform_log_flush();
    /* 65536 / 1005 = 65 strings fit; the 66th and everything after it is lost. */
    const size_t kept = 65536 / 1005;
    assert(log.calls == kept + 1);
    assert(log.first_len == sizeof big && log.first[0] == 'z' && log.first[62] == 'z');
    char expected[64];
    snprintf(expected, sizeof expected, "zorn: %zu log records dropped", sent - kept + 2);
    assert(strcmp(log.bytes, expected) == 0);
    log = (capture_t){0};
    zorn_platform_log_flush();
    assert(log.calls == 0);

    /* The flush starts the next activation with an empty buffer: nothing is
     * dropped any more, and the loss line is not repeated. */
    ordered_t next = {0};
    zorn_platform_set_log_sink(ordered_log, &next);
    log_i64(&log_ctx, 7);
    log_str(&log_ctx, (zorn_str_t){bytes, 1});
    zorn_platform_log_flush();
    assert(next.calls == 2 && strcmp(next.text[0], "7") == 0 && next.len[1] == 1 && next.text[1][0] == 'a');

    /* A buffer filled exactly to capacity loses nothing; the next record is the first loss. */
    log = (capture_t){0};
    zorn_platform_set_log_sink(capture_log, &log);
    static char exact[65536 - 2 * 5 - 8];
    log_str(&log_ctx, (zorn_str_t){exact, sizeof exact});
    log_f64(&log_ctx, 0.5);
    log_str(&log_ctx, (zorn_str_t){NULL, 0}); /* 5 bytes, but no room left */
    log_i64(&log_ctx, 1);
    zorn_platform_log_flush();
    assert(log.calls == 3 && log.first_len == sizeof exact);
    assert(strcmp(log.bytes, "zorn: 2 log records dropped") == 0);
    zorn_platform_set_log_sink(NULL, NULL);
}

/* Resolve every registry import in shuffled orders: slot i holds the provider of
 * wanted[i], and invoking slot i behaves as that import, whatever its position. */
static void invoke_resolved(zorn_ctx_t *ctx, uint32_t i, const char *name, ordered_t *o) {
    const zorn_fnptr_t fn = ctx->imports[i];
    if (strcmp(name, "zorn_clock_now_ns") == 0) {
        uint64_t now = ((uint64_t (*)(zorn_ctx_t *))fn)(ctx);
        assert(now != 0 && now <= monotonic_ns());
    } else if (strcmp(name, "zorn_log_str") == 0) {
        char text[16];
        int n = snprintf(text, sizeof text, "str@%u", (unsigned)i);
        ((void (*)(zorn_ctx_t *, zorn_str_t))fn)(ctx, (zorn_str_t){text, (size_t)n});
        assert(snprintf(o->text[o->calls], sizeof o->text[0], "str@%u", (unsigned)i) == n);
        o->len[o->calls++] = (size_t)n;
    } else if (strcmp(name, "zorn_stdout_line") == 0) {
        /* An output record goes to the output descriptor, not the log sink. */
        char text[16];
        int n = snprintf(text, sizeof text, "out@%u", (unsigned)i);
        ((void (*)(zorn_ctx_t *, zorn_str_t))fn)(ctx, (zorn_str_t){text, (size_t)n});
    } else if (strcmp(name, "zorn_arg_count") == 0) {
        assert(((size_t (*)(zorn_ctx_t *))fn)(ctx) == 2);
    } else if (strcmp(name, "zorn_arg_len") == 0) {
        assert(((size_t (*)(zorn_ctx_t *, size_t))fn)(ctx, 0) == 2);
    } else if (strcmp(name, "zorn_arg_byte") == 0) {
        assert(((uint8_t (*)(zorn_ctx_t *, size_t, size_t))fn)(ctx, 0, 1) == 'b');
    } else if (strcmp(name, "zorn_log_i64") == 0) {
        ((void (*)(zorn_ctx_t *, int64_t))fn)(ctx, -1000 - (int64_t)i);
        o->len[o->calls] = (size_t)snprintf(o->text[o->calls], sizeof o->text[0], "%d", -1000 - (int)i);
        ++o->calls;
    } else if (strcmp(name, "zorn_log_f64") == 0) {
        ((void (*)(zorn_ctx_t *, double))fn)(ctx, (double)i + 0.5);
        o->len[o->calls] = (size_t)snprintf(o->text[o->calls], sizeof o->text[0], "%u.5", (unsigned)i);
        ++o->calls;
    } else {
        /* 2.25: sqrt 1.5, floor 2, ceil 3 at the import's own width. */
        const double expect = strncmp(name, "zorn_sqrt", 7) == 0 ? 1.5
                            : strncmp(name, "zorn_floor", 8) == 0 ? 2.0 : 3.0;
        assert(strncmp(name, "zorn_sqrt", 7) == 0 || strncmp(name, "zorn_floor", 8) == 0 ||
               strncmp(name, "zorn_ceil", 7) == 0);
        const size_t len = strlen(name);
        if (strcmp(name + len - 4, "_f32") == 0) {
            assert(((float (*)(zorn_ctx_t *, float))fn)(ctx, 2.25f) == (float)expect);
        } else {
            assert(strcmp(name + len - 4, "_f64") == 0);
            assert(((double (*)(zorn_ctx_t *, double))fn)(ctx, 2.25) == expect);
        }
    }
}

static void invoke_event_counters(zorn_ctx_t *ctx, const zorn_import_t *wanted, uint32_t count) {
    const char *const names[] = {"zorn_event_open", "zorn_event_add", "zorn_event_take", "zorn_event_close"};
    zorn_fnptr_t events[sizeof names / sizeof names[0]];
    for (size_t j = 0; j < sizeof events / sizeof events[0]; ++j) {
        uint32_t i = 0;
        while (i < count && strcmp(wanted[i].name, names[j]) != 0) ++i;
        assert(i < count);
        events[j] = ctx->imports[i];
    }

    zorn_handle_t (*open_event)(zorn_ctx_t *) = (zorn_handle_t (*)(zorn_ctx_t *))events[0];
    int64_t (*add)(zorn_ctx_t *, zorn_handle_t, uint64_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t, uint64_t))events[1];
    int64_t (*take)(zorn_ctx_t *, zorn_handle_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t))events[2];
    bool (*close_event)(zorn_ctx_t *, zorn_handle_t) = (bool (*)(zorn_ctx_t *, zorn_handle_t))events[3];
    zorn_handle_t h = open_event(ctx);
    assert(h.gen != 0);
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_EVENT, h);
    int flags = fcntl(fd, F_GETFL);
    assert(flags >= 0 && (flags & O_NONBLOCK) && fcntl(fd, F_GETFD) == FD_CLOEXEC);
    assert(take(ctx, h) == -EAGAIN);
    assert(add(ctx, h, UINT64_MAX) == -EINVAL);
    assert(add(ctx, h, 4) == 0 && add(ctx, h, 7) == 0 && take(ctx, h) == 11);
    assert(add(ctx, h, UINT64_MAX - 1) == 0 && add(ctx, h, 1) == -EAGAIN);
    assert(take(ctx, h) == INT64_MAX && take(ctx, h) == -EAGAIN);
    assert(close_event(ctx, h));
    assert(!close_event(ctx, h) && add(ctx, h, 1) == -EBADF && take(ctx, h) == -EBADF);
}

static void invoke_poll(zorn_ctx_t *ctx, const zorn_import_t *wanted, uint32_t count) {
    const char *const names[] = {"zorn_poll_watch_event", "zorn_poll_timer", "zorn_poll_cancel",
                                 "zorn_poll_next", "zorn_poll_wait", "zorn_event_open",
                                 "zorn_event_add", "zorn_event_close"};
    zorn_fnptr_t funcs[sizeof names / sizeof names[0]];
    for (size_t j = 0; j < sizeof funcs / sizeof funcs[0]; ++j) {
        uint32_t i = 0;
        while (i < count && strcmp(wanted[i].name, names[j]) != 0) ++i;
        assert(i < count);
        funcs[j] = ctx->imports[i];
    }
    int64_t (*watch)(zorn_ctx_t *, zorn_handle_t, uint64_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t, uint64_t))funcs[0];
    int64_t (*timer)(zorn_ctx_t *, uint64_t, uint32_t) = (int64_t (*)(zorn_ctx_t *, uint64_t, uint32_t))funcs[1];
    bool (*cancel)(zorn_ctx_t *, uint64_t) = (bool (*)(zorn_ctx_t *, uint64_t))funcs[2];
    int64_t (*next)(zorn_ctx_t *) = (int64_t (*)(zorn_ctx_t *))funcs[3];
    void (*wait)(zorn_ctx_t *, uint32_t) = (void (*)(zorn_ctx_t *, uint32_t))funcs[4];
    zorn_handle_t (*open_event)(zorn_ctx_t *) = (zorn_handle_t (*)(zorn_ctx_t *))funcs[5];
    int64_t (*add)(zorn_ctx_t *, zorn_handle_t, uint64_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t, uint64_t))funcs[6];
    bool (*close_event)(zorn_ctx_t *, zorn_handle_t) = (bool (*)(zorn_ctx_t *, zorn_handle_t))funcs[7];
    zorn_handle_t h = open_event(ctx);
    assert(watch(ctx, h, 7) == 0 && timer(ctx, 5, 0) == 0 && add(ctx, h, 1) == 0);
    assert(next(ctx) == 5 && next(ctx) == 7 && next(ctx) == 0);
    assert(timer(ctx, 8, 1000) == 0 && cancel(ctx, 8));
    wait(ctx, 1000);
    assert(close_event(ctx, h));
}

static void shuffled_imports(void) {
    size_t count = 0;
    const zorn_platform_import_t *registry = zorn_platform_imports(&count);
    assert(count > 0 && count <= UINT32_MAX);
    const char *const grants[] = {"args", "clock", "event", "files", "log", "poll", "process", "sound", "stderr", "stdin", "stdout", "tcp", "window"};
    size_t cap_count;
    const char *const *caps = zorn_platform_caps(&cap_count);
    assert(cap_count == sizeof grants / sizeof grants[0]);
    for (size_t i = 0; i < cap_count; ++i) assert(strcmp(caps[i], grants[i]) == 0);
    zorn_resources_t resources = {0};
    zorn_ctx_host_t base = {.resources = &resources};
    static const char *const args[] = {"ab", ""};
    assert(zorn_platform_set_args(2, args));
    int out[2];
    assert(pipe(out) == 0 && fcntl(out[0], F_SETFL, O_NONBLOCK) == 0);
    zorn_platform_set_output_fd(out[1]);
    uint32_t perm[count];
    for (uint32_t i = 0; i < count; ++i) perm[i] = i;
    uint64_t state = UINT64_C(0x2545f4914f6cdd1d);
    zorn_platform_clock_refresh();
    for (int round = 0; round < 64; ++round) {
        if (round == 1) { /* reversed */
            for (uint32_t i = 0; i < count / 2; ++i) {
                uint32_t t = perm[i]; perm[i] = perm[count - 1 - i]; perm[count - 1 - i] = t;
            }
        } else if (round > 1) { /* Fisher-Yates with xorshift64 */
            for (uint32_t i = (uint32_t)count - 1; i > 0; --i) {
                state ^= state << 13; state ^= state >> 7; state ^= state << 17;
                uint32_t j = (uint32_t)(state % (i + 1u)), t = perm[i];
                perm[i] = perm[j]; perm[j] = t;
            }
        }
        zorn_import_t wanted[count];
        zorn_fnptr_t slots[count];
        for (uint32_t i = 0; i < count; ++i)
            wanted[i] = (zorn_import_t){registry[perm[i]].name, registry[perm[i]].sig, registry[perm[i]].cap};
        zorn_platform_error_t err = {0};
        assert(zorn_platform_resolve(wanted, (uint32_t)count, grants, (uint32_t)cap_count, true, slots, &err));
        for (uint32_t i = 0; i < count; ++i) assert(slots[i] == registry[perm[i]].fn);

        /* Call in a second, independent order; log records keep that order. */
        zorn_ctx_t ctx = {.imports = slots, .host = &base};
        ordered_t expected = {0}, got = {0};
        zorn_platform_set_log_sink(ordered_log, &got);
        for (uint32_t k = 0; k < count; ++k) {
            const uint32_t i = (uint32_t)((count + (uint32_t)round - k) % count);
            if (!registry[perm[i]].run_once && strncmp(wanted[i].name, "zorn_event_", 9) != 0 &&
                strncmp(wanted[i].name, "zorn_sound_", 9) != 0 && strncmp(wanted[i].name, "zorn_poll_", 8) != 0 &&
                strncmp(wanted[i].name, "zorn_tcp_", 7) != 0 && strncmp(wanted[i].name, "zorn_process_", 11) != 0 &&
                strncmp(wanted[i].name, "zorn_window_", 10) != 0)
                invoke_resolved(&ctx, i, wanted[i].name, &expected);
        }
        invoke_event_counters(&ctx, wanted, (uint32_t)count);
        invoke_poll(&ctx, wanted, (uint32_t)count);
        zorn_platform_log_flush();
        assert(got.calls == 3 && expected.calls == 3);
        for (size_t r = 0; r < got.calls; ++r)
            assert(got.len[r] == expected.len[r] && strcmp(got.text[r], expected.text[r]) == 0);
        char line[32], want[32];
        ssize_t n = read(out[0], line, sizeof line);
        uint32_t at = 0;
        while (strcmp(wanted[at].name, "zorn_stdout_line") != 0) ++at;
        assert(n == snprintf(want, sizeof want, "out@%u\n", (unsigned)at) && memcmp(line, want, (size_t)n) == 0);
    }
    zorn_resources_destroy(&resources);
    zorn_platform_set_log_sink(NULL, NULL);
    zorn_platform_set_output_fd(STDOUT_FILENO);
    assert(zorn_platform_set_args(0, NULL));
    close(out[0]);
    close(out[1]);
}

typedef struct {
    zorn_bytes_t result;
    uint8_t storage[8193];
    size_t polls;
} arg_copy_t;

static void arg_copy_grow(zorn_ctx_t *ctx, zorn_bytes_t *dst, uint32_t site) {
    arg_copy_t *copy = ctx->host;
    assert(dst == &copy->result && dst->cap == 0 && site == 17);
    dst->data = copy->storage;
    dst->cap = sizeof copy->storage;
}

static void arg_copy_poll(zorn_ctx_t *ctx, uint32_t site) {
    arg_copy_t *copy = ctx->host;
    assert(site == 17 && copy->result.len == copy->polls * 4096);
    ++copy->polls;
}

/* Program arguments (DESIGN.md §10.6.5): the `args` capability gates three providers that read
 * the host's argument table byte by byte, including empty arguments, spaces and bytes that are
 * not UTF-8; an index out of range reads as length 0 and byte 0, never past the table. */
static void program_args(void) {
    const zorn_import_t wanted[] = {
        {"zorn_arg_count", "fn zorn_arg_count() caps [args] -> usize", "args"},
        {"zorn_arg_len", "fn zorn_arg_len(usize) caps [args] -> usize", "args"},
        {"zorn_arg_byte", "fn zorn_arg_byte(usize, usize) caps [args] -> u8", "args"},
    };
    zorn_fnptr_t slots[3] = {0};
    zorn_platform_error_t err = {0};
    const char *const stdout_only[] = {"stdout"};
    assert(!zorn_platform_resolve(wanted, 3, stdout_only, 1, false, slots, &err));
    assert(strcmp(err.code, "E_CAP_NOT_GRANTED") == 0 && strcmp(err.name, "zorn_arg_count") == 0);
    const char *const grants[] = {"args"};
    assert(zorn_platform_resolve(wanted, 3, grants, 1, false, slots, &err));
    zorn_ctx_t ctx = {.imports = slots};
    size_t (*count)(zorn_ctx_t *) = (size_t (*)(zorn_ctx_t *))slots[0];
    size_t (*len)(zorn_ctx_t *, size_t) = (size_t (*)(zorn_ctx_t *, size_t))slots[1];
    uint8_t (*byte)(zorn_ctx_t *, size_t, size_t) = (uint8_t (*)(zorn_ctx_t *, size_t, size_t))slots[2];

    assert(count(&ctx) == 0 && len(&ctx, 0) == 0 && byte(&ctx, 0, 0) == 0);
    static const char *const args[] = {"two words", "", "\xff\x01-"};
    assert(zorn_platform_set_args(3, args));
    assert(count(&ctx) == 3);
    assert(len(&ctx, 0) == 9 && byte(&ctx, 0, 3) == ' ' && byte(&ctx, 0, 8) == 's');
    assert(len(&ctx, 1) == 0 && byte(&ctx, 1, 0) == 0);
    assert(len(&ctx, 2) == 3 && byte(&ctx, 2, 0) == 0xff && byte(&ctx, 2, 1) == 0x01 && byte(&ctx, 2, 2) == '-');
    assert(byte(&ctx, 0, 9) == 0 && len(&ctx, 3) == 0 && byte(&ctx, 3, 0) == 0 && len(&ctx, SIZE_MAX) == 0);

    arg_copy_t copy = {0};
    char argument[sizeof copy.storage + 1];
    memset(argument, 'x', sizeof copy.storage);
    argument[sizeof copy.storage] = '\0';
    const char *long_args[] = {argument};
    assert(zorn_platform_set_args(1, long_args));
    const zorn_host_api_t api = {.safepoint = arg_copy_poll, .bytes_grow = arg_copy_grow};
    ctx.api = &api;
    ctx.host = &copy;
    atomic_store(&ctx.poll, 1);
    zorn_arg_get(&ctx, slots[0], slots[1], slots[2], 0, &copy.result, 17);
    assert(copy.polls == 3 && copy.result.len == sizeof copy.storage);
    assert(memcmp(copy.result.data, argument, copy.result.len) == 0);

    assert(zorn_platform_set_args(0, NULL));
    assert(count(&ctx) == 0);
}

/* println (DESIGN.md §10.6.1): output records reach the output descriptor byte for byte with
 * one LF each, in issue order with log records, under the shared budget and prefix rule. */
static void output_records(void) {
    const zorn_import_t wanted[] = {
        {"zorn_stdout_line", "fn zorn_stdout_line(in str) caps [stdout] -> void", "stdout"},
        log_imports[LOG_STR],
    };
    zorn_fnptr_t slots[2] = {0};
    zorn_platform_error_t err = {0};
    const char *const log_only[] = {"log"};
    assert(!zorn_platform_resolve(wanted, 2, log_only, 1, false, slots, &err));
    assert(strcmp(err.code, "E_CAP_NOT_GRANTED") == 0 && strcmp(err.name, "zorn_stdout_line") == 0);
    const char *const grants[] = {"stdout", "log"};
    assert(zorn_platform_resolve(wanted, 2, grants, 2, false, slots, &err));
    zorn_ctx_t ctx = {.imports = slots};
    void (*line)(zorn_ctx_t *, zorn_str_t) = (void (*)(zorn_ctx_t *, zorn_str_t))slots[0];
    void (*log_str)(zorn_ctx_t *, zorn_str_t) = (void (*)(zorn_ctx_t *, zorn_str_t))slots[1];
    int out[2];
    assert(pipe(out) == 0 && fcntl(out[0], F_SETFL, O_NONBLOCK) == 0);
    zorn_platform_set_output_fd(out[1]);
    ordered_t o = {0};
    zorn_platform_set_log_sink(ordered_log, &o);

    static const char nul[] = {'a', '\0', 'b'};
    line(&ctx, (zorn_str_t){"Hello, world!", 13});
    log_str(&ctx, (zorn_str_t){"between", 7});
    line(&ctx, (zorn_str_t){NULL, 0});
    line(&ctx, (zorn_str_t){nul, sizeof nul});
    char got[64];
    assert(read(out[0], got, sizeof got) < 0); /* nothing before the flush */
    zorn_platform_log_flush();
    static const char want[] = "Hello, world!\n\na\0b\n";
    assert(read(out[0], got, sizeof got) == (ssize_t)(sizeof want - 1) && memcmp(got, want, sizeof want - 1) == 0);
    assert(o.calls == 1 && strcmp(o.text[0], "between") == 0);

    /* Output and log share the 64 KiB budget: once a record is dropped, later ones are too. */
    static char big[40000];
    memset(big, 'x', sizeof big);
    o.calls = 0;
    line(&ctx, (zorn_str_t){big, sizeof big});
    line(&ctx, (zorn_str_t){big, sizeof big}); /* does not fit: dropped */
    line(&ctx, (zorn_str_t){"late", 4});      /* would fit, still dropped */
    zorn_platform_log_flush();
    size_t total = 0;
    for (ssize_t n; (n = read(out[0], got, sizeof got)) > 0;) total += (size_t)n;
    assert(total == sizeof big + 1);
    assert(o.calls == 1 && strcmp(o.text[0], "zorn: 2 log records dropped") == 0);

    /* A closed reader is ignored (SIGPIPE is the embedder's choice; here it is ignored). */
    signal(SIGPIPE, SIG_IGN);
    close(out[0]);
    line(&ctx, (zorn_str_t){"lost", 4});
    zorn_platform_log_flush();
    zorn_platform_set_output_fd(STDOUT_FILENO);
    zorn_platform_set_log_sink(NULL, NULL);
    close(out[1]);
}

/* Counted multi-byte UTF-8 (2-, 3- and 4-byte sequences) reaches the sink byte for byte. */
static void utf8_log_round_trip(void) {
    zorn_fnptr_t slot = NULL;
    zorn_ctx_t ctx = {.imports = &slot};
    const char *const grants[] = {"log"};
    assert(zorn_platform_resolve(&log_imports[LOG_STR], 1, grants, 1, false, &slot, NULL));
    void (*log_str)(zorn_ctx_t *, zorn_str_t) = (void (*)(zorn_ctx_t *, zorn_str_t))slot;
    /* "h\u00e9 \u20ac \U0001D11E \u4e16\u754c" spelled as bytes, then an embedded NUL. */
    static const unsigned char utf8[] = {
        'h', 0xc3, 0xa9, ' ', 0xe2, 0x82, 0xac, ' ', 0xf0, 0x9d, 0x84, 0x9e, ' ',
        0xe4, 0xb8, 0x96, 0xe7, 0x95, 0x8c, 0x00, 0xc3, 0xbf,
    };
    ordered_t o = {0};
    zorn_platform_set_log_sink(ordered_log, &o);
    log_str(&ctx, (zorn_str_t){(const char *)utf8, sizeof utf8});
    log_str(&ctx, (zorn_str_t){(const char *)utf8 + 8, 4}); /* one 4-byte scalar alone */
    zorn_platform_log_flush();
    assert(o.calls == 2);
    assert(o.len[0] == sizeof utf8 && memcmp(o.text[0], utf8, sizeof utf8) == 0);
    assert(o.len[1] == 4 && memcmp(o.text[1], utf8 + 8, 4) == 0);
    zorn_platform_set_log_sink(NULL, NULL);
}

/* floor/ceil against libm, bit for bit (any NaN for a NaN). */
static void check_f32(float (*fl)(zorn_ctx_t *, float), float (*ce)(zorn_ctx_t *, float),
                      zorn_ctx_t *ctx, uint32_t bits) {
    float x;
    memcpy(&x, &bits, sizeof x);
    float a = fl(ctx, x), b = ce(ctx, x), ea = floorf(x), eb = ceilf(x);
    if (isnan(x)) {
        assert(isnan(a) && isnan(b));
    } else {
        assert(memcmp(&a, &ea, sizeof a) == 0 && memcmp(&b, &eb, sizeof b) == 0);
    }
}

/* An exhaustive sweep takes about ten seconds: instead a dense stride over all
 * bit patterns, plus every sign and exponent with the mantissas around each
 * rounding boundary (2^k - 1, 2^k, 2^k + 1). */
static void sweep_f32(float (*fl)(zorn_ctx_t *, float), float (*ce)(zorn_ctx_t *, float), zorn_ctx_t *ctx) {
    for (uint64_t bits = 0; bits <= UINT32_MAX; bits += 61) check_f32(fl, ce, ctx, (uint32_t)bits);
    for (uint32_t sign = 0; sign < 2; ++sign) {
        for (uint32_t e = 0; e < 256; ++e) {
            const uint32_t head = sign << 31 | e << 23;
            check_f32(fl, ce, ctx, head | 0x7fffffu);
            for (uint32_t k = 0; k < 23; ++k) {
                const uint32_t p = UINT32_C(1) << k;
                check_f32(fl, ce, ctx, head | (p - 1));
                check_f32(fl, ce, ctx, head | p);
                check_f32(fl, ce, ctx, head | (p + 1));
                check_f32(fl, ce, ctx, head | (0x7fffffu & ~(p - 1)));
            }
        }
    }
}

static void check_f64(double (*fl)(zorn_ctx_t *, double), double (*ce)(zorn_ctx_t *, double),
                      zorn_ctx_t *ctx, uint64_t bits) {
    double x;
    memcpy(&x, &bits, sizeof x);
    double a = fl(ctx, x), b = ce(ctx, x), ea = floor(x), eb = ceil(x);
    if (isnan(x)) {
        assert(isnan(a) && isnan(b));
    } else {
        assert(memcmp(&a, &ea, sizeof a) == 0 && memcmp(&b, &eb, sizeof b) == 0);
    }
}

static void rounding_sweeps(void) {
    zorn_fnptr_t slots[sizeof math_imports / sizeof math_imports[0]] = {0};
    zorn_ctx_t ctx = {.imports = slots};
    assert(zorn_platform_resolve(math_imports, sizeof slots / sizeof slots[0], NULL, 0, false, slots, NULL));
    sweep_f32((float (*)(zorn_ctx_t *, float))slots[FLOOR_F32],
              (float (*)(zorn_ctx_t *, float))slots[CEIL_F32], &ctx);

    double (*fl)(zorn_ctx_t *, double) = (double (*)(zorn_ctx_t *, double))slots[FLOOR_F64];
    double (*ce)(zorn_ctx_t *, double) = (double (*)(zorn_ctx_t *, double))slots[CEIL_F64];
    /* Every exponent with sign, edge mantissas, and neighbours of each. */
    const uint64_t mantissas[] = {0, 1, 2, UINT64_C(0x0008000000000000), UINT64_C(0x0008000000000001),
                                  UINT64_C(0x0007ffffffffffff), UINT64_C(0x000ffffffffffffe),
                                  UINT64_C(0x000fffffffffffff), UINT64_C(0x0004000000000000)};
    for (uint64_t sign = 0; sign < 2; ++sign)
        for (uint64_t e = 0; e < 2048; ++e)
            for (size_t m = 0; m < sizeof mantissas / sizeof mantissas[0]; ++m)
                check_f64(fl, ce, &ctx, sign << 63 | e << 52 | mantissas[m]);
    /* Randomized: uniform bit patterns, and patterns biased to |x| in [2^-2, 2^54). */
    uint64_t state = UINT64_C(0x9e3779b97f4a7c15);
    for (int i = 0; i < 1000000; ++i) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        uint64_t bits = state;
        if (i & 1) {
            uint64_t e = 1021 + (state >> 32) % 56;
            bits = (state & UINT64_C(0x800fffffffffffff)) | e << 52;
        }
        check_f64(fl, ce, &ctx, bits);
    }
}

/* One process-wide identity table shared by every adapter generation. The
 * copies below stand in for two adapters naming the same nominal type. */
static void native_handles(void) {
    int first, second;
    char type[16] = "Thing";
    zorn_handle_t a = zorn_native_handle_put(NULL, &first, type);
    assert(a.index >= UINT32_C(0x40000000) && a.gen);
    assert(zorn_native_handle_get(NULL, a, "Thing") == &first);
    zorn_handle_t again = zorn_native_handle_put(NULL, &first, "Thing");
    assert(again.index == a.index && again.gen == a.gen);
    /* The slot keeps its own name: the caller's literal may disappear. */
    memcpy(type, "Other", 6);
    assert(zorn_native_handle_get(NULL, a, "Thing") == &first);
    zorn_native_handle_invalidate(NULL, a, "Thing");
    zorn_handle_t next = zorn_native_handle_put(NULL, &first, "Thing");
    assert(next.index == a.index && next.gen != a.gen);
    zorn_handle_t b = zorn_native_handle_put(NULL, &second, "Thing");
    assert(zorn_native_handle_get(NULL, b, "Thing") == &second);
    assert(zorn_native_handle_get(NULL, (zorn_handle_t){0}, "Thing") == NULL);
    zorn_handle_t none = zorn_native_handle_put(NULL, NULL, "Thing");
    assert(none.index == 0 && none.gen == 0);
    zorn_native_handle_invalidate(NULL, b, "Thing");
    zorn_native_handle_invalidate(NULL, next, "Thing");
    char qualified[301];
    memset(qualified, 'T', sizeof qualified - 1);
    qualified[sizeof qualified - 1] = '\0';
    b = zorn_native_handle_put(NULL, &second, qualified);
    assert(zorn_native_handle_get(NULL, b, qualified) == &second);
    zorn_native_handle_invalidate(NULL, b, qualified);
}

static const zorn_import_t native_probe = {
    "native_probe", "fn native_probe(i32) caps [native] -> i32", "native"
};

static bool native_probe_resolve(uint64_t generation, zorn_fnptr_t *slot) {
    const char *grants[] = {"native"};
    zorn_platform_error_t err = {0};
    return zorn_platform_resolve_at(generation, &native_probe, 1, grants, 1, false, slot, &err);
}

static int32_t native_probe_call(uint64_t generation) {
    zorn_fnptr_t slot = NULL;
    assert(native_probe_resolve(generation, &slot));
    int32_t (*fn)(zorn_ctx_t *, int32_t) = (int32_t (*)(zorn_ctx_t *, int32_t))slot;
    return fn(NULL, 40);
}

/* A replacement is generation-scoped: the candidate resolves before it is
 * published, the previous generation stays resolvable for rollback, and a
 * discarded candidate provides no imports. */
static void native_adapter_generations(void) {
    const char *build = getenv("ZORN_BUILD_DIR");
    if (!build) return; /* fixture paths are provided by make test */
    char a[1024], b[1024], callbacks[1024];
    snprintf(a, sizeof a, "%s/tests/fixtures/native_adapter_v2_a.so", build);
    snprintf(b, sizeof b, "%s/tests/fixtures/native_adapter_v2_b.so", build);
    snprintf(callbacks, sizeof callbacks, "%s/tests/fixtures/native_adapter_v2_callbacks.so", build);
    const char *why = NULL;
    assert(zorn_platform_load_native(a, &why));
    assert(zorn_platform_native_generation() == 1);
    assert(zorn_platform_native_patch_supported());
    assert(native_probe_call(0) == 41);

    uint64_t staged = 0;
    assert(zorn_platform_native_stage(b, 1, &staged, &why));
    assert(staged == 2 && native_probe_call(staged) == 42);
    assert(native_probe_call(0) == 41); /* not published yet */
    assert(zorn_platform_native_publish(staged));
    assert(zorn_platform_native_generation() == 2 && native_probe_call(0) == 42);
    /* Rollback redirects resolution while the previous DSO stays loaded. */
    assert(zorn_platform_native_select(1) && native_probe_call(0) == 41);
    assert(zorn_platform_native_select(2) && native_probe_call(0) == 42);

    /* Process-lifetime callbacks and a stale base fail closed before loading. */
    assert(!zorn_platform_native_stage(callbacks, 2, &staged, &why));
    assert(!zorn_platform_native_stage(a, 1, &staged, &why));
    assert(zorn_platform_native_stage(a, 2, &staged, &why) && staged == 3);
    zorn_platform_native_discard(staged);
    zorn_fnptr_t slot = NULL;
    assert(!native_probe_resolve(staged, &slot)); /* discarded: no native import */
    assert(native_probe_call(0) == 42);
}

int main(void) {
    pure_math();
    rounding_sweeps();
    grant_contexts();
    diagnostics();
    shuffled_imports();
    utf8_log_round_trip();
    output_records();
    program_args();
    native_handles();
    native_adapter_generations();
    return 0;
}
