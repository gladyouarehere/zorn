#define _XOPEN_SOURCE 700
/* UTF-8 text (DESIGN.md §10.6.18, A79): the inline zorn_string_* helpers of zorn_rt.h with
 * their traps, reflection ({"chars", "text"} paginated by code points), validation, clone and
 * the ZRSTATE1 encoding. */
#include "zorn_reflect.h"
#include "zorn_store.h"

#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures;
#define CHECK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #cond); \
        ++failures; \
    } \
} while (0)

/* A host API backed by a real domain, with deterministic trap and poll injection. */

static jmp_buf trap_env;
static uint32_t trap_code, trap_site;
static bool trap_armed;
static unsigned polls_until_interrupt;
static unsigned grow_calls;
static zorn_domain_t *dom;

static _Noreturn void fake_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    (void)ctx;
    if (!trap_armed) {
        fprintf(stderr, "unexpected %s at site %u\n", zorn_trap_name(code), site);
        abort();
    }
    trap_code = code;
    trap_site = site;
    longjmp(trap_env, 1);
}

static void api_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site) { fake_trap(ctx, code, site); }

static void api_grow(zorn_ctx_t *ctx, zorn_bytes_t *b, uint32_t site)
{
    ++grow_calls;
    if (!zorn_bytes_grow_in(dom, b)) fake_trap(ctx, ZORN_TRAP_OOM, site);
}

static void api_safepoint(zorn_ctx_t *ctx, uint32_t site)
{
    if (polls_until_interrupt && --polls_until_interrupt == 0)
        fake_trap(ctx, ZORN_TRAP_INTERRUPT, site);
}

static const zorn_host_api_t api = {
    .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t), .trap = api_trap,
    .bytes_grow = api_grow, .safepoint = api_safepoint,
};
static zorn_ctx_t ctx = {.api = &api};

static void interrupt_after(unsigned polls)
{
    polls_until_interrupt = polls;
    atomic_store_explicit(&ctx.poll, 1, memory_order_relaxed);
}

/* stmt must trap with code at site. Strings under test are static, so their values after
 * the longjmp are determinate. */
#define TRAPS(code, site, stmt) do { \
    trap_code = trap_site = 0; \
    trap_armed = true; \
    if (setjmp(trap_env) == 0) { \
        stmt; \
        CHECK(!"expected a trap"); \
    } \
    trap_armed = false; \
    atomic_store_explicit(&ctx.poll, 0, memory_order_relaxed); \
    CHECK(trap_code == (code) && trap_site == (site)); \
} while (0)

#define LIT(s) ((zorn_str_t){(s), sizeof(s) - 1})

static bool holds(const zorn_bytes_t *s, const char *bytes, size_t n)
{
    return s->len == n && (!n || !memcmp(s->data, bytes, n));
}
#define HOLDS(s, lit) holds((s), (lit), sizeof(lit) - 1)

static void reset(zorn_bytes_t *s)
{
    zorn_bytes_destroy_in(dom, s);
}

/* Build a string from raw bytes that the test knows to be well-formed. */
static void set_raw(zorn_bytes_t *s, const char *bytes, size_t n)
{
    reset(s);
    zorn_string_push_str(&ctx, s, (zorn_str_t){bytes, n}, 1);
}

/* ---- Basic operations ----------------------------------------------------------- */

static void test_program(void)
{
    /* The program of §10.6.18. */
    static zorn_bytes_t t, p;
    zorn_string_push_str(&ctx, &t, LIT("Gr\xC3\xBC\xC3\x9F" "e, "), 1);
    zorn_string_push_str(&ctx, &t, LIT("Zo\xC3\xAB \xF0\x9F\x99\x82"), 2);
    zorn_string_push_str(&ctx, &p, LIT("Zo\xC3\xAB"), 3);
    size_t at = 0;
    CHECK(zorn_string_find(&ctx, &t, &p, 0, &at, 1) && at == 9);
    CHECK(zorn_string_len(&t) == 18 && zorn_string_char_count(&ctx, &t, 1) == 12);
    zorn_str_t v = zorn_string_view(&t);
    CHECK(v.len == 18 && !memcmp(v.ptr, "Gr\xC3\xBC\xC3\x9F" "e, Zo\xC3\xAB \xF0\x9F\x99\x82", 18));
    CHECK(zorn_string_char_at(&ctx, &t, 2, 4) == 0xFCu && zorn_string_next(&ctx, &t, 2, 4) == 4);
    CHECK(zorn_string_char_at(&ctx, &t, 14, 4) == 0x1F642u && zorn_string_next(&ctx, &t, 14, 4) == 18);
    CHECK(zorn_string_byte(&ctx, &t, 3, 5) == 0xBCu);
    reset(&t);
    reset(&p);
}

static void test_empty(void)
{
    static zorn_bytes_t e, s, out;
    size_t at = 99;
    CHECK(zorn_string_len(&e) == 0 && zorn_string_char_count(&ctx, &e, 1) == 0);
    zorn_str_t v = zorn_string_view(&e);
    CHECK(v.ptr && v.len == 0);
    /* Nothing is allocated for empty contents. */
    grow_calls = 0;
    zorn_string_push_str(&ctx, &e, (zorn_str_t){NULL, 0}, 1);
    zorn_string_push_str(&ctx, &e, LIT(""), 1);
    zorn_string_append(&ctx, &e, &s, 1);
    CHECK(zorn_string_push_utf8(&ctx, &e, &s, 1));
    CHECK(zorn_string_push_utf8_lossy(&ctx, &e, &s, 1) == 0);
    zorn_string_slice(&ctx, &e, 0, 0, &out, 1);
    CHECK(out.data == NULL && out.len == 0 && out.cap == 0);
    zorn_string_to_bytes(&ctx, &e, &out, 1);
    CHECK(out.data == NULL && out.len == 0 && out.cap == 0);
    CHECK(e.data == NULL && e.cap == 0 && grow_calls == 0 && zorn_domain_count(dom) == 0);
    /* An empty pattern is found at 0; nothing else is. */
    CHECK(zorn_string_find(&ctx, &e, &s, 0, &at, 1) && at == 0);
    CHECK(!zorn_string_find(&ctx, &e, &s, 1, &at, 1));
    zorn_string_push_str(&ctx, &s, LIT("a"), 1);
    CHECK(!zorn_string_find(&ctx, &e, &s, 0, &at, 1));
    CHECK(zorn_string_find(&ctx, &s, &e, 0, &at, 1) && at == 0);
    CHECK(zorn_string_find(&ctx, &s, &e, 1, &at, 1) && at == 1);
    CHECK(zorn_string_eq(&ctx, &e, &e, 1) && zorn_string_cmp(&ctx, &e, &e, 1) == 0);
    CHECK(!zorn_string_eq(&ctx, &e, &s, 1) && zorn_string_cmp(&ctx, &e, &s, 1) == -1 && zorn_string_cmp(&ctx, &s, &e, 1) == 1);
    TRAPS(ZORN_TRAP_INDEX_OOB, 7, zorn_string_byte(&ctx, &e, 0, 7));
    TRAPS(ZORN_TRAP_INDEX_OOB, 8, zorn_string_char_at(&ctx, &e, 0, 8));
    TRAPS(ZORN_TRAP_INDEX_OOB, 9, zorn_string_next(&ctx, &e, 0, 9));
    TRAPS(ZORN_TRAP_INDEX_OOB, 10, zorn_string_slice(&ctx, &e, 0, 1, &out, 10));
    reset(&s);
}

