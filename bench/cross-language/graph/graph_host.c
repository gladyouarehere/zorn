/* Reuse the production-style guarded cell harness, exposing the complete order
 * outside the timed interval so the coordinator can compare every vertex. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

struct graph_run {
    bench_t bench;
    uint32_t mode;
    uint64_t elapsed;
};

static const zorn_field_desc_t *field(const bench_t *b, const char *name, uint32_t kind) {
    const zorn_type_desc_t *state = &b->d->types[b->d->state_type];
    if (state->kind != ZORN_K_STRUCT)
        return NULL;
    for (uint32_t i = 0; i < state->count; i++) {
        const zorn_field_desc_t *f = &state->fields[i];
        if (!strcmp(f->name, name) && b->d->types[f->type].kind == kind)
            return f;
    }
    return NULL;
}

static void *graph_thread(void *arg) {
    struct graph_run *run = arg;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) {
        b->error = "cannot arm guard";
        return NULL;
    }
    if (!cell_start(b, guard)) {
        zorn_guard_destroy(guard);
        return NULL;
    }
    const zorn_field_desc_t *mode = field(b, "mode", ZORN_K_U32);
    if (!mode) {
        b->error = "missing mode";
        zorn_guard_destroy(guard);
        return NULL;
    }
    memcpy((unsigned char *)b->state + mode->offset, &run->mode, sizeof run->mode);
    uint64_t start = now_ns();
    bool ok = guarded(b, guard, call_step, "graph step");
    run->elapsed = now_ns() - start;
    if (ok && !cell_result(b, b->result, sizeof b->result))
        b->error = "missing checksum";
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv) {
    if (argc != 4)
        return fail("usage", "graph_host CELL.so SIZE MODE");
    char *end;
    unsigned long size = strtoul(argv[2], &end, 10);
    if (!size || size > UINT32_MAX || *end)
        return fail("usage", "invalid size");
    unsigned long mode = strtoul(argv[3], &end, 10);
    if (mode > 4 || *end)
        return fail("usage", "invalid mode");
    struct graph_run run = {.bench = {.has_size = true, .input_size = (uint32_t)size, .invariant = -1},
                            .mode = (uint32_t)mode};
    bench_t *b = &run.bench;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl)
        return fail("dlopen", "cannot load cell");
    const char *why = NULL;
    if (!load_cell(b, dl, &why))
        return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, graph_thread, &run, NULL);
    if (rc)
        return fail("thread", strerror(rc));
    if (b->error)
        return fail(b->error, b->detail);
    const char *names[] = {"order", "path"};
    const zorn_seq_t *sequences[2];
    for (size_t j = 0; j < 2; j++) {
        const zorn_field_desc_t *f = field(b, names[j], ZORN_K_SEQ);
        if (!f || b->d->types[b->d->types[f->type].elem].kind != ZORN_K_U32)
            return fail("load", "missing u32 result sequence");
        sequences[j] = (const zorn_seq_t *)(const void *)((const unsigned char *)b->state + f->offset);
    }
    printf("{\"checksum\":%s,\"elapsed_ns\":%" PRIu64, b->result, run.elapsed);
    for (size_t j = 0; j < 2; j++) {
        const zorn_seq_t *seq = sequences[j];
        printf(",\"%s\":[", names[j]);
        for (uint32_t i = 0; i < seq->len; i++) {
            uint32_t id;
            memcpy(&id, seq->data + (size_t)i * sizeof id, sizeof id);
            printf("%s%" PRIu32, i ? "," : "", id);
        }
        putchar(']');
    }
    puts("}");
    zorn_resources_destroy(&b->resources);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    dlclose(dl);
    return 0;
}
