#include "unit_fixture.h"

enum { T_I64, T_ARENA, T_STATE };
static const zorn_field_desc_t fields[] = {
    {"amount", T_I64, offsetof(unit_state_t, amount)},
    {"items", T_ARENA, offsetof(unit_state_t, items)},
};
static const zorn_type_desc_t types[] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [T_ARENA] = {ZORN_K_ARENA, sizeof(zorn_arena_t), _Alignof(zorn_arena_t), 0,
                 "Arena<i64>", H64("bd000005"), T_I64, 0, 0, NULL, NULL},
    [T_STATE] = {ZORN_K_STRUCT, sizeof(unit_state_t), _Alignof(unit_state_t), 0,
                 "UnitState", UNIT_STATE, 0, 2, 0, fields, NULL},
};
static const zorn_import_t imports[] = {
    {"zorn_floor_f64", "fn zorn_floor_f64(f64) -> f64", NULL},
    {"zorn_ceil_f64", "fn zorn_ceil_f64(f64) -> f64", NULL},
};
static const char *const caps[] = {"log"};
static const char *const invariants[] = {UNIT_INVARIANT};
static const zorn_trap_site_t sites[] = {
    {"unit_cell.init", 1, 1, "init"},
    {"unit_cell.step", 2, 1, "step"},
    {"unit_cell.step", 3, 5, "assert state.amount < 17"},
    {"unit_cell.invariant", 4, 1, UNIT_INVARIANT},
};

static void init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, 0);
    unit_state_t *s = out;
    s->amount = 4;
    ctx->api->arena_init(ctx, &s->items, sizeof(int64_t), _Alignof(int64_t));
    const int64_t i = 11, j = 22, k = 33;
    (void)ctx->api->arena_alloc(ctx, &s->items, &i, sizeof(i), 0);
    zorn_handle_t free_slot = ctx->api->arena_alloc(ctx, &s->items, &j, sizeof(j), 0);
    (void)ctx->api->arena_alloc(ctx, &s->items, &k, sizeof(k), 0);
    (void)ctx->api->arena_free(ctx, &s->items, free_slot);
}

static void step(zorn_ctx_t *ctx, void *state, double dt)
{
    ZORN_ENTER(ctx, 1);
    (void)dt;
    unit_state_t *s = state;
    double delta = ((double (*)(zorn_ctx_t *, double))ctx->imports[0])(ctx, 1.75);
    if (s->amount >= 17) zorn_trap(ctx, ZORN_TRAP_ASSERT, 2);
    s->amount = zorn_add_i64(ctx, s->amount, zorn_cast_f64_to_i64(ctx, delta, 1), 1);
}

static int32_t check(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, 3);
    const unit_state_t *s = state;
    double minimum = ((double (*)(zorn_ctx_t *, double))ctx->imports[1])(ctx, 0.25);
    return s->amount >= zorn_cast_f64_to_i64(ctx, minimum, 3) ? -1 : 0;
}

static const zorn_cell_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = UNIT_NAME, .ir_hash = UNIT_CELL_IR, .base_ir_hash = UNIT_CELL_BASE,
    .state_type_hash = UNIT_STATE, .ir_json = "{}", .manifest_json = "{}", .source_zorn = "",
    .types = types, .type_count = 3, .state_type = T_STATE,
    .trap_sites = sites, .trap_site_count = 4, .imports = imports, .import_count = 2,
    .caps = caps, .cap_count = 1, .invariants = invariants, .invariant_count = 1,
    .init = init, .step = step, .check_invariants = check,
};

const zorn_cell_descriptor_t *zorn_cell_describe(void) { return &descriptor; }
