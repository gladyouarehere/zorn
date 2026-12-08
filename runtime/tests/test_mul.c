#define _XOPEN_SOURCE 700
/* Checked multiplication (tk-c3bac3): the constant-operand overflow test of zorn_rt.h
 * must trap exactly when the mathematical product does not fit the type. The reference is
 * computed independently in wider arithmetic (8 to 32 bits) or by an exact 128-bit product
 * built from 32-bit halves (64 bits); none of it uses the header. */
#include "zorn_rt.h"
#include <assert.h>
#include <setjmp.h>
#include <stdio.h>

static jmp_buf guard;
static uint32_t trapped, at_site;
enum { SITE = 41 };

static void trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site) {
    (void)ctx;
    trapped = code;
    at_site = site;
    longjmp(guard, 1);
}

static void poll(zorn_ctx_t *ctx, uint32_t site) { (void)ctx; (void)site; }

static const zorn_host_api_t api = {
    .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t),
    .trap = trap, .safepoint = poll,
};
static zorn_ctx_t ctx = { .api = &api };

/* try_<fn>_<tag>(a, b, &out) returns true and stores the product if the call did not trap,
 * false if it raised TRAP_INT_OVERFLOW at SITE. Any other trap fails. The jump buffer is set
 * in this small frame, so no caller variable lives across setjmp. */
#define DEF_TRY(FN, TAG, T) \
    static bool try_##FN##_##TAG(T a, T b, T *out) { \
        trapped = at_site = 0; \
        if (setjmp(guard) == 0) { *out = zorn_##FN##_##TAG(&ctx, a, b, SITE); return true; } \
        assert(trapped == ZORN_TRAP_INT_OVERFLOW && at_site == SITE); \
        return false; \
    }
#define DEF_TRIES(TAG, T) DEF_TRY(mul, TAG, T) DEF_TRY(mul_by_constant, TAG, T)
DEF_TRIES(i8, int8_t) DEF_TRIES(i16, int16_t) DEF_TRIES(i32, int32_t) DEF_TRIES(i64, int64_t)
DEF_TRIES(u8, uint8_t) DEF_TRIES(u16, uint16_t) DEF_TRIES(u32, uint32_t) DEF_TRIES(u64, uint64_t)
DEF_TRIES(usize, size_t)

/* Literal operands, as generated code writes them: at -O2 the call takes the constant path. */
#define DEF_TRY_LITERAL(NAME, TAG, T, LIT) \
    static bool NAME(T a, bool literal_first) { \
        trapped = at_site = 0; \
        if (setjmp(guard) == 0) { \
            T r = literal_first ? zorn_mul_##TAG(&ctx, LIT, a, SITE) : zorn_mul_##TAG(&ctx, a, LIT, SITE); \
            (void)r; \
            return true; \
        } \
        assert(trapped == ZORN_TRAP_INT_OVERFLOW && at_site == SITE); \
        return false; \
    }

/* Exact product of two u64 as (hi, lo). */
static void mul_u128(uint64_t a, uint64_t b, uint64_t *hi, uint64_t *lo) {
    uint64_t zorn = a & 0xffffffffu, ah = a >> 32, bl = b & 0xffffffffu, bh = b >> 32;
    uint64_t ll = zorn * bl, lh = zorn * bh, hl = ah * bl, hh = ah * bh;
    uint64_t mid = (ll >> 32) + (lh & 0xffffffffu) + (hl & 0xffffffffu);
    *lo = (ll & 0xffffffffu) | (mid << 32);
    *hi = hh + (lh >> 32) + (hl >> 32) + (mid >> 32);
}

static bool fits_u64(uint64_t a, uint64_t b, uint64_t *p) {
    uint64_t hi;
    mul_u128(a, b, &hi, p);
    return hi == 0;
}

static uint64_t mag(int64_t x) { return x < 0 ? (uint64_t)0 - (uint64_t)x : (uint64_t)x; }

static bool fits_i64(int64_t a, int64_t b, int64_t *p) {
    uint64_t m;
    if (!fits_u64(mag(a), mag(b), &m)) return false;
    bool neg = (a < 0) != (b < 0) && a != 0 && b != 0;
    if (!neg) { if (m > (uint64_t)INT64_MAX) return false; *p = (int64_t)m; return true; }
    if (m > (uint64_t)INT64_MAX + 1) return false;
    *p = m == (uint64_t)INT64_MAX + 1 ? INT64_MIN : -(int64_t)m;
    return true;
}

static uint64_t rng = 0x9e3779b97f4a7c15u;
static uint64_t next(void) {
    rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
    return rng;
}

