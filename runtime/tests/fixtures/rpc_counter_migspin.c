/* test_rpc: patches of counter C1 that stay in flight until they are interrupted,
 * so a test can queue other requests behind them without timing assumptions.
 *
 * RPC_SLOW 1 (this file): the migration logs "rpc-migspin" and spins on safepoints.
 * RPC_SLOW 2 (rpc_counter_p999.c): code-only; the step writes count = 999, logs
 * "rpc-p999" and spins on safepoints.
 *
 * The state layout and type hashes equal those of cell_fixture.h's counter. Both
 * import zorn_log_str and declare the log capability. */
#include "cell_fixture.h"

#ifndef RPC_SLOW
#define RPC_SLOW 1
#endif
#if RPC_SLOW == 1
#define RPC_IR H64("a1a1a1a1")
#define RPC_MARK "rpc-migspin"
#else
#define RPC_IR H64("a9a9a9a9")
#define RPC_MARK "rpc-p999"
#endif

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
static const zorn_field_desc_t rpc_fields[] = {
    {"count", T_I64, offsetof(zorn_t_CounterState, f_count)},
    {"step_size", T_I64, offsetof(zorn_t_CounterState, f_step_size)},
    {"last_dt", T_F64, offsetof(zorn_t_CounterState, f_last_dt)},
    {"ticks", T_I64, offsetof(zorn_t_CounterState, f_ticks)},
};
static const zorn_type_desc_t rpc_types[T_COUNT] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [T_F64] = {ZORN_K_F64, 8, 8, 1, "f64", HASH_F64, 0, 0, 0, NULL, NULL},
    [T_STATE] = {ZORN_K_STRUCT, sizeof(zorn_t_CounterState), 8, 1, "CounterState", HS_COUNTER, 0, 4, 0,
                 rpc_fields, NULL},
};

enum { S_INIT, S_STEP, S_STEP_ADD, S_STEP_TICKS, S_SPIN, S_INV, S_MIG, S_SITES };
static const zorn_trap_site_t rpc_sites[S_SITES] = {
    [S_INIT] = {"counter.init", 6, 1, "fn counter.init"},
    [S_STEP] = {"counter.step", 10, 1, "fn counter.step"},
    [S_STEP_ADD] = {"counter.step", 11, 5, "s.count += s.step_size"},
    [S_STEP_TICKS] = {"counter.step", 12, 5, "s.ticks += 1"},
    [S_SPIN] = {"counter.step", 13, 5, "while true"},
    [S_INV] = {"counter.invariant", 3, 1, "invariant"},
    [S_MIG] = {"migrate CounterState", 16, 1, "migrate CounterState"},
};

static const char rpc_source[] =
    "struct CounterState { count: i64, step_size: i64, last_dt: f64, ticks: i64 }\n"
    "cell counter {\n    state: CounterState;\n    invariant: state.step_size > 0;\n}\n";
static const char rpc_manifest[] =
    "{\"abi_version\":1,\"cell_name\":\"counter\",\"ir_hash\":\"" RPC_IR "\",\"state_type\":\"CounterState\"}";
static const char rpc_ir[] = "{\"cell\":\"counter\",\"ir_hash\":\"" RPC_IR "\"}";
static const char *const rpc_invariants[] = {"state.step_size > 0"};
static const char *const rpc_caps[] = {"log"};
static const zorn_import_t rpc_imports[] = {{"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> void", "log"}};

static void zorn_fn_mark(zorn_ctx_t *ctx)
{
    ((void (*)(zorn_ctx_t *, zorn_str_t))ctx->imports[0])(ctx, (zorn_str_t){RPC_MARK, sizeof(RPC_MARK) - 1});
}

static void zorn_ce_7_counter_init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, S_INIT);
    zorn_t_CounterState v_s = {0};
    v_s.f_step_size = 1;
    *(zorn_t_CounterState *)out = v_s;
}

static void zorn_ce_7_counter_step(zorn_ctx_t *ctx, void *state, double v_dt)
{
    ZORN_ENTER(ctx, S_STEP);
    zorn_t_CounterState *v_s = state;
#if RPC_SLOW == 2
    (void)v_dt;
    v_s->f_count = 999;
    zorn_fn_mark(ctx);
    for (;;) zorn_safepoint(ctx, S_SPIN);
#else
    v_s->f_count = zorn_add_i64(ctx, v_s->f_count, v_s->f_step_size, S_STEP_ADD);
    v_s->f_ticks = zorn_add_i64(ctx, v_s->f_ticks, 1, S_STEP_TICKS);
    v_s->f_last_dt = v_dt;
#endif
}

static int32_t zorn_ce_7_counter_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, S_INV);
    const zorn_t_CounterState *v_state = state;
    if (!(v_state->f_step_size > 0)) return 0;
    return -1;
}

#if RPC_SLOW == 1
static void zorn_mg_counter(zorn_ctx_t *ctx, const void *old_state, void *new_state)
{
    ZORN_ENTER(ctx, S_MIG);
    (void)old_state;
    (void)new_state;
    zorn_fn_mark(ctx);
    for (;;) zorn_safepoint(ctx, S_MIG);
}
#endif

static const zorn_cell_descriptor_t rpc_descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "counter",
    .ir_hash = RPC_IR,
    .base_ir_hash = IR_C1,
    .state_type_hash = HS_COUNTER,
    .manifest_json = rpc_manifest,
    .ir_json = rpc_ir,
    .source_zorn = rpc_source,
    .types = rpc_types,
    .type_count = T_COUNT,
    .state_type = T_STATE,
    .trap_sites = rpc_sites,
    .trap_site_count = S_SITES,
    .imports = rpc_imports,
    .import_count = 1,
    .caps = rpc_caps,
    .cap_count = 1,
    .invariants = rpc_invariants,
    .invariant_count = 1,
    .init = zorn_ce_7_counter_init,
    .step = zorn_ce_7_counter_step,
    .check_invariants = zorn_ce_7_counter_invariants,
#if RPC_SLOW == 1
    .migrate_from_hash = HS_COUNTER,
    .migrate = zorn_mg_counter,
#endif
};

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    return &rpc_descriptor;
}
