#include "unit_fixture.h"

#ifndef PARAM_COUNT
#define PARAM_COUNT 3
#endif
#ifndef FIRST_PARAM
#define FIRST_PARAM ZORN_UNIT_ARG_U64
#endif
static const zorn_type_desc_t types[] = {
    {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
};
static const uint8_t param_types[] = {FIRST_PARAM, ZORN_UNIT_ARG_I64, ZORN_UNIT_ARG_I64};
static const zorn_trap_site_t sites[] = {
    {"<eval>", 1, 1, "<eval>"},
    {"<eval>", 1, 1, "unit_cell.arg1(in state, arg0, arg1, arg2)"},
    {"unit_cell.arg1", 7, 3, "state.amount"},
};
static void eval_params(zorn_ctx_t *ctx, const void *state, const zorn_unit_arg_t *args, void *out)
{
    ZORN_ENTER(ctx, 0);
    if (args[0].u64 == UINT64_MAX) zorn_trap(ctx, ZORN_TRAP_ASSERT, 1);
    if (args[0].u64 == UINT64_MAX - 1) zorn_trap(ctx, ZORN_TRAP_ASSERT, 2);
    *(int64_t *)out = ((const unit_state_t *)state)->amount + (int64_t)args[0].u64 + args[1].i64 + args[2].i64;
}
static const zorn_param_unit_descriptor_t descriptor = {
    .base = {
        .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_param_unit_descriptor_t),
        .kind = ZORN_UNIT_EVAL, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
        .state_type_hash = UNIT_STATE, .source = "unit_cell.arg1(in state, arg0, arg1, arg2)",
        .types = types, .type_count = 1, .result_type = 0,
        .trap_sites = sites, .trap_site_count = 3,
    },
    .param_count = PARAM_COUNT, .param_types = param_types, .run_eval_params = eval_params,
};
const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor.base; }