/* Every pair of 8-bit operands, through both the constant-operand test and the general path. */
#define EXHAUSTIVE_8(TAG, T, W, LO, HI) do { \
    for (W a = LO; a <= HI; ++a) for (W b = LO; b <= HI; ++b) { \
        W exact = a * b; bool fit = exact >= LO && exact <= HI, ok; T r = 0; \
        ok = try_mul_by_constant_##TAG((T)a, (T)b, &r); \
        assert(ok == fit && (!ok || r == (T)exact)); \
        ok = try_mul_##TAG((T)a, (T)b, &r); \
        assert(ok == fit && (!ok || r == (T)exact)); \
    } \
} while (0)

/* 16 and 32 bits: every a against boundary and random b (16 bits), boundary x boundary and
 * random pairs (32 bits). */
#define CHECK_PAIR(TAG, T, W, FIT, a, b) do { \
    W exact = (W)(a) * (W)(b); bool fit = (FIT), ok; T r = 0; \
    ok = try_mul_by_constant_##TAG((T)(a), (T)(b), &r); \
    assert(ok == fit && (!ok || r == (T)exact)); \
    ok = try_mul_by_constant_##TAG((T)(b), (T)(a), &r); \
    assert(ok == fit && (!ok || r == (T)exact)); \
    ok = try_mul_##TAG((T)(a), (T)(b), &r); \
    assert(ok == fit && (!ok || r == (T)exact)); \
} while (0)

static const int64_t edges_i[] = {
    0, 1, -1, 2, -2, 3, -3, 7, -7, 255, -256, 32767, -32768, 32768, 65535, 65536, -65536,
    46340, -46340, 46341, -46341, 2147483647, -2147483647 - 1, 3037000499, -3037000499,
    3037000500, -3037000500, 4294967295, 4294967296, INT64_MAX, INT64_MIN, INT64_MAX / 2,
    INT64_MIN / 2, INT64_MAX / 3, INT64_MIN / 3, 2654435761, -2654435761,
};

static void sixteen_and_thirty_two(void) {
    for (size_t j = 0; j < sizeof edges_i / sizeof edges_i[0]; ++j) {
        int64_t e = edges_i[j];
        for (int64_t a = INT16_MIN; a <= INT16_MAX; ++a)
            if (e >= INT16_MIN && e <= INT16_MAX) CHECK_PAIR(i16, int16_t, int64_t, exact >= INT16_MIN && exact <= INT16_MAX, a, e);
        for (int64_t a = 0; a <= UINT16_MAX; ++a)
            if (e >= 0 && e <= UINT16_MAX) CHECK_PAIR(u16, uint16_t, int64_t, exact <= UINT16_MAX, a, e);
        for (size_t k = 0; k < sizeof edges_i / sizeof edges_i[0]; ++k) {
            int64_t f = edges_i[k];
            if (e >= INT32_MIN && e <= INT32_MAX && f >= INT32_MIN && f <= INT32_MAX)
                CHECK_PAIR(i32, int32_t, int64_t, exact >= INT32_MIN && exact <= INT32_MAX, e, f);
            if (e >= 0 && e <= UINT32_MAX && f >= 0 && f <= UINT32_MAX)
                CHECK_PAIR(u32, uint32_t, uint64_t, exact <= UINT32_MAX, e, f);
        }
    }
    for (int i = 0; i < 1000000; ++i) {
        uint64_t x = next(), y = next();
        int shift = (int)(y & 31);
        int64_t a = (int32_t)(uint32_t)x >> (x >> 59), b = (int32_t)(uint32_t)(y >> 32) >> shift;
        CHECK_PAIR(i32, int32_t, int64_t, exact >= INT32_MIN && exact <= INT32_MAX, a, b);
        CHECK_PAIR(u32, uint32_t, uint64_t, exact <= UINT32_MAX, (uint32_t)x >> (x >> 59), (uint32_t)(y >> 32) >> shift);
        CHECK_PAIR(i16, int16_t, int64_t, exact >= INT16_MIN && exact <= INT16_MAX, (int16_t)x, (int16_t)y);
    }
}

static void sixty_four(void) {
    size_t n = sizeof edges_i / sizeof edges_i[0];
    for (int i = 0; i < 2000000 + (int)(n * n); ++i) {
        int64_t a, b;
        if (i < (int)(n * n)) { a = edges_i[(size_t)i / n]; b = edges_i[(size_t)i % n]; }
        else {
            uint64_t x = next(), y = next();
            a = (int64_t)(x >> (x & 63)); b = (int64_t)(y >> (y & 63));
            if (x & 64) a = -a - (int64_t)((x >> 7) & 1);
            if (y & 64) b = -b - (int64_t)((y >> 7) & 1);
        }
        int64_t p = 0, r = 0; bool fit = fits_i64(a, b, &p), ok;
        ok = try_mul_by_constant_i64(a, b, &r);
        assert(ok == fit && (!ok || r == p));
        ok = try_mul_by_constant_i64(b, a, &r);
        assert(ok == fit && (!ok || r == p));
        ok = try_mul_i64(a, b, &r);
        assert(ok == fit && (!ok || r == p));
        uint64_t ua = (uint64_t)a, ub = (uint64_t)b, up = 0, ur = 0; size_t sr = 0;
        fit = fits_u64(ua, ub, &up);
        ok = try_mul_by_constant_u64(ua, ub, &ur);
        assert(ok == fit && (!ok || ur == up));
        ok = try_mul_by_constant_usize((size_t)ub, (size_t)ua, &sr);
        assert(ok == fit && (!ok || sr == up));
        ok = try_mul_u64(ua, ub, &ur);
        assert(ok == fit && (!ok || ur == up));
        ok = try_mul_usize((size_t)ua, (size_t)ub, &sr);
        assert(ok == fit && (!ok || sr == up));
    }
}

