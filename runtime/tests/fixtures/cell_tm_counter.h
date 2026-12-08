/* test_host (tk-9dad93): counter cells for step timing, deadlines, parking and
 * the cell-stack start-up check. Hand-written after the generated-code contract
 * of cell_fixture.h (DESIGN.md §6, §7.1); the state layout and type hashes equal
 * those of cell_fixture.h's counter, so the patches below are code-only.
 *
 * Every step first writes the state (count += step_size, ticks += 1,
 * last_dt = dt), then, depending on TM_STEP and the new ticks value:
 *   TM_STEP_STALL  (cell_tm_stall.c, base C1): the second step spins forever on
 *                  safepoints; only a deadline or an interrupt ends it.
 *   TM_STEP_SCHED  (cell_tm_sched.c, base C1, imports the clock): steps 1, 2, 3
 *                  busy-wait 15, 30, 5 ms on zorn_clock_now_ns, with safepoints.
 *   TM_STEP_PLAIN  (cell_tm_initlog.c, a root program whose init logs "tm-init"). */
#ifndef CELL_TM_COUNTER_H
#define CELL_TM_COUNTER_H

#include "cell_fixture.h"

#define TM_STEP_PLAIN 0
#define TM_STEP_STALL 1
#define TM_STEP_SCHED 2

#define IR_TM_STALL H64("7a000001")
#define IR_TM_SCHED H64("7a000002")
#define IR_TM_INITLOG H64("7a000003")

/* Durations of the scheduled steps 1, 2 and 3 in milliseconds. */
#define TM_SCHED_MS_1 15
#define TM_SCHED_MS_2 30
#define TM_SCHED_MS_3 5

#endif

#ifdef TM_STEP

typedef struct zorn_t_CounterState {
    int64_t f_count;
    int64_t f_step_size;
    double f_last_dt;
    int64_t f_ticks;
} zorn_t_CounterState;

_Static_assert(sizeof(zorn_t_CounterState) == 32, "IDL sizeof mismatch: CounterState");
_Static_assert(_Alignof(zorn_t_CounterState) == 8, "IDL alignof mismatch: CounterState");
_Static_assert(offsetof(zorn_t_CounterState, f_step_size) == 8, "IDL offsetof mismatch: CounterState.step_size");
_Static_assert(offsetof(zorn_t_CounterState, f_last_dt) == 16, "IDL offsetof mismatch: CounterState.last_dt");
_Static_assert(offsetof(zorn_t_CounterState, f_ticks) == 24, "IDL offsetof mismatch: CounterState.ticks");

enum { T_I64, T_F64, T_STATE, T_COUNT };
static const zorn_field_desc_t tm_fields[] = {
    {"count", T_I64, offsetof(zorn_t_CounterState, f_count)},
    {"step_size", T_I64, offsetof(zorn_t_CounterState, f_step_size)},
    {"last_dt", T_F64, offsetof(zorn_t_CounterState, f_last_dt)},
    {"ticks", T_I64, offsetof(zorn_t_CounterState, f_ticks)},
};
static const zorn_type_desc_t tm_types[T_COUNT] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [T_F64] = {ZORN_K_F64, 8, 8, 1, "f64", HASH_F64, 0, 0, 0, NULL, NULL},
    [T_STATE] = {ZORN_K_STRUCT, sizeof(zorn_t_CounterState), 8, 1, "CounterState", HS_COUNTER, 0, 4, 0,
                 tm_fields, NULL},
};

enum { S_INIT, S_STEP, S_STEP_ADD, S_STEP_TICKS, S_SPIN, S_WAIT_MS, S_WAIT_END, S_INV, S_SITES };
static const zorn_trap_site_t tm_sites[S_SITES] = {
    [S_INIT] = {"counter.init", 6, 1, "fn counter.init"},
    [S_STEP] = {"counter.step", 10, 1, "fn counter.step"},
    [S_STEP_ADD] = {"counter.step", 11, 5, "s.count += s.step_size"},
    [S_STEP_TICKS] = {"counter.step", 12, 5, "s.ticks += 1"},
    [S_SPIN] = {"counter.step", 14, 9, "while true"},
    [S_WAIT_MS] = {"counter.step", 15, 20, "ms * 1000000"},
    [S_WAIT_END] = {"counter.step", 15, 9, "zorn_clock_now_ns() + ms * 1000000"},
    [S_INV] = {"counter.invariant", 3, 1, "invariant"},
};

