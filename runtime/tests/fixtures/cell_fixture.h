/* Hand-written cells following the generated-code contract (DESIGN.md §6, §7.1):
 * only zorn_rt.h, mangled names, checked helpers for every integer operation,
 * a stack check and safepoint at every function entry, safepoints at loop
 * back-edges, trap-site and type tables, and zorn_cell_describe as the only export.
 *
 * Each fixture defines FIXTURE_COUNTER or FIXTURE_FLOCK plus its parameters and
 * includes this file once. test_host.c includes it for the hashes only. */
#ifndef CELL_FIXTURE_H
#define CELL_FIXTURE_H

#include "zorn_rt.h"

#define H64(x) x x x x x x x x

/* State type hashes. */
#define HS_COUNTER H64("5c5c5c5c")
#define HS_COUNTER_WIDE H64("5d5d5d5d")
#define HS_FLOCK1 H64("f5100001")
#define HS_FLOCK2 H64("f5200002")
#define H_WRONG H64("0bad0bad")

/* Program hashes of the counter family. */
#define IR_C1 H64("c1c1c1c1")   /* base: count += step_size */
#define IR_C2 H64("c2c2c2c2")   /* base C1: count += 2 * step_size */
#define IR_C3 H64("c3c3c3c3")   /* base C2: count += 3 * step_size */
#define IR_C4 H64("c4c4c4c4")   /* base C3 (stale against C1) */
#define IR_C5 H64("c5c5c5c5")   /* base C1: wider state, no migration */
#define IR_C6 H64("c6c6c6c6")   /* base C1: invariant evaluation traps */
#define IR_C7 H64("c7c7c7c7")   /* base C1: migration hash without a hook */
#define IR_C8 H64("c8c8c8c8")   /* no base: built from scratch */
#define IR_CA H64("cacacaca")   /* base C1: wrong ABI version */
#define IR_CZ H64("c2c2c2ff")   /* base C1: wrong descriptor size */
#define IR_CT H64("c9c9c9c9")   /* base C1: inconsistent payload-enum type entry */
#define IR_CO H64("c0c0c0c0")   /* base C1: another cell */
#define IR_CX H64("cdcdcd00")   /* base C1: unavailable import */
#define IR_CK H64("cccccccc")   /* base C1: imports the clock */
#define IR_CK2 H64("cbcbcbcb")  /* base C1: declares the clock cap only */
#define IR_CN H64("cdcdcdcd")   /* base C1: null dereference in step */
#define IR_CS H64("cfcfcfcf")   /* base C1: step spins without safepoints */
#define IR_CI1 H64("c0010001")  /* init traps */
#define IR_CI2 H64("c0020002")  /* init violates the invariant */
#define IR_CL H64("ce1ce1ce")   /* logging counter (destroy logs) */
#define IR_CL2 H64("ce2ce2ce")  /* base CL: step logs, then traps */
#define IR_CL3 H64("ce3ce3ce")  /* no base: step logs, then spins at safepoints */
#define IR_CL4 H64("ce4ce4ce")  /* no base: step overflows the log buffer, returns */
#define IR_CL5 H64("ce5ce5ce")  /* base CL: step overflows the log buffer, traps */
#define IR_S1 H64("5e015e01")   /* store: init sets count 2 */
#define IR_S2 H64("5e025e02")   /* base S1: migration count + 1 (same state type) */
#define IR_S3 H64("5e035e03")   /* base S2: migration count * 2 (same state type) */

/* Program hashes of the flock family. */
#define IR_F1 H64("f1f1f1f1")   /* base: arena of points */
#define IR_F2 H64("f2f2f2f2")   /* base F1: migrates to points with y */
#define IR_F3 H64("f3f3f3f3")   /* base F1: migration traps */
#define IR_F4 H64("f4f4f4f4")   /* base F1: migration never ends */
#define IR_F4F H64("f4f4f4ff")  /* base F1: migration spins without safepoints */
#define IR_F5 H64("f5f5f5f5")   /* base F1: migration violates an invariant */
#define IR_F6 H64("f6f6f6f6")   /* base F1: migration allocates a lot */
#define IR_F7 H64("f7f7f7f7")   /* base F1: step allocates a local arena, then traps */
#define IR_F8 H64("f8f8f8f8")   /* base F7: step adds 10 */
#define IR_F9 H64("f9f9f9f9")   /* base F1: step violates the invariant */
#define IR_FA H64("fafafafa")   /* base F1: step traps */
#define IR_FB H64("fbfbfbfb")   /* base F1: step never ends */
#define IR_FC H64("fcfcfcfc")   /* base F1: migrates, then step traps */
#define IR_FD H64("fdfdfdfd")   /* base F1: native signal with invalid arena metadata */

#define HASH_I64 H64("1a1a1a1a")
#define HASH_F64 H64("1b1b1b1b")
#define HASH_U32 H64("1c1c1c1c")