/* U+0000 is an ordinary code point. */
static void test_nul(void)
{
    static zorn_bytes_t s, b;
    zorn_string_push_char(&ctx, &s, 0, 1);
    CHECK(HOLDS(&s, "\0") && zorn_string_char_count(&ctx, &s, 1) == 1);
    CHECK(zorn_string_byte(&ctx, &s, 0, 1) == 0 && zorn_string_char_at(&ctx, &s, 0, 1) == 0);
    zorn_string_push_str(&ctx, &s, LIT("a\0b"), 1);
    CHECK(HOLDS(&s, "\0a\0b") && zorn_string_char_count(&ctx, &s, 1) == 4);
    zorn_bytes_push(&ctx, &b, 0, 1);
    CHECK(zorn_string_push_utf8(&ctx, &s, &b, 1) && HOLDS(&s, "\0a\0b\0"));
    reset(&s);
    zorn_bytes_destroy_in(dom, &b);
}

static void test_push_char(void)
{
    static zorn_bytes_t s;
    static const struct { uint32_t c; const char *utf8; size_t n; } cases[] = {
        {0x41, "A", 1}, {0x7F, "\x7F", 1}, {0x80, "\xC2\x80", 2}, {0xE9, "\xC3\xA9", 2},
        {0x7FF, "\xDF\xBF", 2}, {0x800, "\xE0\xA0\x80", 3}, {0xD7FF, "\xED\x9F\xBF", 3},
        {0xE000, "\xEE\x80\x80", 3}, {0xFFFD, "\xEF\xBF\xBD", 3}, {0xFFFF, "\xEF\xBF\xBF", 3},
        {0x10000, "\xF0\x90\x80\x80", 4}, {0x1F642, "\xF0\x9F\x99\x82", 4},
        {0x10FFFF, "\xF4\x8F\xBF\xBF", 4},
    };
    size_t n = sizeof cases / sizeof cases[0], off = 0;
    for (size_t i = 0; i < n; i++) {
        zorn_string_push_char(&ctx, &s, cases[i].c, 1);
        CHECK(s.len == off + cases[i].n && !memcmp(s.data + off, cases[i].utf8, cases[i].n));
        CHECK(zorn_string_char_at(&ctx, &s, off, 1) == cases[i].c);
        CHECK(zorn_string_next(&ctx, &s, off, 1) == off + cases[i].n);
        off += cases[i].n;
    }
    CHECK(zorn_string_char_count(&ctx, &s, 1) == n);
    CHECK(zorn_utf8_valid_prefix(NULL, s.data, s.len, 0) == s.len);
    /* Surrogates and values above U+10FFFF trap and leave the string unchanged. */
    uint8_t *data = s.data;
    uint32_t len = s.len, cap = s.cap;
    static const uint32_t bad[] = {0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0x110000, 0x7FFFFFFF, UINT32_MAX};
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; i++) {
        TRAPS(ZORN_TRAP_CAST_RANGE, 21, zorn_string_push_char(&ctx, &s, bad[i], 21));
        CHECK(s.data == data && s.len == len && s.cap == cap);
    }
    reset(&s);
}

static void test_char_traps(void)
{
    static zorn_bytes_t s;
    /* "a" é 🙂 "b": offsets 0, 1, 3, 7; length 8. */
    zorn_string_push_str(&ctx, &s, LIT("a\xC3\xA9\xF0\x9F\x99\x82" "b"), 1);
    size_t walk[8], n = 0;
    for (size_t i = 0; i < s.len; i = zorn_string_next(&ctx, &s, i, 1)) walk[n++] = i;
    CHECK(n == 4 && walk[0] == 0 && walk[1] == 1 && walk[2] == 3 && walk[3] == 7);
    static const size_t inside[] = {2, 4, 5, 6, 8, 9, SIZE_MAX};
    for (size_t i = 0; i < sizeof inside / sizeof inside[0]; i++) {
        TRAPS(ZORN_TRAP_INDEX_OOB, 30, zorn_string_char_at(&ctx, &s, inside[i], 30));
        TRAPS(ZORN_TRAP_INDEX_OOB, 31, zorn_string_next(&ctx, &s, inside[i], 31));
    }
    /* Bytes are indexable anywhere below len. */
    CHECK(zorn_string_byte(&ctx, &s, 2, 1) == 0xA9u && zorn_string_byte(&ctx, &s, 7, 1) == 'b');
    TRAPS(ZORN_TRAP_INDEX_OOB, 32, zorn_string_byte(&ctx, &s, 8, 32));
    CHECK(HOLDS(&s, "a\xC3\xA9\xF0\x9F\x99\x82" "b"));
    reset(&s);
}

static void test_slice(void)
{
    static zorn_bytes_t s, out;
    zorn_string_push_str(&ctx, &s, LIT("a\xC3\xA9\xF0\x9F\x99\x82" "b"), 1);
    zorn_string_slice(&ctx, &s, 1, 7, &out, 1);
    CHECK(HOLDS(&out, "\xC3\xA9\xF0\x9F\x99\x82") && out.data != s.data);
    reset(&out);
    zorn_string_slice(&ctx, &s, 0, 8, &out, 1);
    CHECK(HOLDS(&out, "a\xC3\xA9\xF0\x9F\x99\x82" "b") && zorn_string_eq(&ctx, &out, &s, 1));
    reset(&out);
    zorn_string_slice(&ctx, &s, 8, 8, &out, 1);
    CHECK(out.data == NULL && out.len == 0);
    zorn_string_slice(&ctx, &s, 3, 3, &out, 1);
    CHECK(out.data == NULL && out.len == 0);
    static const size_t bad[][2] = {{2, 7}, {1, 6}, {1, 4}, {3, 1}, {0, 9}, {9, 9}, {4, 4}, {SIZE_MAX, 1}};
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; i++) {
        out = (zorn_bytes_t){.data = (uint8_t *)&out, .len = 5, .cap = 5};
        TRAPS(ZORN_TRAP_INDEX_OOB, 40, zorn_string_slice(&ctx, &s, bad[i][0], bad[i][1], &out, 40));
        CHECK(out.data == NULL && out.len == 0 && out.cap == 0);
    }
    CHECK(zorn_domain_count(dom) == 1);
    reset(&s);
}

static void test_append_and_growth(void)
{
    static zorn_bytes_t s, t;
    /* One large append grows through the schedule 16, 32, 64, 128. */
    char text[100];
    memset(text, 'x', sizeof text);
    grow_calls = 0;
    zorn_string_push_str(&ctx, &s, (zorn_str_t){text, sizeof text}, 1);
    CHECK(s.len == 100 && s.cap == 128 && grow_calls == 4);
    zorn_string_push_str(&ctx, &t, LIT("\xC3\xA9"), 1);
    zorn_string_append(&ctx, &s, &t, 1);
    CHECK(s.len == 102 && !memcmp(s.data + 100, "\xC3\xA9", 2) && HOLDS(&t, "\xC3\xA9"));
    /* Clearing keeps the capacity. */
    zorn_string_clear(&s);
    CHECK(s.len == 0 && s.cap == 128 && s.data != NULL && zorn_string_char_count(&ctx, &s, 1) == 0);
    reset(&s);
    reset(&t);
}

