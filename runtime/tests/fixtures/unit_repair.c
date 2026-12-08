#include "unit_fixture.h"

static void exec(zorn_ctx_t *ctx, void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    (void)out;
    ((unit_state_t *)state)->amount = 3;
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_unit_descriptor_t),
    .kind = ZORN_UNIT_EXEC, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
    .state_type_hash = UNIT_STATE, .source = UNIT_REPAIR_SOURCE,
    .result_type = UINT32_MAX, .run_exec = exec,
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
