#define FIXTURE_COUNTER
#define COUNTER_IR CALLBACK_IR
#define COUNTER_BASE CALLBACK_BASE
#define zorn_cell_describe counter_original_describe
#include "cell_fixture.h"
#undef zorn_cell_describe

static void callback_target(zorn_ctx_t *ctx, const void *const *args, void *result)
{
    zorn_stack_check(ctx, 0);
    if (*(const int32_t *)args[0] == INT32_MIN) zorn_trap(ctx, ZORN_TRAP_ASSERT, 0);
    if (args[1]) {
        _Atomic int *flags = (_Atomic int *)args[1];
        atomic_store(&flags[0], 1);
        while (!atomic_load(&flags[1])) zorn_safepoint(ctx, 0);
    }
    *(int32_t *)result = *(const int32_t *)args[0] + CALLBACK_VALUE;
}

static const zorn_callback_target_t targets[] = {
    {"adjust", CALLBACK_SIG, callback_target},
};


static const zorn_import_t callback_imports[] = {
    {"callback_provider", "fn callback_provider(i32) caps [native] -> i32", "native"},
};
static const char *const callback_caps[] = {"native"};

static void callback_step(zorn_ctx_t *ctx, void *state, double dt)
{
    zorn_ce_7_counter_step(ctx, state, dt);
    int32_t (*provider)(zorn_ctx_t *, int32_t) = (int32_t (*)(zorn_ctx_t *, int32_t))ctx->imports[0];
    ((zorn_t_CounterState *)state)->f_count = provider(ctx, 10);
}
__attribute__((visibility("default"))) const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    static zorn_cell_descriptor_t desc;
    desc = *counter_original_describe();
    desc.callbacks = targets;
    desc.callback_count = CALLBACK_COUNT;
    desc.imports = callback_imports;
    desc.import_count = 1;
    desc.caps = callback_caps;
    desc.cap_count = 1;
    desc.step = callback_step;
    return &desc;
}
