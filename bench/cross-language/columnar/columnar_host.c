/* Columnar query host: reuses the production-style guarded cell harness. One
 * guarded step generates the table into the cell state; each further guarded
 * step runs one query iteration and is timed alone (README.md).
 * usage: columnar_host CELL.so ROWS MODE WARMUP ITERATIONS */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

struct columnar_run {
    bench_t bench;
    uint32_t mode, warmup, iterations;
    uint64_t generate_ns, *elapsed, *counts, *totals;
    uint32_t *digests;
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

static void *columnar_thread(void *arg) {
    struct columnar_run *run = arg;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) {
        b->error = "cannot arm guard";
        return NULL;
    }
    const zorn_field_desc_t *mode = field(b, "mode", ZORN_K_U32), *count = field(b, "count", ZORN_K_U64),
                            *total = field(b, "total", ZORN_K_U64), *digest = field(b, "digest", ZORN_K_U32);
    if (!mode || !count || !total || !digest) {
        b->error = "load";
        snprintf(b->detail, sizeof b->detail, "missing mode, count, total or digest field");
    } else if (cell_start(b, guard)) {
        unsigned char *state = b->state;
        const uint32_t generate = 3;
        memcpy(state + mode->offset, &generate, sizeof generate);
        uint64_t start = now_ns();
        bool ok = guarded(b, guard, call_step, "generate step");
        run->generate_ns = now_ns() - start;
        memcpy(state + mode->offset, &run->mode, sizeof run->mode);
        for (uint32_t k = 0; ok && k < run->warmup; k++)
            ok = guarded(b, guard, call_step, "warm-up step");
        for (uint32_t k = 0; ok && k < run->iterations; k++) {
            start = now_ns();
            ok = guarded(b, guard, call_step, "timed step");
            run->elapsed[k] = now_ns() - start;
            memcpy(&run->counts[k], state + count->offset, sizeof run->counts[k]);
            memcpy(&run->totals[k], state + total->offset, sizeof run->totals[k]);
            memcpy(&run->digests[k], state + digest->offset, sizeof run->digests[k]);
        }
    }
    zorn_guard_destroy(guard);
    return NULL;
}

static unsigned long number(const char *s, unsigned long max, bool *bad) {
    char *end;
    unsigned long v = strtoul(s, &end, 10);
    if (*s < '0' || *s > '9' || *end || v > max)
        *bad = true;
    return v;
}

int main(int argc, char **argv) {
    if (argc != 6)
        return fail("usage", "columnar_host CELL.so ROWS MODE WARMUP ITERATIONS");
    bool bad = false;
    unsigned long rows = number(argv[2], 1ul << 24, &bad), mode = number(argv[3], 2, &bad),
                  warmup = number(argv[4], 1000, &bad), iterations = number(argv[5], 1000, &bad);
    if (bad || !rows)
        return fail("usage", "invalid ROWS, MODE, WARMUP or ITERATIONS");
    struct columnar_run run = {.bench = {.has_size = true, .input_size = (uint32_t)rows, .invariant = -1},
                               .mode = (uint32_t)mode, .warmup = (uint32_t)warmup,
                               .iterations = (uint32_t)iterations};
    run.elapsed = calloc(iterations + 1, sizeof *run.elapsed);
    run.counts = calloc(iterations + 1, sizeof *run.counts);
    run.totals = calloc(iterations + 1, sizeof *run.totals);
    run.digests = calloc(iterations + 1, sizeof *run.digests);
    if (!run.elapsed || !run.counts || !run.totals || !run.digests)
        return fail("oom", "result arrays");
    bench_t *b = &run.bench;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl)
        return fail("dlopen", "cannot load cell");
    const char *why = NULL;
    if (!load_cell(b, dl, &why))
        return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, columnar_thread, &run, NULL);
    if (rc)
        return fail("thread", strerror(rc));
    if (b->error)
        return fail(b->error, b->detail);
    static const char *names[] = {"filter", "aggregate", "join"};
    printf("{\"rows\":%lu,\"mode\":\"%s\",\"generate_ns\":%" PRIu64, rows, names[mode], run.generate_ns);
    const char *fields[] = {"elapsed_ns", "counts", "totals", "digests"};
    for (int f = 0; f < 4; f++) {
        printf(",\"%s\":[", fields[f]);
        for (uint32_t k = 0; k < run.iterations; k++) {
            uint64_t v = f == 0 ? run.elapsed[k] : f == 1 ? run.counts[k] : f == 2 ? run.totals[k] : run.digests[k];
            printf("%s%" PRIu64, k ? "," : "", v);
        }
        putchar(']');
    }
    puts("}");
    zorn_resources_destroy(&b->resources);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    free(run.elapsed), free(run.counts), free(run.totals), free(run.digests);
    dlclose(dl);
    return 0;
}