#define ZORN_ENTER(ctx, site) do { zorn_stack_check((ctx), (site)); zorn_safepoint((ctx), (site)); } while (0)

#endif

/* ========================================================================== */
#if defined(FIXTURE_COUNTER)

/* Selectors are macros: #if cannot see enumeration constants. */
#define STEP_PLAIN 0
#define STEP_LOG_TRAP 1
#define STEP_NULL 2
#define STEP_SPIN 3
#define STEP_BARRIER 4
#define STEP_LOG_SPIN 5        /* logs "spin-log", then polls until stopped */
#define STEP_LOG_BURST 6       /* 20 lines "burst-NN" of 4096 bytes, then "burst-tail" */
#define STEP_LOG_BURST_TRAP 7  /* the same burst, then a trap */
#define IMPORT_NONE 0
#define IMPORT_LOG 1
#define IMPORT_CLOCK 2
#define IMPORT_SIN 3

#ifndef COUNTER_NAME
#define COUNTER_NAME "counter"
#endif
#ifndef COUNTER_BASE
#define COUNTER_BASE NULL
#endif
#ifndef COUNTER_ABI
#define COUNTER_ABI ZORN_RT_ABI_VERSION
#endif
#ifndef COUNTER_DESC_SIZE
#define COUNTER_DESC_SIZE ((uint32_t)sizeof(zorn_cell_descriptor_t))
#endif
#ifndef COUNTER_MULT
#define COUNTER_MULT 1
#endif
#ifndef COUNTER_STEP
#define COUNTER_STEP STEP_PLAIN
#endif
#ifndef COUNTER_INIT
#define COUNTER_INIT 0 /* 1: traps, 2: step_size 0, 3: count 2 */
#endif
#ifndef COUNTER_MIGRATE
#define COUNTER_MIGRATE 0 /* 1: repair (+100), 2: traps, 3: count + 1, 4: count * 2 */
#endif
#ifndef COUNTER_MIGRATE_FROM
#if COUNTER_MIGRATE
#define COUNTER_MIGRATE_FROM HS_COUNTER
#else
#define COUNTER_MIGRATE_FROM NULL
#endif
#endif
#ifndef COUNTER_WIDE
#define COUNTER_WIDE 0
#endif
#ifndef COUNTER_STATE_HASH
#if COUNTER_WIDE
#define COUNTER_STATE_HASH HS_COUNTER_WIDE
#else
#define COUNTER_STATE_HASH HS_COUNTER
#endif
#endif
#ifndef COUNTER_IMPORT
#define COUNTER_IMPORT IMPORT_NONE
#endif
#ifndef COUNTER_INV
#define COUNTER_INV 0 /* 1: the invariant divides by step_size - 1 */
#endif
#ifndef COUNTER_DESTROY
#define COUNTER_DESTROY 0 /* 1: logs "destroy" */
#endif
/* COUNTER_EXTRA_TYPE: an initializer for one more type table entry, T_EXTRA. */

typedef struct zorn_t_CounterState {
    int64_t f_count;
    int64_t f_step_size;
    double f_last_dt;
    int64_t f_ticks;
#if COUNTER_WIDE
    int64_t f_extra;
#endif
} zorn_t_CounterState;

_Static_assert(sizeof(zorn_t_CounterState) == 32 + 8 * COUNTER_WIDE, "IDL sizeof mismatch: CounterState");
_Static_assert(_Alignof(zorn_t_CounterState) == 8, "IDL alignof mismatch: CounterState");
_Static_assert(offsetof(zorn_t_CounterState, f_step_size) == 8, "IDL offsetof mismatch: CounterState.step_size");
_Static_assert(offsetof(zorn_t_CounterState, f_last_dt) == 16, "IDL offsetof mismatch: CounterState.last_dt");
_Static_assert(offsetof(zorn_t_CounterState, f_ticks) == 24, "IDL offsetof mismatch: CounterState.ticks");

enum {
    T_I64, T_F64, T_STATE,
#ifdef COUNTER_EXTRA_TYPE
    T_EXTRA,
#endif
    T_COUNT
};
static const zorn_field_desc_t counter_fields[] = {
    {"count", T_I64, offsetof(zorn_t_CounterState, f_count)},
    {"step_size", T_I64, offsetof(zorn_t_CounterState, f_step_size)},
    {"last_dt", T_F64, offsetof(zorn_t_CounterState, f_last_dt)},
    {"ticks", T_I64, offsetof(zorn_t_CounterState, f_ticks)},
#if COUNTER_WIDE
    {"extra", T_I64, offsetof(zorn_t_CounterState, f_extra)},
#endif
};
static const zorn_type_desc_t counter_types[T_COUNT] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [T_F64] = {ZORN_K_F64, 8, 8, 1, "f64", HASH_F64, 0, 0, 0, NULL, NULL},
    [T_STATE] = {ZORN_K_STRUCT, sizeof(zorn_t_CounterState), 8, 1, "CounterState", COUNTER_STATE_HASH,
                 0, 4 + COUNTER_WIDE, 0, counter_fields, NULL},