static void test_oom(void)
{
    static zorn_bytes_t s, t, out;
    /* The u32 length limit traps before any growth is attempted. */
    uint8_t dummy[4] = {'a', 'b', 'c', 'd'};
    s = (zorn_bytes_t){.data = dummy, .len = 4, .cap = 4};
    grow_calls = 0;
    TRAPS(ZORN_TRAP_OOM, 50, zorn_string_reserve(&ctx, &s, (size_t)ZORN_BYTES_MAX, 50));
    /* The literal is only described: the length check traps before it is read. */
    static const char *volatile huge = "z";
    TRAPS(ZORN_TRAP_OOM, 51, zorn_string_push_str(&ctx, &s, ((zorn_str_t){huge, (size_t)ZORN_BYTES_MAX}), 51));
    CHECK(grow_calls == 0 && s.data == dummy && s.len == 4 && s.cap == 4);
    s = (zorn_bytes_t){0};
    /* A growth that the domain quota does not admit traps and keeps the contents. */
    zorn_domain_t *saved = dom;
    dom = zorn_domain_create(48);
    zorn_string_push_str(&ctx, &s, LIT("0123456789abcdef0123456789abcdef"), 1);
    CHECK(s.len == 32 && s.cap == 32);
    zorn_string_push_str(&ctx, &t, LIT("\xF0\x9F\x99\x82"), 1);
    TRAPS(ZORN_TRAP_OOM, 52, zorn_string_append(&ctx, &s, &t, 52));
    CHECK(HOLDS(&s, "0123456789abcdef0123456789abcdef") && s.cap == 32);
    TRAPS(ZORN_TRAP_OOM, 53, zorn_string_push_char(&ctx, &s, 0xE9, 53));
    TRAPS(ZORN_TRAP_OOM, 54, zorn_string_push_str(&ctx, &s, LIT("z"), 54));
    zorn_bytes_t bad = {.data = (uint8_t *)"\xFF", .len = 1, .cap = 1};
    TRAPS(ZORN_TRAP_OOM, 55, zorn_string_push_utf8_lossy(&ctx, &s, &bad, 55));
    zorn_bytes_t good = {.data = (uint8_t *)"ok", .len = 2, .cap = 2};
    TRAPS(ZORN_TRAP_OOM, 56, (void)zorn_string_push_utf8(&ctx, &s, &good, 56));
    /* An invalid input is a value, not a trap, even without room. */
    CHECK(!zorn_string_push_utf8(&ctx, &s, &bad, 57));
    TRAPS(ZORN_TRAP_OOM, 58, zorn_string_slice(&ctx, &s, 0, 32, &out, 58));
    TRAPS(ZORN_TRAP_OOM, 59, zorn_string_to_bytes(&ctx, &s, &out, 59));
    CHECK(HOLDS(&s, "0123456789abcdef0123456789abcdef") && s.cap == 32);
    /* With room again the same string grows. */
    CHECK(zorn_domain_set_quota(dom, 0));
    zorn_string_append(&ctx, &s, &t, 1);
    CHECK(HOLDS(&s, "0123456789abcdef0123456789abcdef\xF0\x9F\x99\x82") && s.cap == 64);
    zorn_domain_destroy(dom);
    dom = saved;
    s = t = out = (zorn_bytes_t){0};
}

static void test_to_bytes(void)
{
    static zorn_bytes_t s, b;
    zorn_string_push_str(&ctx, &s, LIT("h\xC3\xA9llo"), 1);
    zorn_string_to_bytes(&ctx, &s, &b, 1);
    CHECK(b.data != s.data && b.len == 6 && !memcmp(b.data, "h\xC3\xA9llo", 6));
    zorn_bytes_destroy_in(dom, &b);
    reset(&s);
}

static void test_eq_cmp(void)
{
    static zorn_bytes_t a, b;
    static const struct { const char *x; size_t xn; const char *y; size_t yn; int32_t cmp; } cases[] = {
        {"abc", 3, "abc", 3, 0}, {"ab", 2, "abc", 3, -1}, {"abd", 3, "abc", 3, 1},
        {"\xC3\xA9", 2, "z", 1, 1}, {"\x7F", 1, "\xC2\x80", 2, -1}, {"a\0", 2, "a", 1, 1},
        {"\xEF\xBF\xBD", 3, "\xF0\x90\x80\x80", 4, -1}, {"", 0, "\0", 1, -1},
        {"abcdefgh", 8, "abcdxfgh", 8, -1}, {"abcde\0xy", 8, "abcde\0xz", 8, -1},
        {"\xC3\xA9\xC3\xA9\xC3\xA9\xC3\xA9", 8, "\xC3\xA9\xC3\xA9\xC3\xA9\xC3\xA9", 8, 0},
        {"\xC3\xA9\xC3\xA9\xC3\xA9\xC3\xA9", 8, "\xC3\xA9\xC3\xA9\xC3\xA9\xC3\xAA", 8, -1},
    };
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        set_raw(&a, cases[i].x, cases[i].xn);
        set_raw(&b, cases[i].y, cases[i].yn);
        CHECK(zorn_string_cmp(&ctx, &a, &b, 1) == cases[i].cmp && zorn_string_cmp(&ctx, &b, &a, 1) == -cases[i].cmp);
        CHECK(zorn_string_eq(&ctx, &a, &b, 1) == (cases[i].cmp == 0) && zorn_string_eq(&ctx, &b, &a, 1) == (cases[i].cmp == 0));
    }
    static const char short_text[] = "ab\0cdefghijklmnop";
    for (size_t n = 0; n <= 17; ++n) {
        set_raw(&a, short_text, n);
        set_raw(&b, short_text, n);
        CHECK(zorn_string_eq(&ctx, &a, &b, 1));
        for (size_t i = 0; i < n; ++i) {
            b.data[i] ^= 1u;
            CHECK(!zorn_string_eq(&ctx, &a, &b, 1));
            b.data[i] ^= 1u;
        }
    }
    reset(&a);
    reset(&b);
}

/* ---- Search -------------------------------------------------------------------------- */

static zorn_bytes_t ts, ps;
static bool find_at(const char *t, size_t tn, const char *p, size_t pn, size_t from, size_t *at)
{
    set_raw(&ts, t, tn);
    set_raw(&ps, p, pn);
    return zorn_string_find(&ctx, &ts, &ps, from, at, 1);
}
#define FIND(t, p, from, at) find_at((t), sizeof(t) - 1, (p), sizeof(p) - 1, (from), (at))

