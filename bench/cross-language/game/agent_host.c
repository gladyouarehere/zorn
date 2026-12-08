/* Guarded cell invocation; result serialization and hashing are outside timing. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

struct game_run {
    bench_t bench;
    uint32_t mode, amount;
    uint64_t elapsed;
};
static void *field(bench_t *b, const char *name, uint32_t kind, uint32_t elem, uint32_t count) {
    const zorn_type_desc_t *state = &b->d->types[b->d->state_type];
    if (state->kind != ZORN_K_STRUCT)
        return NULL;
    for (uint32_t i = 0; i < state->count; ++i) {
        const zorn_field_desc_t *f = &state->fields[i];
        const zorn_type_desc_t *t = &b->d->types[f->type];
        if (!strcmp(f->name, name) && t->kind == kind &&
            (kind != ZORN_K_ARRAY || (t->count == count && b->d->types[t->elem].kind == elem)) &&
            (kind != ZORN_K_SEQ || b->d->types[t->elem].kind == elem))
            return (unsigned char *)b->state + f->offset;
    }
    return NULL;
}
static void *game_thread(void *arg) {
    struct game_run *run = arg;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) {
        b->error = "cannot arm guard";
        return NULL;
    }
    if (!cell_start(b, guard))
        goto done;
    uint32_t *mode = field(b, "mode", ZORN_K_U32, 0, 0);
    uint32_t *amount = field(b, "amount", ZORN_K_U32, 0, 0);
    if (!mode || !amount) {
        b->error = "missing input fields";
        goto done;
    }
    *mode = run->mode;
    *amount = run->amount;
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "game kernel"))
        goto done;
    run->elapsed = now_ns() - start;
done:
    zorn_guard_destroy(guard);
    return NULL;
}
int main(int argc, char **argv) {
    if (argc != 6)
        return fail("usage", "agent_host CELL.so MODE AMOUNT PARAMETER OUTPUT");
    char *end;
    unsigned long mode = strtoul(argv[2], &end, 10);
    if (*end || mode > 2)
        return 2;
    unsigned long amount = strtoul(argv[3], &end, 10);
    if (*end || !amount || amount > 1000000)
        return 2;
    unsigned long parameter = strtoul(argv[4], &end, 10);
    if (*end || (mode < 2 && parameter > 1) || (mode == 0 && amount > 12) ||
        (mode == 2 && (parameter < 32 || parameter > 1024 || parameter % 32)))
        return 2;
    struct game_run run = {.bench = {.has_size = true, .input_size = (uint32_t)parameter, .invariant = -1},
                           .mode = (uint32_t)mode,
                           .amount = (uint32_t)amount};
    bench_t *b = &run.bench;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl)
        return fail("dlopen", "cannot load cell");
    const char *why = NULL;
    if (!load_cell(b, dl, &why))
        return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, game_thread, &run, NULL);
    if (rc)
        return fail("thread", strerror(rc));
    if (b->error)
        return fail(b->error, b->detail);
    uint64_t *nodes = field(b, "nodes", ZORN_K_U64, 0, 0);
    int32_t *best = field(b, "best", ZORN_K_I32, 0, 0);
    int32_t *scores = field(b, "scores", ZORN_K_ARRAY, ZORN_K_I32, 7);
    uint32_t *visits = field(b, "visits", ZORN_K_ARRAY, ZORN_K_U32, 7);
    uint32_t *points = field(b, "points", ZORN_K_ARRAY, ZORN_K_U32, 7);
    zorn_seq_t *grid = field(b, "grid", ZORN_K_SEQ, ZORN_K_U32, 0);
    if (!nodes || !best || !scores || !visits || !points || !grid)
        return fail("load", "missing result fields");
    if (mode == 2) {
        if (grid->len != parameter * parameter / 32)
            return fail("result", "wrong grid size");
        FILE *f = fopen(argv[5], "wb");
        if (!f)
            return fail("output", "cannot open grid");
        for (uint32_t i = 0; i < grid->len; ++i) {
            uint32_t word;
            memcpy(&word, grid->data + (size_t)i * sizeof word, sizeof word);
            for (uint32_t j = 0; j < 4; ++j)
                if (fputc((int)((word >> (8 * j)) & 255), f) == EOF)
                    return fail("output", "write failed");
        }
        if (fclose(f))
            return fail("output", "close failed");
    }
    printf("{\"elapsed_ns\":%" PRIu64 ",\"nodes\":%" PRIu64 ",\"best\":%" PRId32, run.elapsed, *nodes, *best);
    const char *names[] = {"scores", "visits", "points"};
    for (size_t j = 0; j < 3; ++j) {
        printf(",\"%s\":[", names[j]);
        for (size_t i = 0; i < 7; ++i)
            if (j == 0)
                printf("%s%" PRId32, i ? "," : "", scores[i]);
            else
                printf("%s%" PRIu32, i ? "," : "", j == 1 ? visits[i] : points[i]);
        putchar(']');
    }
    puts("}");
    zorn_resources_destroy(&b->resources);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    dlclose(dl);
    return 0;
}