#ifdef COUNTER_EXTRA_TYPE
    [T_EXTRA] = COUNTER_EXTRA_TYPE,
#endif
};

enum {
    S_INIT, S_INIT_ASSERT, S_STEP, S_STEP_MUL, S_STEP_ADD, S_STEP_TICKS, S_STEP_ASSERT,
    S_INV, S_INV_SUB, S_INV_DIV, S_MIG, S_MIG_ADD, S_MIG_ASSERT, S_DESTROY, S_SITES
};
static const zorn_trap_site_t counter_sites[S_SITES] = {
    [S_INIT] = {"counter.init", 6, 1, "fn counter.init"},
    [S_INIT_ASSERT] = {"counter.init", 7, 5, "assert false"},
    [S_STEP] = {"counter.step", 10, 1, "fn counter.step"},
    [S_STEP_MUL] = {"counter.step", 11, 16, "s.step_size * k"},
    [S_STEP_ADD] = {"counter.step", 11, 5, "s.count += s.step_size * k"},
    [S_STEP_TICKS] = {"counter.step", 12, 5, "s.ticks += 1"},
    [S_STEP_ASSERT] = {"counter.step", 13, 5, "assert s.ticks < 0"},
    [S_INV] = {"counter.invariant", 3, 1, "invariant"},
    [S_INV_SUB] = {"counter.invariant", 3, 22, "state.step_size - 1"},
    [S_INV_DIV] = {"counter.invariant", 3, 16, "100 / (state.step_size - 1)"},
    [S_MIG] = {"migrate CounterState", 16, 1, "migrate CounterState"},
    [S_MIG_ADD] = {"migrate CounterState", 17, 40, "old.count + 100"},
    [S_MIG_ASSERT] = {"migrate CounterState", 18, 5, "assert false"},
    [S_DESTROY] = {"counter.destroy", 20, 1, "fn counter.destroy"},
};

#if defined(COUNTER_SOURCE)
static const char counter_source[] = COUNTER_SOURCE;
#else
static const char counter_source[] =
    "struct CounterState { count: i64, step_size: i64, last_dt: f64, ticks: i64 }\n"
    "cell counter {\n    state: CounterState;\n    invariant: state.step_size > 0;\n}\n"
    "fn counter.init() -> CounterState {\n"
    "    return CounterState { count: 0, step_size: 1, last_dt: 0.0, ticks: 0 };\n}\n\n"
    "fn counter.step(inout s: CounterState, dt: f64) -> void {\n"
    "    s.count += s.step_size * k;\n    s.ticks += 1;\n    s.last_dt = dt;\n}\n";
#endif
static const char counter_manifest[] =
    "{\"abi_version\":1,\"cell_name\":\"" COUNTER_NAME "\",\"ir_hash\":\"" COUNTER_IR "\","
    "\"state_type\":\"CounterState\",\"trap_site_count\":14}";
static const char counter_ir[] = "{\"cell\":\"" COUNTER_NAME "\",\"ir_hash\":\"" COUNTER_IR "\"}";

#if COUNTER_INV == 1
static const char *const counter_invariants[] = {"100 / (state.step_size - 1) > 0"};
#else
static const char *const counter_invariants[] = {"state.step_size > 0"};
#endif

#if COUNTER_IMPORT == IMPORT_LOG
static const zorn_import_t counter_imports[] = {{"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> void", "log"}};
static void zorn_fn_log(zorn_ctx_t *ctx, const char *text, size_t len)
{
    ((void (*)(zorn_ctx_t *, zorn_str_t))ctx->imports[0])(ctx, (zorn_str_t){text, len});
}
#elif COUNTER_IMPORT == IMPORT_CLOCK
static const zorn_import_t counter_imports[] = {{"zorn_clock_now_ns", "fn zorn_clock_now_ns() caps [clock] -> u64", "clock"}};
#elif COUNTER_IMPORT == IMPORT_SIN
static const zorn_import_t counter_imports[] = {{"zorn_sin_f64", "fn zorn_sin_f64(f64) -> f64", NULL}};
#endif

#if defined(COUNTER_CAP_NAME)
static const char *const counter_caps[] = {COUNTER_CAP_NAME};
#endif

#if COUNTER_STEP == STEP_NULL
/* A code-generator bug: let the CPU fault instead of the sanitizers reporting it. */
static __attribute__((noinline, no_sanitize("address", "undefined"))) int64_t
zorn_fn_read(const volatile int64_t *p)
{
    return *p;
}
#endif

static void zorn_ce_7_counter_init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, S_INIT);
    zorn_t_CounterState v_s = {0};
    v_s.f_step_size = 1;