static void test_find_cases(void)
{
    size_t at = 99;
    CHECK(FIND("hello", "", 0, &at) && at == 0);
    CHECK(FIND("hello", "", 5, &at) && at == 5);
    CHECK(!FIND("hello", "", 6, &at));
    CHECK(!FIND("hello", "l", 6, &at));
    CHECK(FIND("hello", "l", 0, &at) && at == 2);
    CHECK(FIND("hello", "l", 3, &at) && at == 3);
    CHECK(!FIND("hello", "l", 4, &at));
    CHECK(FIND("hello", "lo", 0, &at) && at == 3);
    CHECK(FIND("hello", "hello", 0, &at) && at == 0);
    CHECK(!FIND("hello", "hello!", 0, &at));
    CHECK(FIND("hello", "o", 4, &at) && at == 4);
    /* From inside a code point: é occupies bytes 0 and 1. */
    CHECK(FIND("\xC3\xA9" "a\xC3\xA9", "", 1, &at) && at == 2);
    CHECK(FIND("\xC3\xA9" "a\xC3\xA9", "a", 1, &at) && at == 2);
    CHECK(FIND("\xC3\xA9" "a\xC3\xA9", "\xC3\xA9", 1, &at) && at == 3);
    CHECK(!FIND("\xC3\xA9" "a\xC3\xA9", "\xC3\xA9", 4, &at));
    CHECK(FIND("\xF0\x9F\x99\x82", "", 1, &at) && at == 4);
    CHECK(FIND("\xF0\x9F\x99\x82", "", 3, &at) && at == 4);
    /* A continuation shared by different scalars is not a match. */
    CHECK(!FIND("\xE2\x82\xAC", "\xC2\x82", 0, &at));
    /* U+0000 inside the text and the pattern. */
    CHECK(FIND("a\0b\0c", "\0c", 0, &at) && at == 3);
    /* Periodic patterns. */
    CHECK(FIND("abababababc", "ababc", 0, &at) && at == 6);
    CHECK(FIND("aabaabaabaaab", "aabaaab", 0, &at) && at == 6);
    CHECK(FIND("abcabcabd", "abcabd", 0, &at) && at == 3);
    CHECK(FIND("zzzab", "ab", 0, &at) && at == 3);
    CHECK(FIND("baaaab", "aaab", 0, &at) && at == 2);
    reset(&ts);
    reset(&ps);
}

/* Adversarial inputs for naive search: "a…ab" in "a…a" and "a…a" in "a…ab…". */
static void test_find_adversarial(void)
{
    static zorn_bytes_t t, p;
    enum { N = 1 << 16, M = 1 << 12 };
    char *buf = malloc(N);
    CHECK(buf != NULL);
    if (!buf) return;
    memset(buf, 'a', N);
    set_raw(&t, buf, N);
    memset(buf, 'a', M);
    buf[M - 1] = 'b';
    set_raw(&p, buf, M);
    size_t at = 0;
    CHECK(!zorn_string_find(&ctx, &t, &p, 0, &at, 1));
    t.data[N - 1] = 'b';
    CHECK(zorn_string_find(&ctx, &t, &p, 0, &at, 1) && at == N - M);
    /* Pattern "b" followed by a…a; text a…a with b near the end. */
    buf[0] = 'b';
    memset(buf + 1, 'a', M - 1);
    set_raw(&p, buf, M);
    memset(t.data, 'a', N);
    CHECK(!zorn_string_find(&ctx, &t, &p, 0, &at, 1));
    t.data[N - M] = 'b';
    CHECK(zorn_string_find(&ctx, &t, &p, 0, &at, 1) && at == N - M);
    free(buf);
    reset(&t);
    reset(&p);
}

static uint64_t rng = 0x9e3779b97f4a7c15u;
static uint32_t next_rand(void)
{
    rng ^= rng << 13;
    rng ^= rng >> 7;
    rng ^= rng << 17;
    return (uint32_t)(rng >> 32);
}

/* Random well-formed text over a small alphabet of code points. */
static size_t random_text(char *out, size_t chars, const char *const *alphabet, size_t letters)
{
    size_t n = 0;
    for (size_t i = 0; i < chars; i++) {
        const char *c = alphabet[next_rand() % letters];
        size_t w = strlen(c);
        memcpy(out + n, c, w);
        n += w;
    }
    return n;
}

static bool naive_find(const zorn_bytes_t *t, const zorn_bytes_t *p, size_t from, size_t *at)
{
    for (size_t i = from; i <= t->len; i++) {
        if (i < t->len && (t->data[i] & 0xC0u) == 0x80u) continue;
        if (p->len <= t->len - i && (!p->len || !memcmp(t->data + i, p->data, p->len))) {
            *at = i;
            return true;
        }
    }
    return false;
}

static void test_find_random(void)
{
    static const char *const binary[] = {"a", "b"};
    static const char *const ternary[] = {"a", "b", "c"};
    static const char *const mixed[] = {"a", "\xC3\xA9", "\xF0\x9F\x99\x82"};
    static const char *const shared[] = {"\xC3\xA9", "\xC3\xA8", "\xE2\x82\xAC", "a"};
    static const struct { const char *const *alphabet; size_t letters; } sets[] = {
        {binary, 2}, {ternary, 3}, {mixed, 3}, {shared, 4},
    };
    static zorn_bytes_t t, p;
    char tb[64 * 4], pb[12 * 4];
    for (unsigned round = 0; round < 4000; round++) {
        const char *const *alphabet = sets[round % 4].alphabet;
        size_t letters = sets[round % 4].letters;
        size_t tn = random_text(tb, next_rand() % 64, alphabet, letters);
        size_t pn = random_text(pb, next_rand() % 12, alphabet, letters);
        /* Half the time plant the pattern, or a periodic copy of its start. */
        if ((round & 1) && pn <= tn) {
            size_t at = next_rand() % (tn - pn + 1);
            while (at && at < tn && ((uint8_t)tb[at] & 0xC0) == 0x80) --at;
            memcpy(tb + at, pb, pn);
            tn = at + pn + random_text(tb + at + pn, (sizeof tb - at - pn) / 8, alphabet, letters);
        }
        set_raw(&t, tb, tn);
        set_raw(&p, pb, pn);
        for (size_t from = 0; from <= t.len + 1; from++) {
            size_t want = SIZE_MAX, got = SIZE_MAX;
            bool expect = naive_find(&t, &p, from, &want);
            bool ok = zorn_string_find(&ctx, &t, &p, from, &got, 1);
            CHECK(ok == expect && (!ok || got == want));
            if (ok != expect || (ok && got != want)) {
                fprintf(stderr, "find mismatch: round %u from %zu\n", round, from);
                round = 4000;
                break;
            }
        }
    }
    reset(&t);
    reset(&p);
}

/* ---- Validation and conversion of bytes --------------------------------------------- */

