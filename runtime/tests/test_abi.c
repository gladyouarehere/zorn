#define _XOPEN_SOURCE 700
#include "zorn_rt.h"
#include "zorn_host_base.h"
#include <assert.h>
#include <math.h>
#include <setjmp.h>
#include <string.h>

static jmp_buf guard;
static uint32_t trapped, at_site, polls;
enum { SITE = 23 };

static void trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site) {
    (void)ctx;
    trapped = code;
    at_site = site;
    longjmp(guard, 1);
}

static void poll(zorn_ctx_t *ctx, uint32_t site) {
    assert(site == SITE);
    ++polls;
    atomic_store(&ctx->poll, 0);
}

static const zorn_host_api_t api = {
    .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t),
    .trap = trap, .safepoint = poll,
};
static zorn_ctx_t ctx = { .api = &api };

#define EXPECT_TRAP(code, expr) do { \
    trapped = at_site = 0; \
    if (setjmp(guard) == 0) { (void)(expr); assert(!"expected " #code); } \
    assert(trapped == ZORN_TRAP_##code && at_site == SITE); \
} while (0)

static void seq_abi(void)
{
    const zorn_host_api_t legacy = {.abi_version = ZORN_RT_ABI_VERSION,
                                  .api_size = offsetof(zorn_host_api_t, seq_append), .trap = trap};
    zorn_ctx_t old = {.api = &legacy};
    uint64_t value = 0;
    zorn_seq_t s = {.data = (uint8_t *)&value, .cap = 1};
    *(uint64_t *)zorn_seq_append(&old, &s, sizeof(value), SITE) = 42;
    assert(*(const uint64_t *)zorn_seq_at(&old, &s, 0, sizeof(value), SITE) == 42 && value == 42);
    EXPECT_TRAP(INDEX_OOB, zorn_seq_at(&old, &s, 1, sizeof(value), SITE));
    EXPECT_TRAP(INVALID_STATE, zorn_seq_append(&old, &s, sizeof(value), SITE));
    uint64_t out = 0;
    EXPECT_TRAP(INVALID_STATE, zorn_seq_remove(&old, &s, 0, sizeof(value), &out, SITE));
    assert(s.len == 1 && value == 42 && out == 0);
}

#define COMMON(T, LO, HI, BITS) do { \
    assert(zorn_add_##T(&ctx, HI, 0, SITE) == HI); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_add_##T(&ctx, HI, 1, SITE)); \
    assert(zorn_sub_##T(&ctx, LO, 0, SITE) == LO); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_##T(&ctx, LO, 1, SITE)); \
    assert(zorn_mul_##T(&ctx, HI, 1, SITE) == HI); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_##T(&ctx, HI, HI, SITE)); \
    EXPECT_TRAP(DIV_ZERO, zorn_div_##T(&ctx, HI, 0, SITE)); \
    EXPECT_TRAP(DIV_ZERO, zorn_rem_##T(&ctx, HI, 0, SITE)); \
    assert(zorn_div_##T(&ctx, 7, 3, SITE) == 2); \
    assert(zorn_rem_##T(&ctx, 7, 3, SITE) == 1); \
    EXPECT_TRAP(SHIFT_RANGE, zorn_shr_##T(&ctx, 1, BITS, SITE)); \
    EXPECT_TRAP(SHIFT_RANGE, zorn_shl_##T(&ctx, 1, BITS, SITE)); \
    assert(zorn_wrapping_add_##T(HI, 1) == LO); \
    assert(zorn_wrapping_sub_##T(LO, 1) == HI); \
    assert(zorn_wrapping_mul_##T(HI, HI) == 1); \
    assert(zorn_and_##T(5, 6) == 4 && zorn_or_##T(5, 6) == 7 && zorn_xor_##T(5, 6) == 3); \
    assert(zorn_cast_u64_to_##T(&ctx, HI, SITE) == HI); \
    assert(zorn_cast_i64_to_##T(&ctx, LO, SITE) == LO); \
    /* Both infinities and all NaNs must fail before any C float-to-int cast. */ \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f64_to_##T(&ctx, NAN, SITE)); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f32_to_##T(&ctx, INFINITY, SITE)); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f64_to_##T(&ctx, -INFINITY, SITE)); \
} while (0)

#define SIGNED(T, LO, HI, BITS, POWER, BELOW) do { \
    COMMON(T, LO, HI, BITS); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_add_##T(&ctx, LO, -1, SITE)); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_##T(&ctx, HI, -1, SITE)); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_##T(&ctx, LO, -1, SITE)); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_div_##T(&ctx, LO, -1, SITE)); \
    EXPECT_TRAP(INT_OVERFLOW, zorn_neg_##T(&ctx, LO, SITE)); \
    assert(zorn_neg_##T(&ctx, HI, SITE) == -HI); \
    assert(zorn_rem_##T(&ctx, LO, -1, SITE) == 0); \
    assert(zorn_rem_##T(&ctx, -7, 3, SITE) == -1); \
    assert(zorn_shl_##T(&ctx, 1, BITS-1, SITE) == LO); \
    assert(zorn_shr_##T(&ctx, LO, BITS-1, SITE) == -1); \
    assert(zorn_not_##T(0) == -1 && zorn_and_##T(-1, 5) == 5); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u64_to_##T(&ctx, (uint64_t)(HI)+1, SITE)); \
    assert(zorn_trunc_u64_to_##T(UINT64_MAX) == -1); \
    assert(zorn_trunc_i64_to_##T(-2) == -2); \
    assert(zorn_cast_f64_to_##T(&ctx, -(POWER), SITE) == LO); \
    assert(zorn_cast_f32_to_##T(&ctx, -(POWER), SITE) == LO); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f64_to_##T(&ctx, BELOW, SITE)); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f32_to_##T(&ctx, POWER, SITE)); \
} while (0)

#define UNSIGNED(T, HI, BITS, POWER) do { \
    COMMON(T, 0, HI, BITS); \
    assert(zorn_shl_##T(&ctx, HI, BITS-1, SITE) == (UINT64_C(1) << (BITS-1))); \
    assert(zorn_shr_##T(&ctx, HI, BITS-1, SITE) == 1); \
    assert(zorn_not_##T(0) == HI); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_i64_to_##T(&ctx, -1, SITE)); \
    assert(zorn_trunc_i64_to_##T(-1) == HI); \
    assert(zorn_trunc_u64_to_##T(UINT64_MAX) == HI); \
    assert(zorn_cast_f64_to_##T(&ctx, -0.75, SITE) == 0); \
    assert(zorn_cast_f32_to_##T(&ctx, 1.75f, SITE) == 1); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f32_to_##T(&ctx, -1.0f, SITE)); \
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f64_to_##T(&ctx, POWER, SITE)); \
} while (0)

static void numbers(void) {
    SIGNED(i8, INT8_MIN, INT8_MAX, 8, 0x1p7, -129.0);
    SIGNED(i16, INT16_MIN, INT16_MAX, 16, 0x1p15, -32769.0);
    SIGNED(i32, INT32_MIN, INT32_MAX, 32, 0x1p31, -2147483649.0);
    SIGNED(i64, INT64_MIN, INT64_MAX, 64, 0x1p63, -0x1.0000000000001p63);
    UNSIGNED(u8, UINT8_MAX, 8, 0x1p8);
    UNSIGNED(u16, UINT16_MAX, 16, 0x1p16);
    UNSIGNED(u32, UINT32_MAX, 32, 0x1p32);
    UNSIGNED(u64, UINT64_MAX, 64, 0x1p64);
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u64_to_u8(&ctx, 256, SITE));
    EXPECT_TRAP(CAST_RANGE, zorn_cast_i64_to_i32(&ctx, INT64_MIN, SITE));
    assert(zorn_cast_f64_to_i8(&ctx, -128.75, SITE) == -128);
    assert(zorn_cast_f64_to_i32(&ctx, 2147483647.0, SITE) == INT32_MAX);
    EXPECT_TRAP(CAST_RANGE, zorn_cast_f64_to_i32(&ctx, 2147483648.0, SITE));
    assert(zorn_cast_f64_to_u64(&ctx, 0x1.fffffffffffffp63, SITE) == UINT64_MAX-2047);
    assert(zorn_trunc_i64_to_i8(-129) == 127 && zorn_trunc_u64_to_i8(255) == -1);
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u32_to_enum(&ctx, 3, 3, SITE));
    assert(zorn_cast_u32_to_enum(&ctx, 2, 3, SITE) == 2);
    UNSIGNED(usize, SIZE_MAX, 64, 0x1p64);
    assert(zorn_cast_i64_to_f32(INT64_MIN) == -0x1p63f);
    assert(zorn_cast_u64_to_f64(UINT64_MAX) == 0x1p64);
    assert(zorn_cast_f64_to_f32(1.5) == 1.5f && zorn_cast_f32_to_f64(-1.5f) == -1.5);
    assert(zorn_cast_bool_to_u8(true) == 1 && zorn_cast_bool_to_i64(false) == 0);
    assert(zorn_cast_enum_to_u32(2) == 2);
}

/* DESIGN.md 7.1: trap codes numbered from 1 in the 4.8 order, signal base 100. */
static void abi_trap_constants(void) {
    static const struct { uint32_t code, number; const char *name; } table[] = {
        {ZORN_TRAP_INT_OVERFLOW, 1, "TRAP_INT_OVERFLOW"},
        {ZORN_TRAP_DIV_ZERO, 2, "TRAP_DIV_ZERO"},
        {ZORN_TRAP_SHIFT_RANGE, 3, "TRAP_SHIFT_RANGE"},
        {ZORN_TRAP_CAST_RANGE, 4, "TRAP_CAST_RANGE"},
        {ZORN_TRAP_INDEX_OOB, 5, "TRAP_INDEX_OOB"},
        {ZORN_TRAP_STALE_HANDLE, 6, "TRAP_STALE_HANDLE"},
        {ZORN_TRAP_UNWRAP_NONE, 7, "TRAP_UNWRAP_NONE"},
        {ZORN_TRAP_ASSERT, 8, "TRAP_ASSERT"},
        {ZORN_TRAP_OOM, 9, "TRAP_OOM"},
        {ZORN_TRAP_STACK_OVERFLOW, 10, "TRAP_STACK_OVERFLOW"},
        {ZORN_TRAP_DEADLINE, 11, "TRAP_DEADLINE"},
        {ZORN_TRAP_INTERRUPT, 12, "TRAP_INTERRUPT"},
        {ZORN_TRAP_INVALID_STATE, 13, "TRAP_INVALID_STATE"},
    };
    _Static_assert(sizeof table / sizeof table[0] == 13, "thirteen trap codes");
    for (size_t i = 0; i < sizeof table / sizeof table[0]; ++i) {
        assert(table[i].code == table[i].number && table[i].number == i + 1);
        assert(strcmp(zorn_trap_name(table[i].code), table[i].name) == 0);
    }
    _Static_assert(ZORN_TRAP_SIGNAL_BASE == 100, "signal base");
    assert(ZORN_TRAP_SIGNAL_BASE == UINT32_C(100));
    assert(strcmp(zorn_trap_name(0), "TRAP_UNKNOWN") == 0);
    assert(strcmp(zorn_trap_name(14), "TRAP_UNKNOWN") == 0);
    assert(strcmp(zorn_trap_name(ZORN_TRAP_SIGNAL_BASE + 11), "TRAP_SIGNAL") == 0);
    assert(ZORN_RT_ABI_VERSION == 1u);
}

/* Literal ABI 1 layouts, independent of the header's own _Static_asserts. */
static void abi_struct_layouts(void) {
    assert(sizeof(zorn_handle_t) == 8 && _Alignof(zorn_handle_t) == 4);
    assert(offsetof(zorn_handle_t, index) == 0 && offsetof(zorn_handle_t, gen) == 4);
    assert(sizeof(zorn_arena_t) == 40 && _Alignof(zorn_arena_t) == 8);
    assert(offsetof(zorn_arena_t, slots) == 0 && offsetof(zorn_arena_t, gens) == 8);
    assert(offsetof(zorn_arena_t, cap) == 16 && offsetof(zorn_arena_t, high) == 20);
    assert(offsetof(zorn_arena_t, len) == 24 && offsetof(zorn_arena_t, free_head) == 28);
    assert(offsetof(zorn_arena_t, stride) == 32 && offsetof(zorn_arena_t, align) == 36);
    assert(sizeof(zorn_str_t) == 16 && _Alignof(zorn_str_t) == 8);
    assert(offsetof(zorn_str_t, ptr) == 0 && offsetof(zorn_str_t, len) == 8);
    assert(sizeof(zorn_ctx_t) == 40 && _Alignof(zorn_ctx_t) == 8);
    assert(offsetof(zorn_ctx_t, api) == 0 && offsetof(zorn_ctx_t, poll) == 8);
    assert(offsetof(zorn_ctx_t, reserved) == 12 && offsetof(zorn_ctx_t, stack_limit) == 16);
    assert(offsetof(zorn_ctx_t, imports) == 24 && offsetof(zorn_ctx_t, host) == 32);
}

/* Numeric offsets are the ABI 1 contract, not offsets derived from this build. */
#define LAYOUT(T, bytes) _Static_assert(sizeof(T) == (bytes) && _Alignof(T) == 8, #T " layout")
#define FIELD(T, member, offset) _Static_assert(offsetof(T, member) == (offset), #T "." #member)
#define U32_FIELD(T, member, offset) \
    FIELD(T, member, offset); \
    _Static_assert(_Generic(((T *)0)->member, uint32_t: 1, default: 0), #T "." #member " must be uint32_t")
static void abi_descriptor_layouts(void) {
    LAYOUT(zorn_field_desc_t, 16);
    FIELD(zorn_field_desc_t, name, 0);
    U32_FIELD(zorn_field_desc_t, type, 8);
    U32_FIELD(zorn_field_desc_t, offset, 12);

    LAYOUT(zorn_type_desc_t, 64);
    U32_FIELD(zorn_type_desc_t, kind, 0);
    U32_FIELD(zorn_type_desc_t, size, 4);
    U32_FIELD(zorn_type_desc_t, align, 8);
    U32_FIELD(zorn_type_desc_t, is_copy, 12);
    FIELD(zorn_type_desc_t, name, 16);
    FIELD(zorn_type_desc_t, type_hash, 24);
    U32_FIELD(zorn_type_desc_t, elem, 32);
    U32_FIELD(zorn_type_desc_t, count, 36);
    U32_FIELD(zorn_type_desc_t, payload_offset, 40);
    FIELD(zorn_type_desc_t, fields, 48);
    FIELD(zorn_type_desc_t, variants, 56);

    LAYOUT(zorn_trap_site_t, 24);
    FIELD(zorn_trap_site_t, fn, 0);
    U32_FIELD(zorn_trap_site_t, line, 8);
    U32_FIELD(zorn_trap_site_t, col, 12);
    FIELD(zorn_trap_site_t, what, 16);

    LAYOUT(zorn_import_t, 24);
    FIELD(zorn_import_t, name, 0);
    FIELD(zorn_import_t, sig, 8);
    FIELD(zorn_import_t, cap, 16);

    LAYOUT(zorn_callback_target_t, 24);
    FIELD(zorn_callback_target_t, name, 0);
    FIELD(zorn_callback_target_t, sig, 8);
    FIELD(zorn_callback_target_t, invoke, 16);

    LAYOUT(zorn_cell_descriptor_t, 208);
    U32_FIELD(zorn_cell_descriptor_t, abi_version, 0);
    U32_FIELD(zorn_cell_descriptor_t, descriptor_size, 4);
    FIELD(zorn_cell_descriptor_t, cell_name, 8);
    FIELD(zorn_cell_descriptor_t, ir_hash, 16);
    FIELD(zorn_cell_descriptor_t, base_ir_hash, 24);
    FIELD(zorn_cell_descriptor_t, state_type_hash, 32);
    FIELD(zorn_cell_descriptor_t, manifest_json, 40);
    FIELD(zorn_cell_descriptor_t, ir_json, 48);
    FIELD(zorn_cell_descriptor_t, source_zorn, 56);
    FIELD(zorn_cell_descriptor_t, types, 64);
    U32_FIELD(zorn_cell_descriptor_t, type_count, 72);
    U32_FIELD(zorn_cell_descriptor_t, state_type, 76);
    FIELD(zorn_cell_descriptor_t, trap_sites, 80);
    U32_FIELD(zorn_cell_descriptor_t, trap_site_count, 88);
    FIELD(zorn_cell_descriptor_t, imports, 96);
    U32_FIELD(zorn_cell_descriptor_t, import_count, 104);
    FIELD(zorn_cell_descriptor_t, caps, 112);
    U32_FIELD(zorn_cell_descriptor_t, cap_count, 120);
    FIELD(zorn_cell_descriptor_t, invariants, 128);
    U32_FIELD(zorn_cell_descriptor_t, invariant_count, 136);
    FIELD(zorn_cell_descriptor_t, init, 144);
    FIELD(zorn_cell_descriptor_t, step, 152);
    FIELD(zorn_cell_descriptor_t, destroy, 160);
    FIELD(zorn_cell_descriptor_t, check_invariants, 168);
    FIELD(zorn_cell_descriptor_t, migrate_from_hash, 176);
    FIELD(zorn_cell_descriptor_t, migrate, 184);
    /* A110 additive tail: a descriptor without it ends at offset 192. */
    FIELD(zorn_cell_descriptor_t, callbacks, 192);
    U32_FIELD(zorn_cell_descriptor_t, callback_count, 200);

    LAYOUT(zorn_unit_descriptor_t, 112);
    U32_FIELD(zorn_unit_descriptor_t, abi_version, 0);
    U32_FIELD(zorn_unit_descriptor_t, descriptor_size, 4);
    U32_FIELD(zorn_unit_descriptor_t, kind, 8);
    FIELD(zorn_unit_descriptor_t, cell_name, 16);
    FIELD(zorn_unit_descriptor_t, base_ir_hash, 24);
    FIELD(zorn_unit_descriptor_t, state_type_hash, 32);
    FIELD(zorn_unit_descriptor_t, source, 40);
    FIELD(zorn_unit_descriptor_t, types, 48);
    U32_FIELD(zorn_unit_descriptor_t, type_count, 56);
    U32_FIELD(zorn_unit_descriptor_t, result_type, 60);
    FIELD(zorn_unit_descriptor_t, trap_sites, 64);
    U32_FIELD(zorn_unit_descriptor_t, trap_site_count, 72);
    FIELD(zorn_unit_descriptor_t, imports, 80);
    U32_FIELD(zorn_unit_descriptor_t, import_count, 88);
    FIELD(zorn_unit_descriptor_t, run_eval, 96);
    FIELD(zorn_unit_descriptor_t, run_exec, 104);
}
#undef U32_FIELD
#undef FIELD
#undef LAYOUT

/* Without _Noreturn on the wrapper, -Wreturn-type rejects this caller. */
static int abi_trap_noreturn(void) {
    _Static_assert(_Generic(api.trap, void (*)(zorn_ctx_t *, uint32_t, uint32_t): 1, default: 0),
                   "host trap must be a plain callback");
    zorn_trap(&ctx, ZORN_TRAP_ASSERT, SITE);
}

/* DESIGN.md 4.8 has only bool -> int casts (0 / 1); int -> bool is `x != 0`. */
#define BOOL_CAST(T, HI) do { \
    assert(zorn_cast_bool_to_##T(false) == 0 && zorn_cast_bool_to_##T(true) == 1); \
    assert(zorn_cast_bool_to_##T(HI != 0) == 1 && zorn_cast_bool_to_##T(HI == 0) == 0); \
} while (0)

static void bool_cast_bounds(void) {
    BOOL_CAST(i8, INT8_MAX); BOOL_CAST(i16, INT16_MIN); BOOL_CAST(i32, INT32_MIN);
    BOOL_CAST(i64, INT64_MIN); BOOL_CAST(u8, UINT8_MAX); BOOL_CAST(u16, UINT16_MAX);
    BOOL_CAST(u32, UINT32_MAX); BOOL_CAST(u64, UINT64_MAX); BOOL_CAST(usize, SIZE_MAX);
    /* Bool results feed the checked casts and arithmetic without leaving 0..1. */
    assert(zorn_cast_u64_to_u8(&ctx, zorn_cast_bool_to_u64(true), SITE) == 1);
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_u8(&ctx, zorn_cast_bool_to_u8(false),
                                        zorn_cast_bool_to_u8(true), SITE));
    assert(zorn_neg_i8(&ctx, zorn_cast_bool_to_i8(true), SITE) == -1);
    /* Enum bounds at both ends of the variant range. */
    assert(zorn_cast_u32_to_enum(&ctx, 0, 1, SITE) == 0);
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u32_to_enum(&ctx, 1, 1, SITE));
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u32_to_enum(&ctx, 0, 0, SITE));
    EXPECT_TRAP(CAST_RANGE, zorn_cast_u32_to_enum(&ctx, UINT32_MAX, UINT32_MAX, SITE));
    assert(zorn_cast_u32_to_enum(&ctx, UINT32_MAX - 1, UINT32_MAX, SITE) == UINT32_MAX - 1);
}

/* The overflow edges of the fallback comparisons (ZORN_FORCE_PORTABLE_OVERFLOW). */
static void overflow_edges(void) {
    assert(zorn_mul_u16(&ctx, 255, 257, SITE) == UINT16_MAX);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_u16(&ctx, 65535, 65535, SITE));
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_u16(&ctx, 256, 256, SITE));
    assert(zorn_mul_u64(&ctx, 0, UINT64_MAX, SITE) == 0 && zorn_mul_u64(&ctx, UINT64_MAX, 0, SITE) == 0);
    assert(zorn_mul_u64(&ctx, UINT64_C(0xffffffff), UINT64_C(0x100000001), SITE) == UINT64_MAX);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_u64(&ctx, UINT64_C(0x100000000), UINT64_C(0x100000000), SITE));
    assert(zorn_add_u8(&ctx, 200, 55, SITE) == 255);
    EXPECT_TRAP(INT_OVERFLOW, zorn_add_u8(&ctx, 200, 56, SITE));
    assert(zorn_sub_u32(&ctx, 5, 5, SITE) == 0);
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_u32(&ctx, 5, 6, SITE));
    assert(zorn_add_i8(&ctx, -100, -28, SITE) == INT8_MIN);
    EXPECT_TRAP(INT_OVERFLOW, zorn_add_i8(&ctx, -100, -29, SITE));
    assert(zorn_sub_i16(&ctx, -1, INT16_MAX, SITE) == INT16_MIN);
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_i16(&ctx, -2, INT16_MAX, SITE));
    assert(zorn_sub_i32(&ctx, -1, INT32_MIN, SITE) == INT32_MAX);
    EXPECT_TRAP(INT_OVERFLOW, zorn_sub_i32(&ctx, 0, INT32_MIN, SITE));
    /* Signed multiplication in all four sign quadrants. */
    assert(zorn_mul_i8(&ctx, -64, 2, SITE) == INT8_MIN);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i8(&ctx, 64, 2, SITE));
    assert(zorn_mul_i8(&ctx, 2, -64, SITE) == INT8_MIN);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i8(&ctx, 2, -65, SITE));
    assert(zorn_mul_i8(&ctx, -1, -127, SITE) == 127);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i8(&ctx, -2, -64, SITE));
    assert(zorn_mul_i64(&ctx, INT64_MIN, 1, SITE) == INT64_MIN);
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i64(&ctx, INT64_MIN, 2, SITE));
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i64(&ctx, -1, INT64_MIN, SITE));
    EXPECT_TRAP(INT_OVERFLOW, zorn_mul_i64(&ctx, INT64_MIN, INT64_MIN, SITE));
    assert(zorn_mul_i64(&ctx, INT64_C(-3037000499), INT64_C(3037000499), SITE) ==
           INT64_C(-9223372030926249001));
    assert(zorn_mul_i32(&ctx, 0, INT32_MIN, SITE) == 0 && zorn_mul_i32(&ctx, INT32_MIN, 0, SITE) == 0);
    /* A succeeding call after a trap. */
    assert(zorn_add_usize(&ctx, SIZE_MAX - 1, 1, SITE) == SIZE_MAX);
}

static void places(void) {
    uint32_t slots[] = {11, 22, 33}, gens[] = {1, 3, 2};
    zorn_arena_t a = { .slots = slots, .gens = gens, .cap = 3, .high = 3, .len = 2,
                     .stride = sizeof slots[0], .align = _Alignof(uint32_t), .free_head = 2 };
    zorn_handle_t h = {1, 3};
    assert(zorn_arena_slot(&a, 1) == &slots[1] && zorn_arena_live(&a, h));
    assert(zorn_arena_at(&ctx, &a, h, SITE) == &slots[1]);
    h.gen = 1;
    EXPECT_TRAP(STALE_HANDLE, zorn_arena_at(&ctx, &a, h, SITE));
    static const zorn_handle_t vacant = {2, 2}, past_end = {UINT32_MAX, 1};
    assert(!zorn_arena_live(&a, vacant) && !zorn_arena_live(&a, past_end));
    EXPECT_TRAP(INDEX_OOB, zorn_index(&ctx, SIZE_MAX, 3, SITE));
    EXPECT_TRAP(INDEX_OOB, zorn_index(&ctx, 3, 3, SITE));
    assert(zorn_index(&ctx, 2, 3, SITE) == 2);
}

int main(void) {
    zorn_stack_check(&ctx, SITE);
    ctx.stack_limit = UINTPTR_MAX;
    if (setjmp(guard) == 0) { zorn_stack_check(&ctx, SITE); assert(!"expected stack trap"); }
    assert(trapped == ZORN_TRAP_STACK_OVERFLOW && at_site == SITE);
    ctx.stack_limit = 0;
    zorn_stack_check(&ctx, SITE);
    zorn_safepoint(&ctx, SITE);
    assert(!polls);
    atomic_store(&ctx.poll, ZORN_POLL_INTERRUPT);
    zorn_safepoint(&ctx, SITE);
    assert(polls == 1 && !atomic_load(&ctx.poll));
    assert(strcmp(zorn_trap_name(ZORN_TRAP_INVALID_STATE), "TRAP_INVALID_STATE") == 0);
    abi_trap_constants();
    abi_struct_layouts();
    abi_descriptor_layouts();
    EXPECT_TRAP(ASSERT, abi_trap_noreturn());
    seq_abi();
    numbers();
    bool_cast_bounds();
    overflow_edges();
    places();
    return 0;
}
