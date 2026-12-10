#include "zorn_platform.h"

static int32_t probe_callbacks(zorn_ctx_t *ctx, int32_t value)
{
    (void)ctx;
    return value + 3;
}

static const zorn_platform_param_t params[] = {{"value", "i32"}, {NULL, NULL}};
static const zorn_platform_import_t imports[] = {
    {"native_probe", "fn native_probe(i32) caps [native] -> i32", "native",
     (zorn_fnptr_t)probe_callbacks, "Test probe.", params, "i32", false},
};

const zorn_platform_import_t *zorn_native_imports_v1(size_t *count)
{
    *count = 1;
    return imports;
}

ZORN_NATIVE_ADAPTER_EXPORT uint32_t zorn_native_adapter_abi(void)
{
    return ZORN_NATIVE_ADAPTER_ABI;
}

/* Process-lifetime registration makes this adapter unreplaceable. */
ZORN_NATIVE_ADAPTER_EXPORT int zorn_native_callbacks_init(const zorn_callback_host_t *host)
{
    (void)host;
    return 1;
}
