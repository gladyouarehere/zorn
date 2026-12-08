/* A run-once program (DESIGN.md §10.6.1): no step, init writes one output line
 * through zorn_stdout_line and stores the placeholder bool state. Built from
 * scratch, so it can start a host but never patch one. */
#include "zorn_rt.h"

#define H64(x) x x x x x x x x
#define IR_RUN_ONCE H64("a1a1a1a1")
#define HASH_BOOL H64("b0b0b0b0")

static void init(zorn_ctx_t *ctx, void *state_out)
{
    zorn_stack_check(ctx, 0u);
    zorn_safepoint(ctx, 0u);
    ((void (*)(zorn_ctx_t *, zorn_str_t))ctx->imports[0])(ctx, (zorn_str_t){"run once", 8});
    *(bool *)state_out = false;
}

static int32_t check_invariants(zorn_ctx_t *ctx, const void *state)
{
    (void)state;
    zorn_stack_check(ctx, 1u);
    zorn_safepoint(ctx, 1u);
    return -1;
}

static const zorn_type_desc_t types[] = {
    {ZORN_K_BOOL, 1u, 1u, 1u, "bool", HASH_BOOL, 0u, 0u, 0u, NULL, NULL},
};
static const zorn_trap_site_t sites[] = {{"main", 1u, 1u, "main block"}, {"main.invariant", 1u, 1u, "cell main"}};
static const zorn_import_t imports[] = {{"zorn_stdout_line", "fn zorn_stdout_line(in str) caps [stdout] -> void", "stdout"}};
static const char *const caps[] = {"stdout"};

static const zorn_cell_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "main",
    .ir_hash = IR_RUN_ONCE,
    .base_ir_hash = NULL,
    .state_type_hash = HASH_BOOL,
    .manifest_json = "{}",
    .ir_json = "{}",
    .source_zorn = "println(\"run once\");\n",
    .types = types,
    .type_count = 1u,
    .state_type = 0u,
    .trap_sites = sites,
    .trap_site_count = 2u,
    .imports = imports,
    .import_count = 1u,
    .caps = caps,
    .cap_count = 1u,
    .invariants = NULL,
    .invariant_count = 0u,
    .init = init,
    .step = NULL,
    .destroy = NULL,
    .check_invariants = check_invariants,
    .migrate_from_hash = NULL,
    .migrate = NULL,
};

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    return &descriptor;
}
