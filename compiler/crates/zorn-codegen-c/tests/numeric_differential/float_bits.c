#include "zorn_rt.h"

#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void unexpected_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    (void)ctx;
    fprintf(stderr, "unexpected trap %" PRIu32 " at site %" PRIu32 "\n", code, site);
    exit(EXIT_FAILURE);
}

int main(int argc, char **argv)
{
    assert(argc == 2);
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) {
        fprintf(stderr, "%s\n", dlerror());
        return EXIT_FAILURE;
    }
    const zorn_cell_descriptor_t *(*describe)(void);
    *(void **)&describe = dlsym(dl, ZORN_CELL_DESCRIBE_SYMBOL);
    assert(describe);
    const zorn_cell_descriptor_t *d = describe();
    const zorn_type_desc_t *state_type = &d->types[d->state_type];
    unsigned char *state = calloc(1, state_type->size);
    assert(state);
    const zorn_host_api_t api = {
        .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t),
        .trap = unexpected_trap,
    };
    zorn_ctx_t ctx = { .api = &api };
    d->init(&ctx, state);
    d->step(&ctx, state, 16777217.0);
    for (uint32_t i = 0; i < state_type->count; i++) {
        const zorn_field_desc_t *field = &state_type->fields[i];
        const unsigned char *value = state + field->offset;
        if (d->types[field->type].kind == ZORN_K_F32) {
            uint32_t bits;
            memcpy(&bits, value, sizeof bits);
            printf("%s=%08" PRIx32 "\n", field->name, bits);
        } else {
            assert(d->types[field->type].kind == ZORN_K_F64);
            uint64_t bits;
            memcpy(&bits, value, sizeof bits);
            printf("%s=%016" PRIx64 "\n", field->name, bits);
        }
    }
    free(state);
    dlclose(dl);
    return EXIT_SUCCESS;
}
