/* Use bench_host's guarded timer; inspect the unchanged kernels' flags off-clock. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

int main(int argc, char **argv)
{
    if (argc != 5) return fail("usage", "sieve_host CELL|- SIZE STEPS FLAGS");
    unsigned long size = strtoul(argv[2], NULL, 10);
    double ns = 0;
    bench_t b = {.mode = "step", .steps = strtoul(argv[3], NULL, 10), .samples = 1,
                 .warmup = 4, .validate = 1, .invariant = -1, .ns = &ns, .has_size = true};
    if (!size || size > 33554432 || !b.steps) return fail("usage", "invalid size or steps");
    b.input_size = (uint32_t)size;
    struct ref_layout { uint64_t checksum; uint32_t size; bool flags[]; };
    size_t offset = offsetof(struct ref_layout, flags);
    void *dl = NULL;
    if (!strcmp(argv[1], "-")) {
        b.ref = bench_ref_describe();
        b.ref_set_size = bench_ref_set_size;
        if (b.ref->state_size < offset + size) return fail("layout", "short C state");
    } else {
        const char *why = NULL;
        dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
        if (!dl || !load_cell(&b, dl, &why)) return fail("load", why ? why : "cannot open cell");
        const zorn_type_desc_t *s = &b.d->types[b.d->state_type];
        uint32_t i = 0;
        while (i < s->count && strcmp(s->fields[i].name, "flags")) ++i;
        if (i == s->count) return fail("layout", "missing flags");
        const zorn_type_desc_t *a = &b.d->types[s->fields[i].type];
        if (a->kind != ZORN_K_ARRAY || a->count < size || b.d->types[a->elem].kind != ZORN_K_BOOL)
            return fail("layout", "unexpected flags type");
        offset = s->fields[i].offset;
    }
    int rc = zorn_host_run_cell_thread(0, bench_thread, &b, NULL);
    if (rc || b.error) return fail(b.error ? b.error : "thread", b.detail);
    FILE *f = fopen(argv[4], "wb");
    if (!f || fwrite((unsigned char *)b.state + offset, 1, size, f) != size || fclose(f))
        return fail("output", "cannot save flags");
    printf("{\"result\":%s,\"result_final\":%s,\"ns_per_unit\":%.6f}\n", b.result, b.result_final, ns);
    if (dl) { zorn_resources_destroy(&b.resources); zorn_domain_destroy(b.domain); free(b.imports); dlclose(dl); }
    else free(b.state);
    return 0;
}
