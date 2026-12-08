/* Run the compiled Havlak cell and count its allocation-domain traffic.
 *
 *   havlak_host CELL.so INNER WARMUP SAMPLES
 *
 * This reuses the production-runtime benchmark host (bench/harness/bench_host.c).
 * The cell runs on a cell thread, every step under zorn_guard_run, exactly as in
 * `bench_host step`. The state's u32 `size` field receives INNER after init, and
 * each step is one AWFY invocation: LoopTesterApp().main(INNER, 50, 10, 10, 5).
 * WARMUP untimed steps run first, then SAMPLES timed steps. Every step's checksum
 * (loops * 2^32 + nodes) is cleared beforehand and checked against the upstream
 * oracle afterwards.
 *
 * The executable is linked with
 *   -Wl,--wrap=zorn_domain_alloc,--wrap=zorn_domain_realloc,--wrap=zorn_domain_free,--wrap=mmap,--wrap=munmap
 * so each sample also reports, for the duration of its step:
 *   - the domain allocator calls the runtime made on the cell's behalf,
 *   - the bytes those calls requested,
 *   - the kernel mapping calls behind them (every domain block is its own mapping),
 *   - the peaks of live domain bytes and mapped bytes above the step's start.
 * The counters are plain increments next to system calls, and stay enabled during
 * timing, like the native allocator counters of the comparison programs.
 *
 * Prints exactly one JSON object on stdout on success; on failure, prints a message
 * on stderr and exits with status 2. */
#define main bench_original_main
#include "../harness/bench_host.c"
#undef main

#include <errno.h>
#include <limits.h>
#include <sys/mman.h>

typedef struct {
    uint64_t alloc_calls, realloc_calls, free_calls, requested_bytes, mmap_calls, munmap_calls;
    uint64_t peak_live_bytes, peak_mapped_bytes;
} havlak_counts_t;

static havlak_counts_t counted;
static zorn_domain_t *observed;          /* the cell's domain while a step runs, else NULL */
static uint64_t live_base, mapped, mapped_base;

static void note_live(zorn_domain_t *domain)
{
    if (domain != observed) return;
    uint64_t live = zorn_domain_bytes(domain);
    if (live > live_base && live - live_base > counted.peak_live_bytes) counted.peak_live_bytes = live - live_base;
}

void *__real_zorn_domain_alloc(zorn_domain_t *, size_t, size_t);
void *__real_zorn_domain_realloc(zorn_domain_t *, void *, size_t, size_t);
void __real_zorn_domain_free(zorn_domain_t *, void *);
void *__real_mmap(void *, size_t, int, int, int, off_t);
int __real_munmap(void *, size_t);
void *__wrap_zorn_domain_alloc(zorn_domain_t *, size_t, size_t);
void *__wrap_zorn_domain_realloc(zorn_domain_t *, void *, size_t, size_t);
void __wrap_zorn_domain_free(zorn_domain_t *, void *);
void *__wrap_mmap(void *, size_t, int, int, int, off_t);
int __wrap_munmap(void *, size_t);

void *__wrap_zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align)
{
    ++counted.alloc_calls;
    counted.requested_bytes += size;
    void *result = __real_zorn_domain_alloc(domain, size, align);
    note_live(domain);
    return result;
}

void *__wrap_zorn_domain_realloc(zorn_domain_t *domain, void *ptr, size_t size, size_t align)
{
    ++counted.realloc_calls;
    counted.requested_bytes += size;
    void *result = __real_zorn_domain_realloc(domain, ptr, size, align);
    note_live(domain);
    return result;
}

void __wrap_zorn_domain_free(zorn_domain_t *domain, void *ptr)
{
    ++counted.free_calls;
    __real_zorn_domain_free(domain, ptr);
}

void *__wrap_mmap(void *addr, size_t len, int prot, int flags, int fd, off_t off)
{
    void *result = __real_mmap(addr, len, prot, flags, fd, off);
    if (result != MAP_FAILED) {
        ++counted.mmap_calls;
        mapped += len;
        if (mapped > mapped_base && mapped - mapped_base > counted.peak_mapped_bytes)
            counted.peak_mapped_bytes = mapped - mapped_base;
    }
    return result;
}

int __wrap_munmap(void *addr, size_t len)
{
    int result = __real_munmap(addr, len);
    if (!result) {
        ++counted.munmap_calls;
        mapped = mapped >= len ? mapped - len : 0;
    }
    return result;
}

/* Upstream Havlak.verifyResult: loops for each supported inner-iteration count. */
static const struct { uint32_t inner; uint64_t loops; } oracle[] = {
    {15000, 46602}, {1500, 6102}, {150, 2052}, {15, 1647}, {1, 1605},
};
enum { ORACLE_NODES = 5213 };

typedef struct {
    bench_t b;
    unsigned long warmup, samples;
    uint64_t expected, first, last;
    uint64_t *ns;
    havlak_counts_t *counts;
    bool ok;
} havlak_bench_t;