DEF_TRY_LITERAL(lit_u64_golden, u64, uint64_t, UINT64_C(2654435761))
DEF_TRY_LITERAL(lit_u64_zero, u64, uint64_t, UINT64_C(0))
DEF_TRY_LITERAL(lit_u64_two, u64, uint64_t, UINT64_C(2))
DEF_TRY_LITERAL(lit_i64_minus_one, i64, int64_t, INT64_C(-1))
DEF_TRY_LITERAL(lit_i64_two, i64, int64_t, INT64_C(2))
DEF_TRY_LITERAL(lit_i64_minus_two, i64, int64_t, INT64_C(-2))
DEF_TRY_LITERAL(lit_i64_minus_three, i64, int64_t, INT64_C(-3))
DEF_TRY_LITERAL(lit_i32_minus_two, i32, int32_t, -2)
DEF_TRY_LITERAL(lit_u8_five, u8, uint8_t, (uint8_t)5)
DEF_TRY_LITERAL(lit_i8_two, i8, int8_t, (int8_t)2)
DEF_TRY_LITERAL(lit_i8_minus_one, i8, int8_t, (int8_t)-1)

#define LITERAL(NAME, a, fit) do { assert(NAME((a), false) == (fit)); assert(NAME((a), true) == (fit)); } while (0)

static void literals(void) {
    /* UINT64_MAX / 2654435761 == 6949403087 */
    LITERAL(lit_u64_golden, UINT64_C(6949403087), true);
    LITERAL(lit_u64_golden, UINT64_C(6949403088), false);
    LITERAL(lit_u64_zero, UINT64_MAX, true);
    LITERAL(lit_u64_two, UINT64_MAX / 2, true);
    LITERAL(lit_u64_two, UINT64_MAX / 2 + 1, false);
    LITERAL(lit_i64_minus_one, INT64_MIN, false);
    LITERAL(lit_i64_minus_one, -INT64_MAX, true);
    LITERAL(lit_i64_two, INT64_MIN / 2, true);
    LITERAL(lit_i64_two, INT64_MIN / 2 - 1, false);
    LITERAL(lit_i64_two, INT64_MAX / 2, true);
    LITERAL(lit_i64_two, INT64_MAX / 2 + 1, false);
    LITERAL(lit_i64_minus_two, INT64_MIN / -2, true);
    LITERAL(lit_i64_minus_two, INT64_MIN / -2 + 1, false);
    LITERAL(lit_i64_minus_two, INT64_MIN / 2, false);
    LITERAL(lit_i64_minus_two, INT64_MIN / 2 + 1, true);
    LITERAL(lit_i64_minus_three, INT64_MAX / -3, true);
    LITERAL(lit_i64_minus_three, INT64_MAX / -3 - 1, false);
    LITERAL(lit_i64_minus_three, INT64_MIN / -3, true);
    LITERAL(lit_i64_minus_three, INT64_MIN / -3 + 1, false);
    LITERAL(lit_i32_minus_two, -1073741824, false);
    LITERAL(lit_i32_minus_two, -1073741823, true);
    LITERAL(lit_i32_minus_two, 1073741824, true);
    LITERAL(lit_i32_minus_two, 1073741825, false);
    LITERAL(lit_i32_minus_two, -1073741825, false);
    LITERAL(lit_u8_five, 51, true);
    LITERAL(lit_u8_five, 52, false);
    LITERAL(lit_i8_two, -64, true);
    LITERAL(lit_i8_two, -65, false);
    LITERAL(lit_i8_two, 63, true);
    LITERAL(lit_i8_two, 64, false);
    LITERAL(lit_i8_minus_one, -128, false);
    LITERAL(lit_i8_minus_one, 127, true);
}

int main(void) {
    EXHAUSTIVE_8(i8, int8_t, int32_t, INT8_MIN, INT8_MAX);
    EXHAUSTIVE_8(u8, uint8_t, int32_t, 0, UINT8_MAX);
    sixteen_and_thirty_two();
    sixty_four();
    literals();
    puts("mul: constant-operand overflow tests ok");
    return 0;
}