#if COUNTER_INIT == 1
    zorn_trap(ctx, ZORN_TRAP_ASSERT, S_INIT_ASSERT);
#elif COUNTER_INIT == 2
    v_s.f_step_size = 0;
#elif COUNTER_INIT == 3
    v_s.f_count = 2;
#endif
    *(zorn_t_CounterState *)out = v_s;
}

static void zorn_ce_7_counter_step(zorn_ctx_t *ctx, void *state, double v_dt)
{
    ZORN_ENTER(ctx, S_STEP);
    zorn_t_CounterState *v_s = state;
#if COUNTER_STEP == STEP_LOG_TRAP
    zorn_fn_log(ctx, "probation-log", 13);
#elif COUNTER_STEP == STEP_LOG_SPIN
    zorn_fn_log(ctx, "spin-log", 8);
    for (;;) zorn_safepoint(ctx, S_STEP);
#elif COUNTER_STEP == STEP_LOG_BURST || COUNTER_STEP == STEP_LOG_BURST_TRAP
    /* 15 records of 5 + 4096 bytes fit in 64 KiB; the 16th is the first loss,
     * and the short tail is lost after it although it would fit. */
    char line[4096];
    __builtin_memset(line, 'z', sizeof line);
    __builtin_memcpy(line, "burst-", 6);
    for (int i = 0; i < 20; ++i) {
        zorn_safepoint(ctx, S_STEP);
        line[6] = (char)('0' + i / 10);
        line[7] = (char)('0' + i % 10);
        zorn_fn_log(ctx, line, sizeof line);
    }
    zorn_fn_log(ctx, "burst-tail", 10);
#endif
    int64_t t1_ = zorn_mul_i64(ctx, v_s->f_step_size, COUNTER_MULT, S_STEP_MUL);
    int64_t t2_ = zorn_add_i64(ctx, v_s->f_count, t1_, S_STEP_ADD);
    v_s->f_count = t2_;
#if COUNTER_STEP == STEP_BARRIER
    zorn_fn_log(ctx, "barrier-step", sizeof("barrier-step") - 1);
    if (!v_s->f_ticks) step_barrier(ctx, S_STEP_ASSERT);
#endif
    v_s->f_ticks = zorn_add_i64(ctx, v_s->f_ticks, 1, S_STEP_TICKS);
    v_s->f_last_dt = v_dt;
#if COUNTER_STEP == STEP_LOG_TRAP || COUNTER_STEP == STEP_LOG_BURST_TRAP
    zorn_trap(ctx, ZORN_TRAP_ASSERT, S_STEP_ASSERT);
#elif COUNTER_STEP == STEP_NULL
    volatile uintptr_t t3_ = 0;
    v_s->f_count = zorn_fn_read((const volatile int64_t *)t3_);
#elif COUNTER_STEP == STEP_SPIN
    for (;;) {} /* no safepoint: only the forced backstop can stop this */
#endif
}

static int32_t zorn_ce_7_counter_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, S_INV);
    const zorn_t_CounterState *v_state = state;
#if COUNTER_INV == 1
    int64_t t1_ = zorn_sub_i64(ctx, v_state->f_step_size, 1, S_INV_SUB);
    int64_t t2_ = zorn_div_i64(ctx, 100, t1_, S_INV_DIV);
    if (!(t2_ > 0)) return 0;
#else
    if (!(v_state->f_step_size > 0)) return 0;
#endif
    return -1;
}

#if COUNTER_MIGRATE
static void zorn_mg_counter(zorn_ctx_t *ctx, const void *old_state, void *new_state)
{
    ZORN_ENTER(ctx, S_MIG);
    const zorn_t_CounterState *v_old = old_state;
    zorn_t_CounterState *v_new = new_state;
#if COUNTER_MIGRATE == 2
    zorn_trap(ctx, ZORN_TRAP_ASSERT, S_MIG_ASSERT);
#endif
    *v_new = *v_old;
#if COUNTER_MIGRATE == 3
    v_new->f_count = zorn_add_i64(ctx, v_old->f_count, 1, S_MIG_ADD);
#elif COUNTER_MIGRATE == 4
    v_new->f_count = zorn_mul_i64(ctx, v_old->f_count, 2, S_MIG_ADD);
#else
    v_new->f_count = zorn_add_i64(ctx, v_old->f_count, 100, S_MIG_ADD);
#endif
}
#endif

#if COUNTER_DESTROY
static void zorn_ce_7_counter_destroy(zorn_ctx_t *ctx, void *state)
{
    ZORN_ENTER(ctx, S_DESTROY);
#if COUNTER_STEP == STEP_BARRIER
    ((zorn_t_CounterState *)state)->f_count = -1;
#else
    (void)state;
#endif
    zorn_fn_log(ctx, "destroy", 7);
}
#endif