static const char tm_source[] =
    "struct CounterState { count: i64, step_size: i64, last_dt: f64, ticks: i64 }\n"
    "cell counter {\n    state: CounterState;\n    invariant: state.step_size > 0;\n}\n";
static const char tm_manifest[] =
    "{\"abi_version\":1,\"cell_name\":\"counter\",\"ir_hash\":\"" TM_IR "\",\"state_type\":\"CounterState\"}";
static const char tm_ir[] = "{\"cell\":\"counter\",\"ir_hash\":\"" TM_IR "\"}";
static const char *const tm_invariants[] = {"state.step_size > 0"};

#if TM_STEP == TM_STEP_SCHED
static const char *const tm_caps[] = {"clock"};
static const zorn_import_t tm_imports[] = {{"zorn_clock_now_ns", "fn zorn_clock_now_ns() caps [clock] -> u64", "clock"}};

/* Busy-wait until the imported clock has advanced by ms milliseconds. */
static void zorn_fn_wait_ms(zorn_ctx_t *ctx, uint64_t v_ms)
{
    uint64_t (*t1_)(zorn_ctx_t *) = (uint64_t (*)(zorn_ctx_t *))ctx->imports[0];
    uint64_t t2_ = zorn_mul_u64(ctx, v_ms, 1000000, S_WAIT_MS);
    uint64_t v_end = zorn_add_u64(ctx, t1_(ctx), t2_, S_WAIT_END);
    while (t1_(ctx) < v_end) zorn_safepoint(ctx, S_SPIN);
}
#elif defined(TM_INIT_LOG)
static const char *const tm_caps[] = {"log"};
static const zorn_import_t tm_imports[] = {{"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> void", "log"}};
#endif

static void zorn_ce_7_counter_init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, S_INIT);
#if defined(TM_INIT_LOG)
    ((void (*)(zorn_ctx_t *, zorn_str_t))ctx->imports[0])(ctx, (zorn_str_t){"tm-init", 7});
#endif
    zorn_t_CounterState v_s = {0};
    v_s.f_step_size = 1;
    *(zorn_t_CounterState *)out = v_s;
}

static void zorn_ce_7_counter_step(zorn_ctx_t *ctx, void *state, double v_dt)
{
    ZORN_ENTER(ctx, S_STEP);
    zorn_t_CounterState *v_s = state;
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, v_s->f_step_size, S_STEP_ADD);
    v_s->f_ticks = zorn_add_i64(ctx, v_s->f_ticks, 1, S_STEP_TICKS);
    v_s->f_last_dt = v_dt;
#if TM_STEP == TM_STEP_STALL
    if (v_s->f_ticks == 2)
        for (;;) zorn_safepoint(ctx, S_SPIN);
#elif TM_STEP == TM_STEP_SCHED
    if (v_s->f_ticks == 1) zorn_fn_wait_ms(ctx, TM_SCHED_MS_1);
    else if (v_s->f_ticks == 2) zorn_fn_wait_ms(ctx, TM_SCHED_MS_2);
    else if (v_s->f_ticks == 3) zorn_fn_wait_ms(ctx, TM_SCHED_MS_3);
#endif
}

static int32_t zorn_ce_7_counter_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, S_INV);
    const zorn_t_CounterState *v_state = state;
    if (!(v_state->f_step_size > 0)) return 0;
    return -1;
}

static const zorn_cell_descriptor_t tm_descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "counter",
    .ir_hash = TM_IR,
    .base_ir_hash = TM_BASE,
    .state_type_hash = HS_COUNTER,
    .manifest_json = tm_manifest,
    .ir_json = tm_ir,
    .source_zorn = tm_source,
    .types = tm_types,
    .type_count = T_COUNT,
    .state_type = T_STATE,
    .trap_sites = tm_sites,
    .trap_site_count = S_SITES,
#if TM_STEP == TM_STEP_SCHED || defined(TM_INIT_LOG)
    .imports = tm_imports,
    .import_count = 1,
    .caps = tm_caps,
    .cap_count = 1,
#endif
    .invariants = tm_invariants,
    .invariant_count = 1,
    .init = zorn_ce_7_counter_init,
    .step = zorn_ce_7_counter_step,
    .check_invariants = zorn_ce_7_counter_invariants,
};

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    return &tm_descriptor;
}

#endif /* TM_STEP */