static void test_validation(void)
{
    static const struct { const char *bytes; size_t n, prefix; } cases[] = {
        {"", 0, 0}, {"abc", 3, 3}, {"\0", 1, 1},
        {"\xC2\x80", 2, 2}, {"\xDF\xBF", 2, 2}, {"\xE0\xA0\x80", 3, 3}, {"\xED\x9F\xBF", 3, 3},
        {"\xEE\x80\x80", 3, 3}, {"\xEF\xBF\xBF", 3, 3}, {"\xF0\x90\x80\x80", 4, 4},
        {"\xF4\x8F\xBF\xBF", 4, 4}, {"\xF3\xBF\xBF\xBF", 4, 4},
        /* Table 3-7 edges. */
        {"\xC0\x80", 2, 0}, {"\xC1\xBF", 2, 0}, {"\x80", 1, 0}, {"\xBF", 1, 0},
        {"a\xE0\x80\x80", 4, 1}, {"\xE0\x9F\xBF", 3, 0}, {"\xED\xA0\x80", 3, 0}, {"\xED\xBF\xBF", 3, 0},
        {"\xF0\x80\x80\x80", 4, 0}, {"\xF0\x8F\xBF\xBF", 4, 0}, {"\xF4\x90\x80\x80", 4, 0},
        {"\xF5\x80\x80\x80", 4, 0}, {"\xF8", 1, 0}, {"\xFF", 1, 0}, {"\xFE", 1, 0},
        /* Truncated and interrupted sequences. */
        {"\xC3", 1, 0}, {"ab\xE2\x82", 4, 2}, {"\xF0\x9F\x99", 3, 0}, {"\xC3" "a", 2, 0},
        {"\xE2\x82" "a", 3, 0}, {"\xF0\x9F\x99\x82\xF0\x9F\x99", 7, 4}, {"\xC3\xA9\xC3", 3, 2},
    };
    zorn_bytes_t text = {0};
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        const zorn_bytes_t input = {.data = (uint8_t *)cases[i].bytes, .len = cases[i].n, .cap = cases[i].n};
        bool accepted = zorn_string_push_utf8(&ctx, &text, &input, 1);
        bool valid = cases[i].prefix == cases[i].n;
        CHECK(accepted == valid);
        CHECK(holds(&text, cases[i].bytes, valid ? cases[i].n : 0));
        zorn_string_clear(&text);
    }
    reset(&text);
}

static void test_validation_boundaries(void)
{
    uint8_t bytes[4120];
    memset(bytes, 'x', sizeof bytes);
    static const size_t starts[] = {0, 1, 6, 7, 8, 9, 15, 16, 4092, 4093, 4094, 4095, 4096};
    for (size_t offset = 0; offset < 8; ++offset) {
        uint8_t *p = bytes + offset;
        for (size_t j = 0; j < sizeof starts / sizeof starts[0]; ++j) {
            size_t i = starts[j];
            memcpy(p + i, "\xE2\x82\xAC\x80", 4);
            CHECK(zorn_utf8_valid_prefix(NULL, p, i + 2, 0) == i);
            CHECK(zorn_utf8_valid_prefix(NULL, p, i + 3, 0) == i + 3);
            CHECK(zorn_utf8_valid_prefix(NULL, p, i + 16, 0) == i + 3);
            memset(p + i, 'x', 4);
        }
    }
}

static void test_push_utf8(void)
{
    static zorn_bytes_t s, b;
    zorn_string_push_str(&ctx, &s, LIT("x"), 1);
    for (const char *p = "\xC3\xA9\xF0\x9F\x99\x82"; *p; p++) zorn_bytes_push(&ctx, &b, (uint8_t)*p, 1);
    CHECK(zorn_string_push_utf8(&ctx, &s, &b, 1) && HOLDS(&s, "x\xC3\xA9\xF0\x9F\x99\x82"));
    zorn_bytes_push(&ctx, &b, 0xED, 1);
    zorn_bytes_push(&ctx, &b, 0xA0, 1);
    zorn_bytes_push(&ctx, &b, 0x80, 1);
    uint8_t *data = s.data;
    uint32_t cap = s.cap;
    CHECK(!zorn_string_push_utf8(&ctx, &s, &b, 1));
    CHECK(HOLDS(&s, "x\xC3\xA9\xF0\x9F\x99\x82") && s.data == data && s.cap == cap);
    reset(&s);
    zorn_bytes_destroy_in(dom, &b);
}

/* Expected results are those of Rust's String::from_utf8_lossy. */
static void test_lossy(void)
{
#define L(in, out, replaced) {in, sizeof(in) - 1, out, sizeof(out) - 1, replaced}
    static const struct { const char *in; size_t n; const char *out; size_t on, replaced; } cases[] = {
        L("", "", 0),
        L("plain \xC3\xA9", "plain \xC3\xA9", 0),
        L("\xF0\x9F\x99", "\xEF\xBF\xBD", 1),
        L("\xE0\x80\x80", "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD", 3),
        L("\xED\xA0\x80", "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD", 3),
        L("\xF4\x90\x80\x80", "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD", 4),
        L("a\xC3(", "a\xEF\xBF\xBD(", 1),
        L("\xC0\xC1\x80", "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD", 3),
        L("\xF5", "\xEF\xBF\xBD", 1),
        L("\xF1\x80\x80", "\xEF\xBF\xBD", 1),
        L("\xF1\x80\x80\xC0", "\xEF\xBF\xBD\xEF\xBF\xBD", 2),
        L("\xE2\x82" "a", "\xEF\xBF\xBD" "a", 1),
        L("\xEF\xBF\xBD", "\xEF\xBF\xBD", 0),
        /* Unicode §3.9, Table 3-8 style: 61 F1 80 80 E1 80 C2 62 80 63 80 BF 64. */
        L("a\xF1\x80\x80\xE1\x80\xC2" "b\x80" "c\x80\xBF" "d",
          "a\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD" "b\xEF\xBF\xBD" "c\xEF\xBF\xBD\xEF\xBF\xBD" "d", 6),
        L("\0\xFF\0", "\0\xEF\xBF\xBD\0", 1),
    };
#undef L
    static zorn_bytes_t s, b;
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        zorn_string_push_str(&ctx, &s, LIT(">"), 1);
        b.len = 0;
        for (size_t k = 0; k < cases[i].n; k++) zorn_bytes_push(&ctx, &b, (uint8_t)cases[i].in[k], 1);
        size_t replaced = zorn_string_push_utf8_lossy(&ctx, &s, &b, 1);
        size_t on = cases[i].on;
        CHECK(replaced == cases[i].replaced);
        CHECK(s.len == 1 + on && s.data[0] == '>' && !memcmp(s.data + 1, cases[i].out, on));
        CHECK(zorn_utf8_valid_prefix(NULL, s.data, s.len, 0) == s.len);
        if (replaced != cases[i].replaced) fprintf(stderr, "lossy case %zu: %zu\n", i, replaced);
        reset(&s);
    }
    zorn_bytes_destroy_in(dom, &b);
}

/* ---- Reflection ---------------------------------------------------------------------- */