static const zorn_cell_descriptor_t counter_descriptor = {
    .abi_version = COUNTER_ABI,
    .descriptor_size = COUNTER_DESC_SIZE,
    .cell_name = COUNTER_NAME,
    .ir_hash = COUNTER_IR,
    .base_ir_hash = COUNTER_BASE,
    .state_type_hash = COUNTER_STATE_HASH,
    .manifest_json = counter_manifest,
    .ir_json = counter_ir,
    .source_zorn = counter_source,
    .types = counter_types,
    .type_count = T_COUNT,
    .state_type = T_STATE,
    .trap_sites = counter_sites,
    .trap_site_count = S_SITES,
#if COUNTER_IMPORT != IMPORT_NONE
    .imports = counter_imports,
    .import_count = 1,
#endif
#if defined(COUNTER_CAP_NAME)
    .caps = counter_caps,
    .cap_count = 1,
#endif
    .invariants = counter_invariants,
    .invariant_count = 1,
    .init = zorn_ce_7_counter_init,
    .step = zorn_ce_7_counter_step,
#if COUNTER_DESTROY
    .destroy = zorn_ce_7_counter_destroy,
#endif
    .check_invariants = zorn_ce_7_counter_invariants,
    .migrate_from_hash = COUNTER_MIGRATE_FROM,
#if COUNTER_MIGRATE
    .migrate = zorn_mg_counter,
#endif
};

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    return &counter_descriptor;
}

#endif /* FIXTURE_COUNTER */

/* ========================================================================== */
#if defined(FIXTURE_FLOCK)

#define FSTEP_GROW 0
#define FSTEP_LEAK 1
#define FSTEP_NEG 2
#define FSTEP_TRAP 3
#define FSTEP_SPIN 4
#define FSTEP_PLUS10 5
#define FSTEP_INVALID 6
#define FMIG_NONE 0
#define FMIG_OK 1
#define FMIG_TRAP 2
#define FMIG_SLOW 3
#define FMIG_NEG 4
#define FMIG_BIG 5
#define FMIG_FORCED 6

#ifndef FLOCK_BASE
#define FLOCK_BASE NULL
#endif
#ifndef FLOCK_STATE
#define FLOCK_STATE 1
#endif
#ifndef FLOCK_STEP
#define FLOCK_STEP FSTEP_GROW
#endif
#ifndef FLOCK_MIGRATE
#define FLOCK_MIGRATE FMIG_NONE
#endif

typedef struct zorn_t_P1 { int64_t f_x; } zorn_t_P1;
typedef struct zorn_t_State1 {
    zorn_arena_t f_items;
    zorn_handle_t f_focus;
    int64_t f_count;
} zorn_t_State1;
_Static_assert(sizeof(zorn_t_P1) == 8, "IDL sizeof mismatch: Point");
_Static_assert(sizeof(zorn_t_State1) == 56 && _Alignof(zorn_t_State1) == 8, "IDL layout mismatch: FlockState");
_Static_assert(offsetof(zorn_t_State1, f_focus) == 40 && offsetof(zorn_t_State1, f_count) == 48,
               "IDL offsetof mismatch: FlockState");

#if FLOCK_STATE == 2 || FLOCK_MIGRATE
typedef struct zorn_t_P2 { int64_t f_x, f_y; } zorn_t_P2;
typedef struct zorn_t_State2 {
    zorn_arena_t f_items;
    zorn_handle_t f_focus;
    int64_t f_count;
    int64_t f_total;
} zorn_t_State2;
_Static_assert(sizeof(zorn_t_P2) == 16, "IDL sizeof mismatch: Point");
_Static_assert(sizeof(zorn_t_State2) == 64 && offsetof(zorn_t_State2, f_total) == 56,
               "IDL layout mismatch: FlockState");
#endif

#if FLOCK_STATE == 1
typedef zorn_t_P1 zorn_t_Point;
typedef zorn_t_State1 zorn_t_FlockState;
#define FLOCK_STATE_HASH HS_FLOCK1
#define FLOCK_POINT_HASH H64("e1e1e1e1")
static const zorn_field_desc_t flock_point_fields[] = {{"x", 0, offsetof(zorn_t_P1, f_x)}};
#define FLOCK_POINT_FIELDS 1
#define FLOCK_STATE_FIELDS 3
static const char *const flock_invariants[] = {"state.count >= 0"};
#else
typedef zorn_t_P2 zorn_t_Point;
typedef zorn_t_State2 zorn_t_FlockState;
#define FLOCK_STATE_HASH HS_FLOCK2
#define FLOCK_POINT_HASH H64("e2e2e2e2")
static const zorn_field_desc_t flock_point_fields[] = {
    {"x", 0, offsetof(zorn_t_P2, f_x)}, {"y", 0, offsetof(zorn_t_P2, f_y)}};
#define FLOCK_POINT_FIELDS 2
#define FLOCK_STATE_FIELDS 4
static const char *const flock_invariants[] = {"state.count >= 0", "state.total >= 0"};
#endif

