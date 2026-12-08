#include "unit_fixture.h"

static const zorn_type_desc_t types[] = {
    {ZORN_K_USIZE, 8, 8, 1, "usize", H64("bd000019"), 0, 0, 0, NULL, NULL},
};
static const zorn_import_t imports[] = {{"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> void", "log"}};
static const zorn_trap_site_t sites[] = {{"<exec>", 1, 1, "change"}, {"<exec>", 2, 3, "assert false"},
                                       {"<exec>", 3, 4, "while true"}, {"<exec>", 4, 5, "arena_alloc"}};

static void exec(zorn_ctx_t *ctx, void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    unit_state_t *s = state;
    int64_t outcome = s->amount % 4;
    ((void (*)(zorn_ctx_t *, zorn_str_t))ctx->imports[0])(ctx, (zorn_str_t){"unit-exec", 9});
    s->amount = outcome == 3 ? -1 : zorn_add_i64(ctx, s->amount, 4, 0);
    *(int64_t *)zorn_arena_at(ctx, &s->items, (zorn_handle_t){0, 1}, 0) = 77;
    (void)ctx->api->arena_free(ctx, &s->items, (zorn_handle_t){2, 1});
    for (int64_t i = 0; i < 8; ++i) {
        zorn_safepoint(ctx, 3);
        (void)ctx->api->arena_alloc(ctx, &s->items, &i, sizeof(i), 3);
    }
    zorn_arena_t local;
    ctx->api->arena_init(ctx, &local, sizeof(int64_t), _Alignof(int64_t));
    (void)ctx->api->arena_alloc(ctx, &local, &outcome, sizeof(outcome), 3);
    if (outcome == 1) zorn_trap(ctx, ZORN_TRAP_ASSERT, 1);
    if (outcome == 2)
        for (;;) zorn_safepoint(ctx, 2);
    ctx->api->arena_destroy(ctx, &local);
    *(size_t *)out = s->items.len;
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_unit_descriptor_t),
    .kind = ZORN_UNIT_EXEC, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
    .state_type_hash = UNIT_STATE, .source = UNIT_EXEC_SOURCE,
    .types = types, .type_count = 1, .result_type = 0,
    .trap_sites = sites, .trap_site_count = sizeof(sites) / sizeof(sites[0]),
    .imports = imports, .import_count = 1, .run_exec = exec,
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