typedef struct { zorn_bytes_t name; uint8_t tail; zorn_seq_t pair; } note_t;
enum { T_U8, T_STRING, T_PAIR, T_NOTE, T_N };
#define FIELD(T, member, index) {#member, index, (uint32_t)offsetof(T, member)}
static const zorn_field_desc_t note_fields[] = {
    FIELD(note_t, name, T_STRING), FIELD(note_t, tail, T_U8), FIELD(note_t, pair, T_PAIR),
};
static const zorn_type_desc_t note_types[T_N] = {
    [T_U8] = {.kind = ZORN_K_U8, .size = 1, .align = 1, .is_copy = 1, .name = "u8", .type_hash = "u"},
    [T_STRING] = {.kind = ZORN_K_STRING, .size = sizeof(zorn_bytes_t), .align = 8, .name = "String",
                  .type_hash = "t"},
    [T_PAIR] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = T_STRING,
                .name = "Seq<String>", .type_hash = "p"},
    [T_NOTE] = {.kind = ZORN_K_STRUCT, .size = sizeof(note_t), .align = 8, .count = 3, .fields = note_fields,
                .name = "Note", .type_hash = "s"},
};

/* name: "a" NUL 🙂 é "b" (5 code points, 9 bytes); pair[1]: "q\"". */
#define NAME "a\0\xF0\x9F\x99\x82\xC3\xA9" "b"
static zorn_bytes_t *pair_items(const note_t *s)
{
    return (zorn_bytes_t *)s->pair.data;
}

static void build_note(note_t *s)
{
    memset(s, 0, sizeof *s);
    zorn_string_push_str(&ctx, &s->name, LIT(NAME), 1);
    s->tail = 7;
    for (size_t i = 0; i < 2; i++) {
        zorn_bytes_t *item = zorn_seq_append_in(dom, &s->pair, sizeof(*item));
        if (!item) abort();
        *item = (zorn_bytes_t){0};
    }
    zorn_string_push_str(&ctx, &pair_items(s)[1], LIT("q\""), 1);
}

static void expect_json(const note_t *s, const zorn_reflect_options_t *opts, const char *expected,
                        bool truncated, size_t total)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    CHECK(zorn_reflect_write(note_types, T_NOTE, s, opts, &j, &page));
    const char *got = zorn_json_data(&j);
    CHECK(got && !strcmp(got, expected));
    if (got && strcmp(got, expected)) fprintf(stderr, "got      %s\nexpected %s\n", got, expected);
    CHECK(page.truncated == truncated && page.has_total && page.total == total);
    zorn_json_destroy(&j);
}

static int visits;
static bool count_strings(const zorn_bytes_t *b, void *user)
{
    (void)b;
    (void)user;
    ++visits;
    return true;
}

static bool keep_strings(const zorn_bytes_t *b, void *user)
{
    zorn_domain_keep_block(user, b->data, true);
    return true;
}

static void test_reflect(void)
{
    zorn_domain_t *saved = dom;
    dom = zorn_domain_create(0);
    static note_t s;
    build_note(&s);
    expect_json(&s, NULL,
        "{\"name\":{\"chars\":5,\"text\":\"a\\u0000\xF0\x9F\x99\x82\xC3\xA9" "b\"},\"tail\":7,"
        "\"pair\":[{\"chars\":0,\"text\":\"\"},{\"chars\":2,\"text\":\"q\\\"\"}]}", false, 5);
    /* The first container takes offset and limit, counted in code points. */
    zorn_reflect_options_t page = ZORN_REFLECT_DEFAULTS;
    page.offset = 2;
    page.limit = 1;
    expect_json(&s, &page,
        "{\"name\":{\"chars\":5,\"text\":\"\xF0\x9F\x99\x82\"},\"tail\":7,"
        "\"pair\":[{\"chars\":0,\"text\":\"\"},{\"chars\":2,\"text\":\"q\\\"\"}]}", true, 5);
    page.offset = 3;
    page.limit = 2;
    expect_json(&s, &page,
        "{\"name\":{\"chars\":5,\"text\":\"\xC3\xA9" "b\"},\"tail\":7,"
        "\"pair\":[{\"chars\":0,\"text\":\"\"},{\"chars\":2,\"text\":\"q\\\"\"}]}", true, 5);
    page.offset = 0;
    page.limit = 3;
    expect_json(&s, &page,
        "{\"name\":{\"chars\":5,\"text\":\"a\\u0000\xF0\x9F\x99\x82\"},\"tail\":7,"
        "\"pair\":[{\"chars\":0,\"text\":\"\"},{\"chars\":2,\"text\":\"q\\\"\"}]}", true, 5);
    page.offset = 9;
    expect_json(&s, &page,
        "{\"name\":{\"chars\":5,\"text\":\"\"},\"tail\":7,"
        "\"pair\":[{\"chars\":0,\"text\":\"\"},{\"chars\":2,\"text\":\"q\\\"\"}]}", true, 5);
    zorn_reflect_options_t shallow = ZORN_REFLECT_DEFAULTS;
    shallow.depth = 1;
    expect_json(&s, &shallow, "{\"name\":null,\"tail\":7,\"pair\":null}", true, 5);
    /* A string at depth zero is null and truncated; the first container still sets total. */
    zorn_json_t j = {0};
    zorn_reflect_page_t pg;
    zorn_reflect_options_t none = ZORN_REFLECT_DEFAULTS;
    none.depth = 0;
    CHECK(zorn_reflect_write(note_types, T_STRING, &s.name, &none, &j, &pg));
    CHECK(zorn_json_data(&j) && !strcmp(zorn_json_data(&j), "null") && pg.truncated && pg.total == 5);
    zorn_json_destroy(&j);

    /* state --path does not descend into a string. */
    uint32_t type;
    const void *ptr;
    zorn_path_error_t pe;
    CHECK(zorn_reflect_resolve(note_types, T_N, T_NOTE, &s, "name", &type, &ptr, &pe) &&
          type == T_STRING && ptr == &s.name);
    CHECK(!zorn_reflect_resolve(note_types, T_N, T_NOTE, &s, "name.len", &type, &ptr, &pe) &&
          !strcmp(pe.reason, "value has no fields"));
    CHECK(!zorn_reflect_resolve(note_types, T_N, T_NOTE, &s, "name[0]", &type, &ptr, &pe) &&
          !strcmp(pe.reason, "value is not indexable"));

    const char *why = NULL;
    /* Validation: the byte-buffer invariants and well-formed UTF-8. */
    CHECK(zorn_reflect_validate(note_types, T_NOTE, &s, &why));
    note_t bad = s;
    zorn_bytes_t bad_items[2];
    memcpy(bad_items, s.pair.data, sizeof bad_items);
    bad.name.len = bad.name.cap + 1;
    CHECK(!zorn_reflect_validate(note_types, T_NOTE, &bad, &why) && !strcmp(why, "byte length exceeds capacity"));
    bad = s;
    bad.pair.data = (uint8_t *)bad_items;
    bad_items[0].cap = 4;
    CHECK(!zorn_reflect_validate(note_types, T_NOTE, &bad, &why) && !strcmp(why, "invalid byte buffer"));
    uint8_t ill[4] = {'o', 'k', 0xED, 0xA0};
    bad_items[0].cap = 0;
    bad_items[1] = (zorn_bytes_t){.data = ill, .len = 4, .cap = 4};
    CHECK(!zorn_reflect_validate(note_types, T_NOTE, &bad, &why) &&
          !strcmp(why, "string is not well-formed UTF-8"));
    bad_items[1].len = 2;
    CHECK(zorn_reflect_validate(note_types, T_NOTE, &bad, &why));
    /* A string cut inside a code point is invalid. */
    bad = s;
    bad.name.len = 4;
    CHECK(!zorn_reflect_validate(note_types, T_NOTE, &bad, &why) &&
          !strcmp(why, "string is not well-formed UTF-8"));

    /* The walk visits strings like byte buffers; reclamation keeps exactly the referenced ones. */
    visits = 0;
    CHECK(zorn_reflect_walk_owned(note_types, T_NOTE, &s, NULL, count_strings, NULL) && visits == 4);
    static zorn_bytes_t orphan;
    zorn_string_push_str(&ctx, &orphan, LIT("zz"), 1);
    size_t before = zorn_domain_count(dom);
    CHECK(before == 4);
    CHECK(zorn_reflect_walk_owned(note_types, T_NOTE, &s, NULL, keep_strings, dom));
    CHECK(zorn_domain_release_unkept(dom) == 1 && zorn_domain_count(dom) == 3);
    orphan = (zorn_bytes_t){0};

    /* A rollback snapshot retains exact text after the live domain changes and is discarded. */
    zorn_domain_t *c = zorn_domain_create(0);
    note_t copy;
    if (!c || !zorn_reflect_clone(note_types, T_NOTE, &s, &copy, c)) abort();
    zorn_string_clear(&s.name);
    zorn_string_push_str(&ctx, &s.name, LIT("changed"), 1);
    zorn_string_clear(&pair_items(&s)[1]);
    zorn_string_push_str(&ctx, &pair_items(&s)[1], LIT("edited"), 1);
    zorn_domain_destroy(dom);
    dom = saved;
    CHECK(HOLDS(&copy.name, NAME) && copy.name.cap == 9 && copy.tail == 7);
    CHECK(copy.pair.len == 2 && copy.pair.cap == 2 && pair_items(&copy)[0].data == NULL);
    CHECK(HOLDS(&pair_items(&copy)[1], "q\""));
    CHECK(zorn_domain_count(c) == 3 && zorn_domain_bytes(c) == sizeof(zorn_bytes_t[2]) + 11);
    CHECK(zorn_reflect_validate(note_types, T_NOTE, &copy, &why));
    zorn_domain_destroy(c);
}