enum { FT_I64, FT_U32, FT_POINT, FT_HANDLE, FT_ARENA, FT_STATE, FT_COUNT };
static const zorn_field_desc_t flock_state_fields[] = {
    {"items", FT_ARENA, offsetof(zorn_t_FlockState, f_items)},
    {"focus", FT_HANDLE, offsetof(zorn_t_FlockState, f_focus)},
    {"count", FT_I64, offsetof(zorn_t_FlockState, f_count)},
#if FLOCK_STATE == 2
    {"total", FT_I64, offsetof(zorn_t_FlockState, f_total)},
#endif
};
static const zorn_type_desc_t flock_types[FT_COUNT] = {
    [FT_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [FT_U32] = {ZORN_K_U32, 4, 4, 1, "u32", HASH_U32, 0, 0, 0, NULL, NULL},
    [FT_POINT] = {ZORN_K_STRUCT, sizeof(zorn_t_Point), 8, 1, "Point", FLOCK_POINT_HASH, 0,
                  FLOCK_POINT_FIELDS, 0, flock_point_fields, NULL},
    [FT_HANDLE] = {ZORN_K_HANDLE, 8, 4, 1, "Handle<Point>", H64("e3e3e3e3"), FT_POINT, 0, 0, NULL, NULL},
    [FT_ARENA] = {ZORN_K_ARENA, sizeof(zorn_arena_t), 8, 0, "Arena<Point>", H64("e4e4e4e4"), FT_POINT, 0, 0,
                  NULL, NULL},
    [FT_STATE] = {ZORN_K_STRUCT, sizeof(zorn_t_FlockState), 8, 0, "FlockState", FLOCK_STATE_HASH, 0,
                  FLOCK_STATE_FIELDS, 0, flock_state_fields, NULL},
};

enum {
    FS_INIT, FS_INIT_LOOP, FS_INIT_ADD, FS_INIT_ALLOC, FS_STEP, FS_STEP_LOOP, FS_STEP_IDX, FS_STEP_X,
    FS_STEP_Y, FS_STEP_COUNT, FS_STEP_LOCAL, FS_STEP_OOB, FS_STEP_ASSERT, FS_INV, FS_MIG, FS_MIG_SHAPE,
    FS_MIG_LOOP, FS_MIG_IDX, FS_MIG_MUL, FS_MIG_SUM, FS_MIG_UNWRAP, FS_MIG_ALLOC, FS_DESTROY, FS_SITES
};
static const zorn_trap_site_t flock_sites[FS_SITES] = {
    [FS_INIT] = {"flock.init", 8, 1, "fn flock.init"},
    [FS_INIT_LOOP] = {"flock.init", 10, 5, "for i in 0..6"},
    [FS_INIT_ADD] = {"flock.init", 11, 37, "i + 1"},
    [FS_INIT_ALLOC] = {"flock.init", 11, 9, "arena_alloc(inout items, Point { x: i + 1 })"},
    [FS_STEP] = {"flock.step", 16, 1, "fn flock.step"},
    [FS_STEP_LOOP] = {"flock.step", 17, 5, "for h in handles(in s.items)"},
    [FS_STEP_IDX] = {"flock.step", 17, 5, "handles(in s.items)"},
    [FS_STEP_X] = {"flock.step", 18, 9, "s.items[h].x += 1"},
    [FS_STEP_Y] = {"flock.step", 19, 9, "s.items[h].y += 1"},
    [FS_STEP_COUNT] = {"flock.step", 21, 5, "s.count += 1"},
    [FS_STEP_LOCAL] = {"flock.step", 22, 9, "arena_alloc(inout scratch, i)"},
    [FS_STEP_OOB] = {"flock.step", 23, 13, "probe[9]"},
    [FS_STEP_ASSERT] = {"flock.step", 24, 5, "assert s.count < 0"},
    [FS_INV] = {"flock.invariant", 4, 1, "invariant"},
    [FS_MIG] = {"migrate FlockState", 28, 1, "migrate FlockState"},
    [FS_MIG_SHAPE] = {"migrate FlockState", 29, 12, "..old"},
    [FS_MIG_LOOP] = {"migrate Point", 31, 5, "migrate Point"},
    [FS_MIG_IDX] = {"migrate Point", 31, 5, "old.items"},
    [FS_MIG_MUL] = {"migrate Point", 32, 28, "old.x * 10"},
    [FS_MIG_SUM] = {"migrate FlockState", 33, 19, "total + old.x"},
    [FS_MIG_UNWRAP] = {"migrate FlockState", 34, 5, "unwrap(None)"},
    [FS_MIG_ALLOC] = {"migrate FlockState", 35, 9, "arena_alloc(inout new.items, p)"},
    [FS_DESTROY] = {"flock.destroy", 40, 1, "fn flock.destroy"},
};

static const char flock_source[] =
    "struct Point { x: i64 }\nstruct FlockState { items: Arena<Point>, focus: Handle<Point>, count: i64 }\n"
    "cell flock {\n    state: FlockState;\n    invariant: state.count >= 0;\n}\n\n"
    "fn flock.init() -> FlockState { ... }\n\nfn flock.step(inout s: FlockState, dt: f64) -> void { ... }\n";
static const char flock_manifest[] =
    "{\"abi_version\":1,\"cell_name\":\"flock\",\"ir_hash\":\"" FLOCK_IR "\",\"state_type\":\"FlockState\"}";
static const char flock_ir[] = "{\"cell\":\"flock\",\"ir_hash\":\"" FLOCK_IR "\"}";

static void zorn_ce_5_flock_init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, FS_INIT);
    zorn_t_FlockState *v_s = out;
    ctx->api->arena_init(ctx, &v_s->f_items, sizeof(zorn_t_Point), _Alignof(zorn_t_Point));
