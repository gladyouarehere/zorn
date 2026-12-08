/* Run the real compiled cell with a supplied Bytes field and count domain growths.
 *
 *   text-host CELL.so INPUT OP WARMUP SAMPLES [MODE]
 *
 * Without MODE the output is the benchmark result used by text_bench.py. The
 * diagnostic modes of attribution.py (validate operation only) add per-invocation
 * minor page faults, read outside the timed window:
 *   fresh          the real cell, as without MODE;
 *   fresh-timed    the real cell, timing every growth and destroy call it makes;
 *   retained       the real cell, but the host keeps the String buffer the step
 *                  destroys and returns it on the next growth from capacity 0;
 *   validate-only  host code: zorn_utf8_valid_prefix on the input, no String;
 *   copy-only      host code: zorn_string_push_raw of the input into a retained,
 *                  cleared buffer, no validation;
 *   copy-fresh     host code: one exact-size domain allocation, zorn_string_push_raw
 *                  of the input into it and its destruction, the allocation and
 *                  destroy calls timed; no validation. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include "zorn_rt.h"

#include <errno.h>
#include <limits.h>
#include <sys/resource.h>

enum { MODE_BENCH, MODE_FRESH, MODE_FRESH_TIMED, MODE_RETAINED, MODE_VALIDATE_ONLY, MODE_COPY_ONLY, MODE_COPY_FRESH };
static const char *const mode_names[] = {"", "fresh", "fresh-timed", "retained", "validate-only", "copy-only",
                                         "copy-fresh"};

static int mode;
static size_t growths, destroys;
static uint64_t grow_ns, destroy_ns;
static zorn_bytes_t retained; /* retained mode: one domain block between steps */

static void count_bytes_grow(zorn_ctx_t *ctx, zorn_bytes_t *bytes, uint32_t site)
{
    if (mode == MODE_RETAINED && !bytes->cap && retained.data) {
        /* Not a domain growth. Valid for bytes_grow: the capacity exceeds the length (0). */
        bytes->data = retained.data;
        bytes->cap = retained.cap;
        retained = (zorn_bytes_t){0};
        return;
    }
    ++growths;
    if (mode != MODE_FRESH_TIMED) {
        api_bytes_grow(ctx, bytes, site);
        return;
    }
    uint64_t start = now_ns();
    api_bytes_grow(ctx, bytes, site);
    grow_ns += now_ns() - start;
}

static void count_bytes_destroy(zorn_ctx_t *ctx, zorn_bytes_t *bytes)
{
    if (bytes->data) ++destroys;
    if (mode == MODE_RETAINED && bytes->data && !retained.data) {
        retained = (zorn_bytes_t){.data = bytes->data, .cap = bytes->cap};
        *bytes = (zorn_bytes_t){0};
        return;
    }
    if (mode != MODE_FRESH_TIMED) {
        api_bytes_destroy(ctx, bytes);
        return;
    }
    uint64_t start = now_ns();
    api_bytes_destroy(ctx, bytes);
    destroy_ns += now_ns() - start;
}

