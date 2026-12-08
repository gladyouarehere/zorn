#include "unit_fixture.h"

#ifndef UNIT_ABI
#define UNIT_ABI ZORN_RT_ABI_VERSION
#endif
#ifndef UNIT_BYTES
#define UNIT_BYTES sizeof(zorn_unit_descriptor_t)
#endif
#ifndef UNIT_GATE_CELL
#define UNIT_GATE_CELL UNIT_NAME
#endif
#ifndef UNIT_GATE_BASE
#define UNIT_GATE_BASE UNIT_IR2
#endif
#ifndef UNIT_GATE_STATE
#define UNIT_GATE_STATE UNIT_STATE
#endif

#ifdef UNIT_IMPORT_NAME
static const zorn_import_t imports[] = {{UNIT_IMPORT_NAME, UNIT_IMPORT_SIG, UNIT_IMPORT_CAP}};
#endif

static void exec(zorn_ctx_t *ctx, void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    (void)out;
    ((unit_state_t *)state)->amount = 999;
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = UNIT_ABI, .descriptor_size = UNIT_BYTES,
    .kind = ZORN_UNIT_EXEC, .cell_name = UNIT_GATE_CELL, .base_ir_hash = UNIT_GATE_BASE,
    .state_type_hash = UNIT_GATE_STATE, .source = "state.amount = 999;",
    .result_type = UINT32_MAX, .run_exec = exec,
#ifdef UNIT_IMPORT_NAME
    .imports = imports, .import_count = 1,
#endif
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
