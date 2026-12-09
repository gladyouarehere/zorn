#include "zorn_platform.h"

static const zorn_callback_host_t *dispatch;
static void *token;

static int32_t callback_provider(zorn_ctx_t *ctx, int32_t value)
{
    (void)ctx;
    const void *args[] = {&value, NULL};
    int32_t result;
    if (!dispatch || dispatch->call(token, args, &result)) return -1;
    return result;
}

static const zorn_platform_param_t params[] = {{"value", "i32"}, {NULL, NULL}};
static const zorn_platform_import_t imports[] = {
    {"callback_provider", "fn callback_provider(i32) caps [native] -> i32", "native",
     (zorn_fnptr_t)callback_provider, "Test nested callback.", params, "i32", false},
};

__attribute__((visibility("default"))) const zorn_platform_import_t *zorn_native_imports_v1(size_t *count)
{
    *count = 1;
    return imports;
}

__attribute__((visibility("default"))) int zorn_native_callbacks_init(const zorn_callback_host_t *host)
{
    if (!host || host->abi_version != ZORN_CALLBACK_ABI_VERSION || host->size < sizeof(*host)) return 1;
    void *invalid = NULL;
    if (!host->bind(host->user, "adjust", "fn(i64)->i64", &invalid) ||
        !host->bind(host->user, "missing", "fn(i32)->i32", &invalid)) return 1;
    dispatch = host;
    return host->bind(host->user, "adjust", "fn(i32)->i32", &token);
}

__attribute__((visibility("default"))) int callback_test_call(int32_t value, void *flags, int32_t *result)
{
    const void *args[] = {&value, flags};
    return dispatch->call(token, args, result);
}
