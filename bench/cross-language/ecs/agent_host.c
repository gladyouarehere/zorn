/* Reuse the guarded cell thread, loader, clock and state inspection. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

struct ecs_run {
    bench_t bench;
    double dt;
    unsigned long size;
    uint64_t *frames;
};

static void ecs_step(zorn_ctx_t *ctx, void *arg)
{
    /* bench is the first member. guarded passes its address to the callback. */
    struct ecs_run *run = arg;
    run->bench.d->step(ctx, run->bench.state, run->dt);
}

static void *ecs_thread(void *arg)
{
    struct ecs_run *run = arg;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) {
        b->error = "cannot arm guard";
        return NULL;
    }
    if (!cell_start(b, guard)) goto done;
    run->dt = (double)run->size;
    if (!guarded(b, guard, ecs_step, "populate")) goto done;
    run->dt = 1.0;
    for (unsigned long i = 0; i < b->warmup; ++i)
        if (!guarded(b, guard, ecs_step, "warmup frame")) goto done;
    for (unsigned long i = 0; i < b->samples; ++i) {
        uint64_t start = now_ns();
        if (!guarded(b, guard, ecs_step, "timed frame")) goto done;
        run->frames[i] = now_ns() - start;
    }
    run->dt = 0.0;
    if (guarded(b, guard, ecs_step, "checksum") && !cell_result(b, b->result, sizeof b->result))
        b->error = "missing checksum";
done:
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 5) return fail("usage", "agent_host CELL.so ENTITIES WARMUP TICKS");
    struct ecs_run run = {.bench = {.invariant = -1}};
    bench_t *b = &run.bench;
    unsigned long *const args[] = {&run.size, &b->warmup, &b->samples};
    for (int i = 0; i < 3; ++i) {
        char *end;
        *args[i] = strtoul(argv[i + 2], &end, 10);
        if (end == argv[i + 2] || *end || *args[i] > 1000000)
            return fail("usage", "invalid count");
    }
    if (run.size < 1024 || !b->samples || b->samples + b->warmup > 1000000)
        return fail("usage", "invalid count");
    run.frames = calloc(b->samples, sizeof *run.frames);
    if (!run.frames) return fail("alloc", "frame times");
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) return fail("dlopen", "cannot load cell");
    const char *why = NULL;
    if (!load_cell(b, dl, &why)) return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, ecs_thread, &run, NULL);
    if (rc) return fail("thread", strerror(rc));
    if (b->error) return fail(b->error, b->detail);
    printf("%016" PRIx64 "\n", (uint64_t)strtoull(b->result, NULL, 10));
    for (unsigned long i = 0; i < b->samples; ++i) printf("%" PRIu64 "\n", run.frames[i]);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    free(run.frames);
    dlclose(dl);
    return 0;
}