static void test_types(void)
{
    uint32_t index = 99;
    CHECK(zorn_reflect_types_problem(note_types, T_N, &index) == NULL);
    zorn_type_desc_t bad[T_N];
    memcpy(bad, note_types, sizeof bad);
    bad[T_STRING].is_copy = 1;
    const char *why = zorn_reflect_types_problem(bad, T_N, &index);
    CHECK(why && !strcmp(why, "string has an invalid layout") && index == T_STRING);
    memcpy(bad, note_types, sizeof bad);
    bad[T_STRING].size = 8;
    why = zorn_reflect_types_problem(bad, T_N, &index);
    CHECK(why && !strcmp(why, "string has an invalid layout") && index == T_STRING);
    memcpy(bad, note_types, sizeof bad);
    bad[T_STRING].kind = ZORN_K_STRING + 1;
    why = zorn_reflect_types_problem(bad, T_N, &index);
    CHECK(why && !strcmp(why, "unknown type kind") && index == T_STRING);
}

/* ---- ZRSTATE1 ------------------------------------------------------------------------ */

typedef struct { unsigned char *data; size_t len, cap; } buf_t;

static bool buf_sink(void *user, const void *bytes, size_t len)
{
    buf_t *b = user;
    if (b->len + len > b->cap) {
        size_t cap = (b->len + len) * 2;
        unsigned char *p = realloc(b->data, cap);
        if (!p) return false;
        b->data = p;
        b->cap = cap;
    }
    memcpy(b->data + b->len, bytes, len);
    b->len += len;
    return true;
}

typedef struct { const unsigned char *data; size_t len; } mem_t;

static bool mem_read_at(void *user, uint64_t offset, void *out, size_t len)
{
    mem_t *m = user;
    if (offset > m->len || len > m->len - offset) return false;
    memcpy(out, m->data + offset, len);
    return true;
}

static const char target[] = "x86_64-unknown-linux-gnu";
static char hash1[65], hash2[65];

static uint32_t crc32_of(const unsigned char *p, size_t n)
{
    uint32_t crc = 0xffffffffu;
    for (size_t i = 0; i < n; i++) {
        crc ^= p[i];
        for (int k = 0; k < 8; k++) crc = (crc >> 1) ^ (0xedb88320u & (0u - (crc & 1u)));
    }
    return ~crc;
}

static void fix_crc(unsigned char *file, size_t len)
{
    uint32_t crc = crc32_of(file, len - 4);
    for (int i = 0; i < 4; i++) file[len - 4 + (size_t)i] = (unsigned char)(crc >> (8 * i));
}

static bool decode(const unsigned char *file, size_t len, note_t **out, zorn_domain_t **domain,
                   zorn_zornstate_error_t *err)
{
    mem_t m = {file, len};
    zorn_zornstate_reader_t r = {mem_read_at, &m, len};
    zorn_zornstate_anchor_t expect = {target, 1, 1, 7, hash1, hash2};
    void *state = NULL;
    bool ok = zorn_zornstate_decode(&r, &expect, note_types, T_NOTE, NULL, &state, domain, err);
    *out = state;
    return ok;
}

enum { HEADER = 8 + 2 + (sizeof target - 1) + 24 + 128 + 8, PAIR_COUNT = 14, PAIR_QUOTE = 27 };
/* Name (len 9 + bytes); tail; Seq of two strings (len 0 and len 2). */
static const unsigned char payload[] = {
    0x09, 0x00, 0x00, 0x00, 'a', 0x00, 0xF0, 0x9F, 0x99, 0x82, 0xC3, 0xA9, 'b',
    0x07,
    0x02, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00, 'q', '"',
};