#ifndef FLOCK_INIT_EMPTY
    zorn_handle_t v_handles[6];
    for (int64_t v_i = 0; v_i < 6; v_i = zorn_add_i64(ctx, v_i, 1, FS_INIT_ADD)) {
        zorn_safepoint(ctx, FS_INIT_LOOP);
        zorn_t_Point t1_ = {0};
        t1_.f_x = zorn_add_i64(ctx, v_i, 1, FS_INIT_ADD);
        zorn_handle_t t2_ = ctx->api->arena_alloc(ctx, &v_s->f_items, &t1_, sizeof(t1_), FS_INIT_ALLOC);
        v_handles[zorn_index(ctx, (size_t)v_i, 6, FS_INIT_LOOP)] = t2_;
    }
    (void)ctx->api->arena_free(ctx, &v_s->f_items, v_handles[1]);
    v_s->f_focus = v_handles[2];
#endif
    v_s->f_count = 0;
}

#if FLOCK_STEP == FSTEP_GROW
/* for h in handles(in s.items): the slot bound is fixed when the loop starts. */
static void zorn_fn_grow(zorn_ctx_t *ctx, zorn_t_FlockState *v_s)
{
    uint32_t t1_ = v_s->f_items.high;
    for (uint32_t v_i = 0; v_i < t1_; v_i = zorn_add_u32(ctx, v_i, 1, FS_STEP_LOOP)) {
        zorn_safepoint(ctx, FS_STEP_LOOP);
        uint32_t t2_ = v_s->f_items.gens[zorn_index(ctx, v_i, v_s->f_items.high, FS_STEP_IDX)];
        if (zorn_and_u32(t2_, 1) == 0) continue;
        zorn_t_Point *t3_ = zorn_arena_at(ctx, &v_s->f_items, (zorn_handle_t){v_i, t2_}, FS_STEP_X);
        t3_->f_x = zorn_add_i64(ctx, t3_->f_x, 1, FS_STEP_X);
#if FLOCK_STATE == 2
        t3_->f_y = zorn_add_i64(ctx, t3_->f_y, 1, FS_STEP_Y);
#endif
    }
}
#endif

static void zorn_ce_5_flock_step(zorn_ctx_t *ctx, void *state, double v_dt)
{
    ZORN_ENTER(ctx, FS_STEP);
    zorn_t_FlockState *v_s = state;
    (void)v_dt;
#if FLOCK_STEP == FSTEP_GROW
    zorn_fn_grow(ctx, v_s);
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, 1, FS_STEP_COUNT);
#elif FLOCK_STEP == FSTEP_LEAK
    zorn_arena_t v_scratch;
    ctx->api->arena_init(ctx, &v_scratch, sizeof(int64_t), _Alignof(int64_t));
    for (int64_t v_i = 0; v_i < 16; v_i = zorn_add_i64(ctx, v_i, 1, FS_STEP_LOOP)) {
        zorn_safepoint(ctx, FS_STEP_LOOP);
        (void)ctx->api->arena_alloc(ctx, &v_scratch, &v_i, sizeof(v_i), FS_STEP_LOCAL);
    }
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, 1, FS_STEP_COUNT);
    int64_t v_probe[4] = {0};
    int64_t t1_ = v_probe[zorn_index(ctx, 9, 4, FS_STEP_OOB)];
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, t1_, FS_STEP_COUNT);
#elif FLOCK_STEP == FSTEP_NEG
    v_s->f_count = -1;
#elif FLOCK_STEP == FSTEP_TRAP
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, 1, FS_STEP_COUNT);
    zorn_trap(ctx, ZORN_TRAP_ASSERT, FS_STEP_ASSERT);
#elif FLOCK_STEP == FSTEP_SPIN
    (void)v_s;
    for (;;) zorn_safepoint(ctx, FS_STEP_LOOP);