static uint64_t *checksum_field(bench_t *b)
{
    const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
    if (st->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < st->count; ++i) {
        const zorn_field_desc_t *f = &st->fields[i];
        if (!strcmp(f->name, "checksum") && b->d->types[f->type].kind == ZORN_K_U64)
            return (uint64_t *)(void *)((unsigned char *)b->state + f->offset);
    }
    return NULL;
}

static void *havlak_thread(void *arg)
{
    havlak_bench_t *h = arg;
    bench_t *b = &h->b;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    uint64_t *checksum = checksum_field(b);
    if (!checksum) {
        b->error = "the state has no u64 field named checksum";
        goto done;
    }
    for (unsigned long i = 0; i < h->warmup + h->samples; ++i) {
        *checksum = 0;
        counted = (havlak_counts_t){0};
        observed = b->domain;
        live_base = zorn_domain_bytes(b->domain);
        mapped_base = mapped;
        uint64_t start = now_ns();
        bool ok = guarded(b, guard, call_step, "havlak step");
        uint64_t elapsed = now_ns() - start;
        observed = NULL;
        havlak_counts_t sample = counted;
        if (!ok) goto done;
        if (*checksum != h->expected) {
            b->error = "oracle mismatch";
            snprintf(b->detail, sizeof b->detail, "step %lu returned %" PRIu64 ", expected %" PRIu64,
                     i, *checksum, h->expected);
            goto done;
        }
        if (i == 0) h->first = *checksum;
        h->last = *checksum;
        if (i >= h->warmup) {
            h->ns[i - h->warmup] = elapsed;
            h->counts[i - h->warmup] = sample;
        }
    }
    h->ok = true;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

static bool number(const char *text, unsigned long *value)
{
    char *end;
    errno = 0;
    *value = strtoul(text, &end, 10);
    return !errno && *text >= '0' && *text <= '9' && !*end;
}

int main(int argc, char **argv)
{
    unsigned long inner, warmup, samples;
    if (argc != 5 || !number(argv[2], &inner) || !number(argv[3], &warmup) || !number(argv[4], &samples) ||
        !samples || warmup > ULONG_MAX - samples || samples > SIZE_MAX / sizeof(havlak_counts_t)) {
        fputs("usage: havlak_host CELL.so INNER WARMUP SAMPLES (SAMPLES >= 1)\n", stderr);
        return 2;
    }
    havlak_bench_t h = {.warmup = warmup, .samples = samples};
    for (size_t i = 0; i < sizeof oracle / sizeof oracle[0]; ++i)
        if (oracle[i].inner == inner) h.expected = oracle[i].loops * UINT64_C(4294967296) + ORACLE_NODES;
    if (!h.expected) {
        fprintf(stderr, "no Havlak verification result for %lu inner iterations\n", inner);
        return 2;
    }
    h.b.has_size = true;
    h.b.input_size = (uint32_t)inner;
    h.ns = calloc(samples, sizeof *h.ns);
    h.counts = calloc(samples, sizeof *h.counts);
    if (!h.ns || !h.counts) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) {
        fprintf(stderr, "dlopen: %s\n", dlerror());
        return 2;
    }
    const char *why = NULL;
    if (!load_cell(&h.b, dl, &why)) {
        fprintf(stderr, "load: %s\n", why);
        return 2;
    }
    int rc = zorn_host_run_cell_thread(0, havlak_thread, &h, NULL);
    if (rc || !h.ok) {
        fprintf(stderr, "havlak cell failed: %s %s\n", h.b.error ? h.b.error : "", h.b.detail);
        return 2;
    }
    printf("{\"result\":%" PRIu64 ",\"result_final\":%" PRIu64 ",\"ns_per_step\":[", h.first, h.last);
    for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", h.ns[i]);
    printf("],\"allocations\":[");
    for (unsigned long i = 0; i < samples; ++i) {
        const havlak_counts_t *c = &h.counts[i];
        printf("%s{\"alloc_calls\":%" PRIu64 ",\"realloc_calls\":%" PRIu64 ",\"free_calls\":%" PRIu64
               ",\"requested_bytes\":%" PRIu64 ",\"mmap_calls\":%" PRIu64 ",\"munmap_calls\":%" PRIu64
               ",\"peak_live_bytes\":%" PRIu64 ",\"peak_mapped_bytes\":%" PRIu64 "}",
               i ? "," : "", c->alloc_calls, c->realloc_calls, c->free_calls, c->requested_bytes,
               c->mmap_calls, c->munmap_calls, c->peak_live_bytes, c->peak_mapped_bytes);
    }
    puts("]}");
    zorn_resources_destroy(&h.b.resources);
    zorn_domain_destroy(h.b.domain);
    free(h.b.imports);
    free(h.ns);
    free(h.counts);
    dlclose(dl);
    return 0;
}