static void test_zornstate(void)
{
    memset(hash1, '1', 64);
    memset(hash2, '2', 64);
    static note_t s;
    build_note(&s);
    zorn_zornstate_anchor_t anchor = {target, 1, 1, 7, hash1, hash2};
    buf_t file = {0};
    zorn_zornstate_error_t err = {0};
    uint64_t bytes = 0;
    if (!zorn_zornstate_encode(note_types, T_NOTE, &s, &anchor, buf_sink, &file, &bytes, &err)) abort();
    CHECK(bytes == file.len && file.len == HEADER + sizeof payload + 4);
    CHECK(file.len > HEADER && !memcmp(file.data + HEADER, payload, sizeof payload));

    /* Round trip: exact bytes with capacity len; no allocation for the empty string. */
    note_t *r = NULL;
    zorn_domain_t *rd = NULL;
    CHECK(decode(file.data, file.len, &r, &rd, &err));
    if (r) {
        CHECK(HOLDS(&r->name, NAME) && r->name.cap == 9 && r->tail == 7);
        CHECK(r->pair.len == 2 && r->pair.cap == 2);
        CHECK(pair_items(r)[0].data == NULL && pair_items(r)[0].cap == 0);
        CHECK(HOLDS(&pair_items(r)[1], "q\""));
        CHECK(zorn_domain_count(rd) == 4 && zorn_domain_bytes(rd) == sizeof(note_t) + sizeof(zorn_bytes_t[2]) + 11);
        const char *why = NULL;
        CHECK(zorn_reflect_validate(note_types, T_NOTE, r, &why));
        zorn_domain_destroy(rd);
    }

    /* Ill-formed UTF-8 in a decoded string, with a valid CRC, is an invalid checkpoint. */
    static const struct { size_t at; unsigned char byte; } corrupt[] = {
        {HEADER + 4 + 2, 0x80}, /* the lead byte of U+1F642 becomes a continuation byte */
        {HEADER + 4 + 3, 0x41}, /* U+1F642 is interrupted */
        {HEADER + 4 + 6, 0xA0}, /* U+00E9 becomes two stray continuation bytes */
        {HEADER + 4 + 7, 0xED}, /* U+00E9 is interrupted by the lead of a 3-byte form */
        {HEADER + 4 + 7, 0xC0}, /* an overlong lead */
        {HEADER + PAIR_QUOTE, 0xFF},    /* the quote in pair[1] */
    };
    unsigned char *bad = malloc(file.len);
    for (size_t i = 0; bad && i < sizeof corrupt / sizeof corrupt[0]; i++) {
        memcpy(bad, file.data, file.len);
        bad[corrupt[i].at] = corrupt[i].byte;
        fix_crc(bad, file.len);
        bool ok = decode(bad, file.len, &r, &rd, &err);
        CHECK(!ok && !strcmp(err.code, "E_CHECKPOINT_INVALID") &&
              !strcmp(err.reason, "string is not well-formed UTF-8"));
        CHECK(r == NULL && rd == NULL);
    }
    if (!bad) abort();
    memcpy(bad, file.data, file.len);
    bad[HEADER + PAIR_COUNT] = 3;
    fix_crc(bad, file.len);
    CHECK(!decode(bad, file.len, &r, &rd, &err) && !strcmp(err.code, "E_CHECKPOINT_INVALID") &&
          !strcmp(err.reason, "sequence length exceeds the payload"));
    CHECK(r == NULL && rd == NULL);
    free(bad);

    /* An invalid string is refused by the encoder. */
    note_t invalid = s;
    zorn_bytes_t invalid_pair[2] = {pair_items(&s)[0], pair_items(&s)[1]};
    invalid.pair.data = (uint8_t *)invalid_pair;
    uint8_t ill[1] = {0xC0};
    invalid_pair[0] = (zorn_bytes_t){.data = ill, .len = 1, .cap = 1};
    buf_t none = {0};
    CHECK(!zorn_zornstate_encode(note_types, T_NOTE, &invalid, &anchor, buf_sink, &none, NULL, &err));
    CHECK(!strcmp(err.code, "E_STATE_INVALID") && !strcmp(err.reason, "string is not well-formed UTF-8"));
    free(none.data);
    free(file.data);
    reset(&s.name);
    reset(&pair_items(&s)[1]);
    reset(&s.pair);
}

static void test_interrupt(void)
{
    enum { N = 8192 };
    static char text[N];
    static zorn_bytes_t dst, input, pattern, short_input;
    static size_t match;
    memset(text, 'x', sizeof text);
    set_raw(&input, text, sizeof text);
    zorn_string_push_str(&ctx, &pattern, LIT("a"), 1);
    set_raw(&short_input, "abcdefgh", 8);

    interrupt_after(1);
    CHECK(!zorn_string_eq(&ctx, &short_input, &pattern, 86));
    TRAPS(ZORN_TRAP_INTERRUPT, 86, (void)zorn_string_eq(&ctx, &short_input, &short_input, 86));
    reset(&short_input);

    interrupt_after(1);
    TRAPS(ZORN_TRAP_INTERRUPT, 84, (void)zorn_string_eq(&ctx, &pattern, &pattern, 84));
    interrupt_after(2);
    TRAPS(ZORN_TRAP_INTERRUPT, 85, (void)zorn_string_eq(&ctx, &input, &input, 85));

    interrupt_after(2);
    TRAPS(ZORN_TRAP_INTERRUPT, 79, (void)zorn_utf8_valid_prefix(&ctx, input.data, input.len, 79));

    /* The tiny pattern finishes preprocessing; interrupt the long candidate scan. */
    match = SIZE_MAX;
    interrupt_after(2);
    TRAPS(ZORN_TRAP_INTERRUPT, 80, (void)zorn_string_find(&ctx, &input, &pattern, 0, &match, 80));
    CHECK(match == SIZE_MAX);
    CHECK(!zorn_string_find(&ctx, &input, &pattern, 0, &match, 1));

    /* Also interrupt the long inner comparison when the candidate matches. */
    interrupt_after(6);
    TRAPS(ZORN_TRAP_INTERRUPT, 81, (void)zorn_string_find(&ctx, &input, &input, 0, &match, 81));
    CHECK(match == SIZE_MAX);
    CHECK(zorn_string_find(&ctx, &input, &input, 0, &match, 1) && match == 0);

    if (!zorn_bytes_reserve_exact_in(dom, &dst, N + 16)) abort();
    zorn_string_push_str(&ctx, &dst, LIT("old\0\xC3\xA9"), 1);
    interrupt_after(2); /* No allocation needed; the first copy chunk may have run. */
    TRAPS(ZORN_TRAP_INTERRUPT, 82, zorn_string_append(&ctx, &dst, &input, 82));
    CHECK(HOLDS(&dst, "old\0\xC3\xA9"));
    zorn_string_append(&ctx, &dst, &input, 1);
    CHECK(dst.len == N + 6 && !memcmp(dst.data + 6, text, N));

    zorn_string_clear(&dst);
    zorn_string_push_str(&ctx, &dst, LIT("old\0\xC3\xA9"), 1);
    input.data[0] = 0xFF;
    interrupt_after(5); /* The second output chunk, after three sizing polls. */
    TRAPS(ZORN_TRAP_INTERRUPT, 83, (void)zorn_string_push_utf8_lossy(&ctx, &dst, &input, 83));
    CHECK(HOLDS(&dst, "old\0\xC3\xA9"));
    CHECK(zorn_string_push_utf8_lossy(&ctx, &dst, &input, 1) == 1);
    CHECK(dst.len == N + 8 && !memcmp(dst.data + 6, "\xEF\xBF\xBD", 3));
    CHECK(!memcmp(dst.data + 9, text + 1, N - 1));
    reset(&dst);
    reset(&pattern);
    reset(&input);
}

int main(void)
{
    dom = zorn_domain_create(0);
    test_program();
    test_empty();
    test_nul();
    test_push_char();
    test_char_traps();
    test_slice();
    test_append_and_growth();
    test_oom();
    test_to_bytes();
    test_eq_cmp();
    test_find_cases();
    test_find_adversarial();
    test_find_random();
    test_interrupt();
    test_validation();
    test_validation_boundaries();
    test_push_utf8();
    test_lossy();
    test_reflect();
    test_types();
    test_zornstate();
    CHECK(zorn_domain_count(dom) == 0);
    zorn_domain_destroy(dom);
    if (failures) fprintf(stderr, "test_string: %d failures\n", failures);
    return failures != 0;
}
