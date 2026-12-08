/* Run the real compiled cell with a supplied Bytes field and count domain growths. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>
#include <limits.h>

static size_t growths;
static void count_bytes_grow(zorn_ctx_t *ctx, zorn_bytes_t *bytes, uint32_t site)
{
    ++growths;
    api_bytes_grow(ctx, bytes, site);
}

typedef struct {
    bench_t b;
    unsigned char *input;
    size_t input_len;
    uint32_t operation;
    unsigned long warmup, samples;
    uint64_t *ns;
    size_t *allocations;
    uint64_t checksum;
    bool accepted, ok;
} text_bench_t;

static void *field(bench_t *b, const char *name, uint32_t kind)
{
    const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
    if (st->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < st->count; ++i) {
        const zorn_field_desc_t *f = &st->fields[i];
        if (!strcmp(f->name, name) && b->d->types[f->type].kind == kind)
            return (unsigned char *)b->state + f->offset;
    }
    return NULL;
}

static void *text_thread(void *arg)
{
    text_bench_t *m = arg;
    bench_t *b = &m->b;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    zorn_bytes_t *input = field(b, "input", ZORN_K_BYTES);
    uint32_t *op = field(b, "operation", ZORN_K_U32);
    uint64_t *checksum = field(b, "checksum", ZORN_K_U64);
    bool *accepted = field(b, "accepted", ZORN_K_BOOL);
    if (!input || !op || !checksum || !accepted) goto done;
    if (m->input_len && !zorn_bytes_reserve_exact_in(b->domain, input, (uint32_t)m->input_len)) goto done;
    if (m->input_len) memcpy(input->data, m->input, m->input_len);
    input->len = (uint32_t)m->input_len;
    *op = m->operation;
    for (unsigned long i = 0; i < m->warmup + m->samples; ++i) {
        growths = 0;
        uint64_t start = now_ns();
        if (!guarded(b, guard, call_step, "text step")) goto done;
        uint64_t elapsed = now_ns() - start;
        if (i == 0) {
            m->checksum = *checksum;
            m->accepted = *accepted;
        } else if (m->checksum != *checksum || m->accepted != *accepted) goto done;
        if (i >= m->warmup) {
            m->ns[i - m->warmup] = elapsed;
            m->allocations[i - m->warmup] = growths;
        }
    }
    m->ok = true;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

static bool number(const char *text, unsigned long *value)
{
    char *end;
    errno = 0;
    *value = strtoul(text, &end, 10);
    return !errno && *text && !*end;
}

int main(int argc, char **argv)
{
    if (argc != 6) return 2;
    unsigned long op, warmup, samples;
    if (!number(argv[3], &op) || op > 5 || !number(argv[4], &warmup) ||
        !number(argv[5], &samples) || !samples || warmup > ULONG_MAX - samples) return 2;
    text_bench_t m = {.operation = (uint32_t)op, .warmup = warmup, .samples = samples};
    FILE *f = fopen(argv[2], "rb");
    if (!f || fseek(f, 0, SEEK_END)) return 2;
    long n = ftell(f);
    if (n < 0 || (unsigned long)n > UINT32_MAX || fseek(f, 0, SEEK_SET)) return 2;
    m.input_len = (size_t)n;
    m.input = malloc(m.input_len ? m.input_len : 1);
    m.ns = calloc(samples, sizeof(*m.ns));
    m.allocations = calloc(samples, sizeof(*m.allocations));
    if (!m.input || !m.ns || !m.allocations || fread(m.input, 1, m.input_len, f) != m.input_len || fclose(f)) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    m.b.api.bytes_grow = count_bytes_grow;
    int rc = zorn_host_run_cell_thread(0, text_thread, &m, NULL);
    if (rc || !m.ok) {
        fprintf(stderr, "text cell failed: %s %s\n", m.b.error ? m.b.error : "", m.b.detail);
        return 2;
    }
    printf("{\"accepted\":%s,\"checksum\":%" PRIu64 ",\"ns_per_step\":[", m.accepted ? "true" : "false", m.checksum);
    for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", m.ns[i]);
    printf("],\"domain_growths\":[");
    for (unsigned long i = 0; i < samples; ++i) printf("%s%zu", i ? "," : "", m.allocations[i]);
    puts("]}");
    zorn_resources_destroy(&m.b.resources);
    zorn_domain_destroy(m.b.domain);
    free(m.b.imports);
    free(m.input);
    free(m.ns);
    free(m.allocations);
    dlclose(dl);
    return 0;
}
