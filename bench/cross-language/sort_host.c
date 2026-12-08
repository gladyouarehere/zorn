/* Reuse the production guard, domain and descriptor setup of the steady host.
 * Setup and verification run outside the timer for every invocation. */
#define main zorn_steady_bench_main
#include "../harness/bench_host.c"
#undef main

#include <errno.h>

struct sort_run {
    bench_t bench;
    unsigned long warmup;
    uint64_t expected;
};

static void *sort_thread(void *argument)
{
    struct sort_run *run = argument;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) { b->error = "cannot arm guard"; return NULL; }
    if (!cell_start(b, guard)) goto done;
    for (unsigned long i = 0; i < run->warmup + b->samples; i++) {
        if (!guarded(b, guard, call_step, "setup")) goto done;
        uint64_t start = now_ns();
        if (!guarded(b, guard, call_step, "kernel")) goto done;
        uint64_t elapsed = now_ns() - start;
        if (!guarded(b, guard, call_step, "verification")) goto done;
        char result[64], *end;
        if (!cell_result(b, result, sizeof result)) { b->error = "missing checksum"; goto done; }
        errno = 0;
        unsigned long long value = strtoull(result, &end, 10);
        if (errno || *end || value != run->expected) {
            b->error = "checksum mismatch";
            snprintf(b->detail, sizeof b->detail, "got %s expected %" PRIu64, result, run->expected);
            goto done;
        }
        if (i >= run->warmup) b->ns[i - run->warmup] = (double)elapsed;
    }
done:
    zorn_guard_destroy(guard);
    return NULL;
}

static bool number(const char *text, uint64_t *result)
{
    char *end;
    errno = 0;
    unsigned long long value = strtoull(text, &end, 10);
    if (errno || !*text || *end || *text == '-') return false;
    *result = (uint64_t)value;
    return true;
}

int main(int argc, char **argv)
{
    if (argc != 6) return fail("usage", "sort_host SO CONFIG WARMUP SAMPLES EXPECTED");
    uint64_t config, warmup, samples, expected;
    if (!number(argv[2], &config) || !number(argv[3], &warmup) ||
        !number(argv[4], &samples) || !number(argv[5], &expected) ||
        !config || config > UINT32_MAX || warmup > 10000 || !samples || samples > 10000)
        return fail("usage", "invalid run configuration");
    struct sort_run run = {.bench = {.has_size = true, .input_size = (uint32_t)config,
                                     .samples = (unsigned long)samples, .invariant = -1},
                           .warmup = (unsigned long)warmup, .expected = expected};
    bench_t *b = &run.bench;
    b->ns = calloc((size_t)samples, sizeof *b->ns);
    if (!b->ns) return fail("alloc", "samples");
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) return fail("dlopen", "cannot load cell");
    const char *why = NULL;
    if (!load_cell(b, dl, &why)) return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, sort_thread, &run, NULL);
    if (rc) return fail("thread", strerror(rc));
    if (b->error) return fail(b->error, b->detail);
    printf("{\"checksum\":\"%" PRIu64 "\",\"ns_per_step\":", expected);
    print_ns(b->ns, (size_t)samples);
    puts("}");
    zorn_resources_destroy(&b->resources);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    free(b->ns);
    dlclose(dl);
    return 0;
}