#elif FLOCK_STEP == FSTEP_INVALID
    v_s->f_items.len = UINT32_MAX;
    raise(SIGABRT);
#elif FLOCK_STEP == FSTEP_PLUS10
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, 10, FS_STEP_COUNT);
#endif
}

static int32_t zorn_ce_5_flock_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, FS_INV);
    const zorn_t_FlockState *v_state = state;
    if (!(v_state->f_count >= 0)) return 0;
#if FLOCK_STATE == 2
    if (!(v_state->f_total >= 0)) return 1;
#endif
    return -1;
}

static void zorn_ce_5_flock_destroy(zorn_ctx_t *ctx, void *state)
{
    ZORN_ENTER(ctx, FS_DESTROY);
    zorn_t_FlockState *v_s = state;
    ctx->api->arena_destroy(ctx, &v_s->f_items);
}

#if FLOCK_MIGRATE
/* Arena<P1> -> Arena<P2> keeps slot indices, generations and the free list (§4.9). */
static void zorn_mg_flock(zorn_ctx_t *ctx, const void *old_state, void *new_state)
{
#if FLOCK_MIGRATE == FMIG_FORCED
    zorn_stack_check(ctx, FS_MIG);
#else
    ZORN_ENTER(ctx, FS_MIG);
#endif
    const zorn_t_State1 *v_old = old_state;
    zorn_t_State2 *v_new = new_state;
    ctx->api->arena_clone_shape(ctx, &v_old->f_items, &v_new->f_items, sizeof(zorn_t_P2),
                                _Alignof(zorn_t_P2), FS_MIG_SHAPE);
#if FLOCK_MIGRATE == FMIG_TRAP
    zorn_trap(ctx, ZORN_TRAP_UNWRAP_NONE, FS_MIG_UNWRAP);
#elif FLOCK_MIGRATE == FMIG_SLOW
    for (;;) zorn_safepoint(ctx, FS_MIG_LOOP);
#elif FLOCK_MIGRATE == FMIG_FORCED
    v_new->f_items.len = UINT32_MAX;
    for (;;) {} /* no safepoint: only the forced backstop can stop this */
#endif
    int64_t v_total = 0;
    for (uint32_t v_i = 0; v_i < v_old->f_items.high; v_i = zorn_add_u32(ctx, v_i, 1, FS_MIG_LOOP)) {
        zorn_safepoint(ctx, FS_MIG_LOOP);
        uint32_t t1_ = v_old->f_items.gens[zorn_index(ctx, v_i, v_old->f_items.high, FS_MIG_IDX)];
        if (zorn_and_u32(t1_, 1) == 0) continue;
        const zorn_t_P1 *t2_ = zorn_arena_slot(&v_old->f_items, v_i);
        zorn_t_P2 *t3_ = zorn_arena_slot(&v_new->f_items, v_i);
        t3_->f_x = t2_->f_x;
        t3_->f_y = zorn_mul_i64(ctx, t2_->f_x, 10, FS_MIG_MUL);
        v_total = zorn_add_i64(ctx, v_total, t2_->f_x, FS_MIG_SUM);
    }
    v_new->f_focus = v_old->f_focus;
    v_new->f_count = v_old->f_count;
    v_new->f_total = v_total;
#if FLOCK_MIGRATE == FMIG_NEG
    v_new->f_total = -1;
#elif FLOCK_MIGRATE == FMIG_BIG
    for (int64_t v_i = 0; v_i < 2000; v_i = zorn_add_i64(ctx, v_i, 1, FS_MIG_LOOP)) {
        zorn_safepoint(ctx, FS_MIG_LOOP);
        zorn_t_P2 t4_ = {0};
        (void)ctx->api->arena_alloc(ctx, &v_new->f_items, &t4_, sizeof(t4_), FS_MIG_ALLOC);
    }
#endif
}
#endif

static const zorn_cell_descriptor_t flock_descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "flock",
    .ir_hash = FLOCK_IR,
    .base_ir_hash = FLOCK_BASE,
    .state_type_hash = FLOCK_STATE_HASH,
    .manifest_json = flock_manifest,
    .ir_json = flock_ir,
    .source_zorn = flock_source,
    .types = flock_types,
    .type_count = FT_COUNT,
    .state_type = FT_STATE,
    .trap_sites = flock_sites,
    .trap_site_count = FS_SITES,
    .invariants = flock_invariants,
    .invariant_count = FLOCK_STATE,
    .init = zorn_ce_5_flock_init,
    .step = zorn_ce_5_flock_step,
    .destroy = zorn_ce_5_flock_destroy,
    .check_invariants = zorn_ce_5_flock_invariants,
#if FLOCK_MIGRATE
    .migrate_from_hash = HS_FLOCK1,
    .migrate = zorn_mg_flock,
#endif
};

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    return &flock_descriptor;
}

#endif /* FIXTURE_FLOCK */
