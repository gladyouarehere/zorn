/* Reuse the production-runtime benchmark host, including its guard and API. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>

typedef struct {
    bench_t b;
    unsigned long warmup, samples;
    uint64_t expected;
    uint64_t *times, *releases;
    size_t retained_bytes, transient_bytes;
    bool ok;
} memory_bench_t;

static bool memory_check(bench_t *b, uint64_t expected)
{
    char value[64];
    return cell_result(b, value, sizeof value) && strtoull(value, NULL, 10) == expected;
}

static bool memory_step(bench_t *b, zorn_guard_t *guard, uint64_t expected)
{
    return cell_start(b, guard) && guarded(b, guard, call_step, "memory step") && memory_check(b, expected);
}

static bool checkpoint(const char *phase, uint64_t checksum, size_t bytes)
{
    printf("{\"phase\":\"%s\",\"checksum\":%" PRIu64 ",\"domain_bytes\":%zu}\n", phase, checksum, bytes);
    fflush(stdout);
    return getchar() == '\n';
}

static void *memory_thread(void *arg)
{
    memory_bench_t *m = arg;
    bench_t *b = &m->b;
    zorn_guard_t *g = zorn_guard_create(&b->ctx, 0);
    if (!g) return NULL;
    zorn_domain_t *retained_domain = b->domain;
    if (!memory_step(b, g, m->expected)) goto done;
    void *retained_state = b->state;
    m->retained_bytes = zorn_domain_bytes(retained_domain);
    if (!checkpoint("retained", m->expected, m->retained_bytes)) goto done;

    b->domain = zorn_domain_create(0);
    b->hctx.domain = b->domain;
    if (!b->domain || !memory_step(b, g, m->expected)) goto done;
    m->transient_bytes = zorn_domain_bytes(b->domain);
    if (!checkpoint("transient", m->expected, m->transient_bytes)) goto done;
    zorn_domain_destroy(b->domain);
    b->domain = NULL;

    for (unsigned long i = 0; i < m->warmup + m->samples; i++) {
        uint64_t start = now_ns();
        b->domain = zorn_domain_create(0);
        b->hctx.domain = b->domain;
        if (!b->domain || !memory_step(b, g, m->expected)) goto done;
        uint64_t release_start = now_ns();
        zorn_domain_destroy(b->domain);
        b->domain = NULL;
        uint64_t end = now_ns();
        if (i >= m->warmup) {
            m->times[i - m->warmup] = end - start;
            m->releases[i - m->warmup] = end - release_start;
        }
    }
    b->domain = retained_domain;
    b->hctx.domain = retained_domain;
    b->state = retained_state;
    if (!guarded(b, g, call_step, "retained validation") || !memory_check(b, m->expected)) goto done;
    m->ok = true;
done:
    if (b->domain && b->domain != retained_domain) zorn_domain_destroy(b->domain);
    b->domain = retained_domain;
    b->hctx.domain = retained_domain;
    zorn_guard_destroy(g);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 5) return 2;
    memory_bench_t m = {0};
    bench_t *b = &m.b;
    b->has_size = true;
    b->input_size = (uint32_t)strtoul(argv[2], NULL, 10);
    m.expected = UINT64_C(3) * b->input_size;
    m.warmup = strtoul(argv[3], NULL, 10);
    m.samples = strtoul(argv[4], NULL, 10);
    if (!b->input_size || !m.samples) return 2;
    m.times = calloc(m.samples, sizeof(*m.times));
    m.releases = calloc(m.samples, sizeof(*m.releases));
    if (!m.times || !m.releases) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    int rc = zorn_host_run_cell_thread(0, memory_thread, &m, NULL);
    if (rc || !m.ok) {
        fprintf(stderr, "memory cell failed: %s %s\n", b->error ? b->error : "", b->detail);
        return 2;
    }
    printf("{\"checksum\":%" PRIu64 ",\"cycle_ns\":[", m.expected);
    for (unsigned long i = 0; i < m.samples; i++) printf("%s%" PRIu64, i ? "," : "", m.times[i]);
    printf("],\"release_ns\":[");
    for (unsigned long i = 0; i < m.samples; i++) printf("%s%" PRIu64, i ? "," : "", m.releases[i]);
    puts("]}");
    zorn_resources_destroy(&b->resources);
    zorn_domain_destroy(b->domain);
    free(b->imports);
    free(m.times);
    free(m.releases);
    dlclose(dl);
    return 0;
}
