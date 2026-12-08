#define _XOPEN_SOURCE 700
#include "cell_fixture.h"

#ifdef MODEL_FAIL
#include <unistd.h>
#define MODEL_IR H64("ada90002")
#else
#define MODEL_IR H64("ada00002")
#endif

typedef struct { int64_t count, step; } model_state_t;
_Static_assert(sizeof(model_state_t) == 16 && _Alignof(model_state_t) == 8 &&
               offsetof(model_state_t, count) == 0 && offsetof(model_state_t, step) == 8, "model state layout");
static const zorn_field_desc_t fields[] = {{"count", 0, 0}, {"step", 0, 8}};
static const zorn_type_desc_t types[] = {
    {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    {ZORN_K_STRUCT, 16, 8, 1, "CounterState", H64("ada00001"), 0, 2, 0, fields, NULL},
};
static const zorn_trap_site_t sites[] = {
    {"counter.init", 1, 1, "init"}, {"migrate CounterState", 2, 1, "migrate"},
    {"counter.step", 3, 1, "step"},
    {"counter.invariant", 4, 1, "state.step == 2"},
};

static void init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, 0);
    *(model_state_t *)out = (model_state_t){0, 2};
}

static void migrate(zorn_ctx_t *ctx, const void *old, void *out)
{
    ZORN_ENTER(ctx, 1);
    /* count is the initial i64 member of the C1 root. */
    *(model_state_t *)out = (model_state_t){*(const int64_t *)old, 2};
}

static void step(zorn_ctx_t *ctx, void *state, double dt)
{
    ZORN_ENTER(ctx, 2);
    (void)dt;
    model_state_t *s = state;
#ifdef MODEL_FAIL
    s->count = 999;
    /* Native test barrier: interrupt only after migration and the trial write. */
    const char marker[] = "model-a-wrote-999\n";
    if (write(STDERR_FILENO, marker, sizeof(marker) - 1) != sizeof(marker) - 1)
        zorn_trap(ctx, ZORN_TRAP_ASSERT, 2);
    for (;;) zorn_safepoint(ctx, 2);
#else
    s->count = zorn_add_i64(ctx, s->count, 1, 2);
#endif
}

static int32_t check(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, 3);
    return ((const model_state_t *)state)->step == 2 ? -1 : 0;
}

static const char *const invariants[] = {"state.step == 2"};

static const zorn_cell_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "counter", .ir_hash = MODEL_IR, .base_ir_hash = IR_C1,
    .state_type_hash = H64("ada00001"), .migrate_from_hash = HS_COUNTER,
    .manifest_json = "{}", .ir_json = "{}", .source_zorn = "",
    .types = types, .type_count = 2, .state_type = 1,
    .trap_sites = sites, .trap_site_count = 4,
    .invariants = invariants, .invariant_count = 1, .check_invariants = check,
    .init = init, .migrate = migrate, .step = step,
};

const zorn_cell_descriptor_t *zorn_cell_describe(void) { return &descriptor; }
