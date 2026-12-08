#define _XOPEN_SOURCE 700
#include "zorn_rt.h"

#include <assert.h>
#include <dlfcn.h>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

static jmp_buf guard;
static const zorn_cell_descriptor_t *descriptor;
static unsigned entry_polls, loop_polls;
static uint8_t storage[8192];

static void poll(zorn_ctx_t *ctx, uint32_t site)
{
    (void)ctx;
    assert(site < descriptor->trap_site_count);
    if (strcmp(descriptor->trap_sites[site].what, "fn fill") == 0)
        ++entry_polls;
    if (strncmp(descriptor->trap_sites[site].what, "for ", 4) == 0 && ++loop_polls == 1)
        longjmp(guard, 1);
}

static void grow(zorn_ctx_t *ctx, zorn_bytes_t *b, uint32_t site)
{
    (void)ctx;
    (void)site;
    assert(b->cap < sizeof storage);
    b->data = storage;
    b->cap = b->cap ? b->cap * 2u : 16u;
}

int main(int argc, char **argv)
{
    assert(argc == 2);
    void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    assert(lib);
    void *symbol = dlsym(lib, "zorn_cell_describe");
    const zorn_cell_descriptor_t *(*describe)(void);
    _Static_assert(sizeof describe == sizeof symbol, "function pointer size");
    memcpy(&describe, &symbol, sizeof describe);
    assert(describe);
    descriptor = describe();
    assert(descriptor->types[descriptor->state_type].size == sizeof(zorn_bytes_t));
    const zorn_host_api_t api = { .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof api,
                                .safepoint = poll, .bytes_grow = grow };
    zorn_ctx_t ctx = { .api = &api };
    zorn_bytes_t state = {0};
    descriptor->init(&ctx, &state);
    atomic_store(&ctx.poll, 1);
    if (setjmp(guard) == 0) {
        descriptor->step(&ctx, &state, 0.0);
        abort();
    }
    assert(entry_polls == 1 && loop_polls == 1 && state.len == 4096);
    for (size_t i = 0; i < state.len; ++i) assert(state.data[i] == 0xa5);
    dlclose(lib);
    return 0;
}