typedef struct {
    bench_t b;
    unsigned char *input;
    size_t input_len;
    uint32_t operation;
    unsigned long warmup, samples;
    uint64_t *ns;
    size_t *allocations;
    size_t *destroy_counts;
    uint64_t *grow_ns, *destroy_ns;
    long *minor_faults;
    zorn_bytes_t *input_field, copy;
    uint64_t host_checksum;
    bool host_accepted;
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

static long minor_faults(void)
{
    struct rusage u;
    return getrusage(RUSAGE_THREAD, &u) ? -1 : u.ru_minflt;
}

/* Host-side controls. They run under the same guard and context as the cell step. */
static void call_validate_only(zorn_ctx_t *ctx, void *arg)
{
    text_bench_t *m = (text_bench_t *)arg;
    const zorn_bytes_t *in = m->input_field;
    bool ok = zorn_utf8_valid_prefix(ctx, in->data, in->len, 0) == in->len;
    m->host_accepted = ok;
    m->host_checksum = ok ? in->len : 0;
}

static void call_copy_only(zorn_ctx_t *ctx, void *arg)
{
    text_bench_t *m = (text_bench_t *)arg;
    zorn_string_clear(&m->copy);
    zorn_string_push_raw(ctx, &m->copy, m->input_field->data, m->input_field->len, 0);
    m->host_accepted = true;
    m->host_checksum = m->copy.len;
}

static void call_copy_fresh(zorn_ctx_t *ctx, void *arg)
{
    text_bench_t *m = (text_bench_t *)arg;
    const zorn_bytes_t *in = m->input_field;
    zorn_bytes_t s;
    uint64_t start = now_ns();
    if (!zorn_bytes_reserve_exact_in(m->b.domain, &s, in->len)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, 0);
    grow_ns += now_ns() - start;
    growths += s.data != NULL;
    zorn_string_push_raw(ctx, &s, in->data, in->len, 0);
    m->host_accepted = true;
    m->host_checksum = s.len;
    start = now_ns();
    destroys += s.data != NULL;
    zorn_bytes_destroy_in(m->b.domain, &s);
    destroy_ns += now_ns() - start;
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
    m->input_field = input;
    bool host = mode >= MODE_VALIDATE_ONLY;
    zorn_guard_fn fn = mode == MODE_VALIDATE_ONLY ? call_validate_only : mode == MODE_COPY_ONLY ? call_copy_only :
                       mode == MODE_COPY_FRESH ? call_copy_fresh : call_step;
    /* The guard passes &m->b, the first member, so the host controls can recover m. */
    for (unsigned long i = 0; i < m->warmup + m->samples; ++i) {
        growths = destroys = 0;
        grow_ns = destroy_ns = 0;
        long faults = mode ? minor_faults() : 0;
        uint64_t start = now_ns();
        if (!guarded(b, guard, fn, "text step")) goto done;
        uint64_t elapsed = now_ns() - start;
        long faults_after = mode ? minor_faults() : 0;
        bool now_accepted = host ? m->host_accepted : *accepted;
        uint64_t now_checksum = host ? m->host_checksum : *checksum;
        if (i == 0) {
            m->checksum = now_checksum;
            m->accepted = now_accepted;
        } else if (m->checksum != now_checksum || m->accepted != now_accepted) goto done;
        if (i >= m->warmup) {
            size_t k = i - m->warmup;
            m->ns[k] = elapsed;
            m->allocations[k] = growths;
            m->destroy_counts[k] = destroys;
            m->grow_ns[k] = grow_ns;
            m->destroy_ns[k] = destroy_ns;
            m->minor_faults[k] = faults < 0 || faults_after < 0 ? -1 : faults_after - faults;
        }
    }
    m->ok = true;
done:
    if (m->copy.data) zorn_bytes_destroy_in(b->domain, &m->copy);
    if (retained.data) zorn_bytes_destroy_in(b->domain, &retained);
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
    if (argc != 6 && argc != 7) return 2;
    unsigned long op, warmup, samples;
    if (!number(argv[3], &op) || op > 5 || !number(argv[4], &warmup) ||
        !number(argv[5], &samples) || !samples || warmup > ULONG_MAX - samples) return 2;
    if (argc == 7) {
        for (mode = MODE_FRESH; mode <= MODE_COPY_FRESH && strcmp(argv[6], mode_names[mode]); ++mode) {}
        if (mode > MODE_COPY_FRESH) return 2;
        /* The diagnostics attribute owned String construction in validate; retained
         * capacity needs a warm step to retain a buffer. */
        if (op != 0 || ((mode == MODE_RETAINED || mode == MODE_COPY_ONLY) && !warmup)) return 2;
    }
    text_bench_t m = {.operation = (uint32_t)op, .warmup = warmup, .samples = samples};
    FILE *f = fopen(argv[2], "rb");
    if (!f || fseek(f, 0, SEEK_END)) return 2;
    long n = ftell(f);
    if (n < 0 || (unsigned long)n > UINT32_MAX || fseek(f, 0, SEEK_SET)) return 2;
    m.input_len = (size_t)n;
    m.input = malloc(m.input_len ? m.input_len : 1);
    m.ns = calloc(samples, sizeof(*m.ns));
    m.allocations = calloc(samples, sizeof(*m.allocations));
    m.destroy_counts = calloc(samples, sizeof(*m.destroy_counts));
    m.grow_ns = calloc(samples, sizeof(*m.grow_ns));
    m.destroy_ns = calloc(samples, sizeof(*m.destroy_ns));
    m.minor_faults = calloc(samples, sizeof(*m.minor_faults));
    if (!m.input || !m.ns || !m.allocations || !m.destroy_counts || !m.grow_ns || !m.destroy_ns || !m.minor_faults || fread(m.input, 1, m.input_len, f) != m.input_len || fclose(f)) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    m.b.api.bytes_grow = count_bytes_grow;
    if (mode) m.b.api.bytes_destroy = count_bytes_destroy;
    int rc = zorn_host_run_cell_thread(0, text_thread, &m, NULL);
    if (rc || !m.ok) {
        fprintf(stderr, "text cell failed: %s %s\n", m.b.error ? m.b.error : "", m.b.detail);
        return 2;
    }
    printf("{\"accepted\":%s,\"checksum\":%" PRIu64 ",\"ns_per_step\":[", m.accepted ? "true" : "false", m.checksum);
    for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", m.ns[i]);
    printf("],\"domain_growths\":[");
    for (unsigned long i = 0; i < samples; ++i) printf("%s%zu", i ? "," : "", m.allocations[i]);
    if (mode) {
        printf("],\"mode\":\"%s\",\"destroys\":[", mode_names[mode]);
        for (unsigned long i = 0; i < samples; ++i) printf("%s%zu", i ? "," : "", m.destroy_counts[i]);
        printf("],\"minor_faults\":[");
        for (unsigned long i = 0; i < samples; ++i) printf("%s%ld", i ? "," : "", m.minor_faults[i]);
        if (mode == MODE_FRESH_TIMED || mode == MODE_COPY_FRESH) {
            printf("],\"grow_ns\":[");
            for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", m.grow_ns[i]);
            printf("],\"destroy_ns\":[");
            for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", m.destroy_ns[i]);
        }
    }
    puts("]}");
    zorn_resources_destroy(&m.b.resources);
    zorn_domain_destroy(m.b.domain);
    free(m.b.imports);
    free(m.input);
    free(m.ns);
    free(m.allocations);
    free(m.destroy_counts);
    free(m.grow_ns);
    free(m.destroy_ns);
    free(m.minor_faults);
    dlclose(dl);
    return 0;
}
