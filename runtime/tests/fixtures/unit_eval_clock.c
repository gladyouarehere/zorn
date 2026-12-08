/* An eval unit that passes every descriptor gate and imports the clock: eval runs without capabilities, so E_CAP_NOT_GRANTED
 * (the eval rows of the gate table in test_unit.c; the gate fixtures are exec units). */
#include "unit_fixture.h"

static const zorn_type_desc_t types[] = {{ZORN_K_I64, 8, 8, 1, "i64", H64("bd000014"), 0, 0, 0, NULL, NULL}};
static const zorn_import_t imports[] = {{"zorn_clock_now_ns", "fn zorn_clock_now_ns() caps [clock] -> u64", "clock"}};

static void eval(zorn_ctx_t *ctx, const void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    *(int64_t *)out = ((const unit_state_t *)state)->amount;
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_unit_descriptor_t),
    .kind = ZORN_UNIT_EVAL, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
    .state_type_hash = UNIT_STATE, .source = "state.amount",
    .types = types, .type_count = 1, .result_type = 0,
    .imports = imports, .import_count = 1, .run_eval = eval,
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
