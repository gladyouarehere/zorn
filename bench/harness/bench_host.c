/* bench_host: the in-process measurement harness of the steady-state benchmarks (tk-fe5ae0).
 *
 *   bench_host step  CELL.so --steps N --samples K [--warmup W] [--validate V] [--post-validate P] [--size N] [--pmu]
 *   bench_host domain CELL.so --steps N --samples K [--warmup W] [--validate V]
 *   bench_host ref   REF.so  --steps N --samples K [--warmup W] [--validate V] [--size N] [--pmu]
 *   bench_host guard CELL.so --calls N --samples K [--freq-file PATH]
 *   bench_host clone CELL.so --runs R
 *
 * Adapted from compiler/crates/zorn-codegen-c/tests/harness/mini_host.c. Everything runs on a
 * cell thread with a fixed stack mapping (zorn_host_run_cell_thread), as in the host.
 *
 * step:  loads a cell, implements zorn_host_api_t with the runtime's guard and allocation
 *        domain, runs init and the invariants under zorn_guard_run, then exactly V steps
 *        (default 3) and reads the state field "checksum" (u64 or f64): that is the validated
 *        "result". Then W warm-up steps and K samples of N steps, each step called through
 *        zorn_guard_run with no deadline, exactly as the host's hot path (DESIGN.md §7.2).
 *        P further untimed steps can inspect the resulting state after measurement.
 * domain: like step, but create and initialize a fresh domain for each invocation and
 *         destroy it inside the timer. The checksum is read before destroying the domain.
 * ref:   the same protocol for a hand-written C reference (bench/ref/bench_ref.h), whose
 *        step is called directly through the function pointer the shared object returns.
 * guard: one warm-up batch, then K batches of N guarded calls of the empty step. CPU time
 *        excludes descheduling; wall time includes it. Optional telemetry: user-core cycle
 *        counts over each batch, and --freq-file sampled at the endpoint (not an average).
 * clone: runs init, then R times: a fresh allocation domain, the root state allocated in it,
 *        and zorn_reflect_clone of the live state timed alone; reports the clone domain's bytes
 *        (zorn_domain_bytes) and checks that the clone has the same content as the source.
 *
 * Prints one JSON result on stdout, {"error": ...} with exit status 2 on failure.
 * With step --report-first, it also emits a flushed line after the first validated step. */
#define _GNU_SOURCE
#define _XOPEN_SOURCE 700
#include "zorn_guard.h"
#include "zorn_host.h"
#include "zorn_host_base.h"
#include "zorn_resource.h"
#include "zorn_mem.h"
#include "zorn_platform.h"
#include "zorn_reflect.h"

#include "bench_ref.h"

#include <dlfcn.h>
#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <linux/perf_event.h>
#include <sched.h>
#include <sys/syscall.h>
#if defined(__i386__) || defined(__x86_64__)
#include <cpuid.h>
#endif
#endif

#define DT 0.016

typedef struct { uint64_t value, enabled_ns, running_ns; } counter_t;

enum { EVENT_CYCLES, EVENT_INSTRUCTIONS, EVENT_BRANCHES, EVENT_BRANCH_MISSES,
       EVENT_CACHE_MISSES, EVENT_COUNT };
static const char *const event_names[] = {
    "cycles", "instructions", "branches", "branch_misses", "cache_misses",
};

enum { INSTRUCTIONS, CYCLES, CONDITIONAL_BRANCHES, BRANCH_MISSES,
       L1D_LOADS, L1D_LOAD_MISSES, LLC_LOAD_MISSES, PMU_EVENTS };
static const char *const pmu_names[PMU_EVENTS] = {
    "instructions", "cycles", "conditional_branches", "branch_misses",
    "l1d_loads", "l1d_load_misses", "llc_load_misses",
};
typedef struct { counter_t events[PMU_EVENTS]; } pmu_sample_t;

/* Count only the calling cell thread. Counter access is optional (e.g. VM or perf policy). */
#ifdef __linux__
static int open_user_counter(uint32_t type, uint64_t config)
{
    struct perf_event_attr attr = {
        .type = type, .size = sizeof attr, .config = config,
        .exclude_kernel = 1, .exclude_hv = 1,
        .read_format = PERF_FORMAT_TOTAL_TIME_ENABLED | PERF_FORMAT_TOTAL_TIME_RUNNING,
    };
    return (int)syscall(SYS_perf_event_open, &attr, 0, -1, -1, PERF_FLAG_FD_CLOEXEC);
}

#if defined(__i386__) || defined(__x86_64__)
/* A hybrid CPU exposes the CPUs served by each core PMU as a sysfs CPU list. */
static bool pmu_contains_cpu(const char *path, unsigned cpu)
{
    FILE *f = fopen(path, "r");
    if (!f) return false;
    bool found = false;
    unsigned first, last;
    while (fscanf(f, "%u", &first) == 1) {
        int next = fgetc(f);
        last = first;
        if (next == '-') {
            if (fscanf(f, "%u", &last) != 1) break;
            next = fgetc(f);
        }
        found = first <= cpu && cpu <= last;
        if (found || next != ',') break;
    }
    fclose(f);
    return found;
}

static unsigned hybrid_pmu_type(const char *name, unsigned cpu)
{
    char path[128];
    snprintf(path, sizeof path, "/sys/bus/event_source/devices/%s/cpus", name);
    if (!pmu_contains_cpu(path, cpu)) return 0;
    snprintf(path, sizeof path, "/sys/bus/event_source/devices/%s/type", name);
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    unsigned type = 0;
    if (fscanf(f, "%u", &type) != 1) type = 0;
    fclose(f);
    return type;
}

static uint64_t conditional_branch_config(unsigned *pmu_type)
{
    cpu_set_t affinity;
    int cpu = sched_getcpu();
    if (cpu < 0 || sched_getaffinity(0, sizeof affinity, &affinity) != 0 ||
        CPU_COUNT(&affinity) != 1 || !CPU_ISSET(cpu, &affinity))
        return 0;

    unsigned eax, ebx, ecx, edx;
    if (!__get_cpuid(0, &eax, &ebx, &ecx, &edx)) return 0;
    bool intel = ebx == signature_INTEL_ebx && edx == signature_INTEL_edx && ecx == signature_INTEL_ecx;
    bool amd = ebx == signature_AMD_ebx && edx == signature_AMD_edx && ecx == signature_AMD_ecx;
    if (!__get_cpuid(1, &eax, &ebx, &ecx, &edx)) return 0;
    unsigned family = (eax >> 8) & 0xf;
    if (family == 0xf) family += (eax >> 20) & 0xff;
    unsigned model = ((eax >> 4) & 0xf) | ((eax >> 12) & 0xf0);

    /* AMD Zen through Zen 5: RETIRED_CONDITIONAL_BRANCH_INSTRUCTIONS. */
    if (amd && (family == 0x17 || family == 0x19 || family == 0x1a)) return 0xd1;
    if (!intel || family != 6) return 0;

    unsigned core = hybrid_pmu_type("cpu_core", (unsigned)cpu);
    unsigned atom = hybrid_pmu_type("cpu_atom", (unsigned)cpu);
    unsigned lowpower = hybrid_pmu_type("cpu_lowpower", (unsigned)cpu);
    *pmu_type = core ? core : (atom ? atom : lowpower);
    /* Intel BR_INST_RETIRED.COND (or .CONDITIONAL on older cores). */
    switch (model) {
    case 0x4e: case 0x5e: case 0x55: case 0x8e: case 0x9e: /* Skylake through Coffee Lake */
        return 0x01c4;
    case 0x6a: case 0x6c: case 0x7d: case 0x7e: /* Ice Lake */
        return 0x11c4;
    case 0x97: case 0x9a: case 0xb7: case 0xba: case 0xbf: /* Alder/Raptor Lake */
    case 0xaa: case 0xac: /* Meteor Lake */
    case 0xc5: case 0xc6: /* Arrow Lake */
        if (core) return 0x11c4;
        if (atom || lowpower) return 0x7ec4;
        break;
    }
    return 0;
}
#endif

#define CACHE_READ(cache, result) ((cache) | (PERF_COUNT_HW_CACHE_OP_READ << 8) | ((result) << 16))
#endif

static void open_pmu(int fds[PMU_EVENTS])
{
    for (size_t i = 0; i < PMU_EVENTS; i++) fds[i] = -1;
#ifdef __linux__
    unsigned pmu_type = 0;
#if defined(__i386__) || defined(__x86_64__)
    uint64_t branches = conditional_branch_config(&pmu_type);
    if (branches)
        fds[CONDITIONAL_BRANCHES] = open_user_counter(pmu_type ? pmu_type : PERF_TYPE_RAW, branches);
#endif
    /* Open independently so unsupported events and limited counter slots do not block the rest. */
    uint64_t pmu = (uint64_t)pmu_type << PERF_PMU_TYPE_SHIFT;
    fds[INSTRUCTIONS] = open_user_counter(PERF_TYPE_HARDWARE, pmu | PERF_COUNT_HW_INSTRUCTIONS);
    fds[CYCLES] = open_user_counter(PERF_TYPE_HARDWARE, pmu | PERF_COUNT_HW_CPU_CYCLES);
    fds[BRANCH_MISSES] = open_user_counter(PERF_TYPE_HARDWARE, pmu | PERF_COUNT_HW_BRANCH_MISSES);
    fds[L1D_LOADS] = open_user_counter(PERF_TYPE_HW_CACHE,
        pmu | CACHE_READ(PERF_COUNT_HW_CACHE_L1D, PERF_COUNT_HW_CACHE_RESULT_ACCESS));
    fds[L1D_LOAD_MISSES] = open_user_counter(PERF_TYPE_HW_CACHE,
        pmu | CACHE_READ(PERF_COUNT_HW_CACHE_L1D, PERF_COUNT_HW_CACHE_RESULT_MISS));
    fds[LLC_LOAD_MISSES] = open_user_counter(PERF_TYPE_HW_CACHE,
        pmu | CACHE_READ(PERF_COUNT_HW_CACHE_LL, PERF_COUNT_HW_CACHE_RESULT_MISS));
#endif
}

static int open_user_event(unsigned event, uint32_t pmu_type)
{
#ifdef __linux__
    static const uint64_t configs[EVENT_COUNT] = {
        PERF_COUNT_HW_CPU_CYCLES, PERF_COUNT_HW_INSTRUCTIONS, PERF_COUNT_HW_BRANCH_INSTRUCTIONS,
        PERF_COUNT_HW_BRANCH_MISSES, PERF_COUNT_HW_CACHE_MISSES,
    };
    return open_user_counter(PERF_TYPE_HARDWARE, configs[event] | (uint64_t)pmu_type << PERF_PMU_TYPE_SHIFT);
#else
    (void)event;
    (void)pmu_type;
    errno = ENOSYS;
    return -1;
#endif
}

static counter_t counter_delta(counter_t start, counter_t end)
{
    if (end.value < start.value || end.enabled_ns < start.enabled_ns ||
        end.running_ns <= start.running_ns)
        return (counter_t){0};
    counter_t delta = {end.value - start.value, end.enabled_ns - start.enabled_ns,
                       end.running_ns - start.running_ns};
    return delta.running_ns <= delta.enabled_ns ? delta : (counter_t){0};
}

typedef struct {
    counter_t events[PMU_EVENTS];
    bool read_ok[PMU_EVENTS];
} pmu_snapshot_t;

static void read_pmu(const int fds[PMU_EVENTS], pmu_snapshot_t *sample)
{
    for (size_t i = 0; i < PMU_EVENTS; i++)
        sample->read_ok[i] = fds[i] >= 0 &&
            read(fds[i], &sample->events[i], sizeof(counter_t)) == sizeof(counter_t);
}

typedef struct {
    const char *mode, *so_path, *freq_file;
    unsigned long steps, samples, warmup, validate, post_validate, runs;
    uint32_t input_size;
    bool has_size;
    bool has_oracle;
    bool counters;
    uint32_t pmu_type;
    bool report_first;
    double expected, tolerance;

    const zorn_cell_descriptor_t *d;
    const bench_ref_t *ref;
    int (*ref_set_size)(void *, uint32_t);
    zorn_ctx_t ctx;
    zorn_ctx_host_t hctx;
    zorn_resources_t resources;
    zorn_host_api_t api;
    zorn_domain_t *domain;
    zorn_fnptr_t *imports;
    void *state;
    int32_t invariant;

    /* Outcome. */
    const char *error;
    char detail[160];
    char result[64], result_final[64];
    double *ns;          /* per sample, or per run in clone mode */
    unsigned long *khz;  /* guard mode: the CPU clock read after each sample, 0 if unknown */
    double *wall_ns;     /* guard mode: per sample, from CLOCK_MONOTONIC */
    counter_t *counts;
    counter_t (*events)[EVENT_COUNT];
    int event_errors[EVENT_COUNT];
    pmu_sample_t *pmu;
    size_t clone_bytes;
} bench_t;

static uint64_t clock_ns(clockid_t id)
{
    struct timespec ts;
    clock_gettime(id, &ts);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static uint64_t now_ns(void) { return clock_ns(CLOCK_MONOTONIC); }

/* The current clock of the pinned CPU in kHz from a cpufreq file, 0 when it cannot be read. */
static unsigned long read_khz(const char *path)
{
    if (!path) return 0;
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    unsigned long khz = 0;
    if (fscanf(f, "%lu", &khz) != 1) khz = 0;
    fclose(f);
    return khz;
}

#ifdef ZORN_BENCH_DOMAIN_PEAK
extern size_t zorn_bench_peak_domain_bytes(void);
#endif

static zorn_domain_t *ctx_domain(zorn_ctx_t *ctx) { return ((zorn_ctx_host_t *)ctx->host)->domain; }

static void api_arena_init(zorn_ctx_t *ctx, zorn_arena_t *a, uint32_t size, uint32_t align)
{
    (void)ctx;
    zorn_arena_init_in(a, size, align);
}

static void api_arena_destroy(zorn_ctx_t *ctx, zorn_arena_t *a) { zorn_arena_destroy_in(ctx_domain(ctx), a); }

static zorn_handle_t api_arena_alloc(zorn_ctx_t *ctx, zorn_arena_t *a, const void *elem, uint32_t size, uint32_t site)
{
    zorn_handle_t h;
    if (!zorn_arena_alloc_in(ctx_domain(ctx), a, elem, size, &h)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
    return h;
}

static bool api_arena_free(zorn_ctx_t *ctx, zorn_arena_t *a, zorn_handle_t h)
{
    (void)ctx;
    return zorn_arena_free_in(a, h);
}

static void api_arena_clone_shape(zorn_ctx_t *ctx, const zorn_arena_t *src, zorn_arena_t *dst, uint32_t size,
                                  uint32_t align, uint32_t site)
{
    if (!zorn_arena_clone_shape_in(ctx_domain(ctx), src, dst, size, align)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

static void api_bytes_grow(zorn_ctx_t *ctx, zorn_bytes_t *b, uint32_t site)
{
    if (!zorn_bytes_grow_in(ctx_domain(ctx), b)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

static void api_bytes_destroy(zorn_ctx_t *ctx, zorn_bytes_t *b) { zorn_bytes_destroy_in(ctx_domain(ctx), b); }

static void api_bytes_clone(zorn_ctx_t *ctx, const zorn_bytes_t *src, zorn_bytes_t *dst, uint32_t site)
{
    if (!zorn_bytes_clone_in(ctx_domain(ctx), src, dst)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

static void *api_seq_append(zorn_ctx_t *ctx, zorn_seq_t *s, size_t size, uint32_t site)
{
    void *slot = zorn_seq_append_in(ctx_domain(ctx), s, size);
    if (!slot) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
    return slot;
}

static void api_seq_remove(zorn_ctx_t *ctx, zorn_seq_t *s, size_t i, size_t size, void *out, uint32_t site)
{
    if (!zorn_seq_remove_in(s, i, size, out)) zorn_guard_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
}

static void call_init(zorn_ctx_t *ctx, void *arg)
{
    bench_t *b = arg;
    b->d->init(ctx, b->state);
}

static void call_step(zorn_ctx_t *ctx, void *arg)
{
    bench_t *b = arg;
    b->d->step(ctx, b->state, DT);
}

static void call_invariants(zorn_ctx_t *ctx, void *arg)
{
    bench_t *b = arg;
    b->invariant = b->d->check_invariants(ctx, b->state);
}

static bool guarded(bench_t *b, zorn_guard_t *g, zorn_guard_fn fn, const char *phase)
{
    zorn_guard_result_t res;
    zorn_guard_run(g, fn, b, 0, &res);
    if (res.kind == ZORN_GUARD_OK) return true;
    b->error = "trap";
    const zorn_trap_site_t *s = res.site < b->d->trap_site_count ? &b->d->trap_sites[res.site] : NULL;
    snprintf(b->detail, sizeof b->detail, "%s in %s at %s:%u:%u", zorn_trap_name(res.code), phase,
             s ? s->fn : "?", s ? s->line : 0, s ? s->col : 0);
    return false;
}

static void format_u64(char *buf, size_t n, uint64_t v) { snprintf(buf, n, "%" PRIu64, v); }

static void format_f64(char *buf, size_t n, double v)
{
    if (isfinite(v)) snprintf(buf, n, "%.17g", v);
    else snprintf(buf, n, "null");
}

/* The state's "checksum" field, formatted as a JSON number. */
static bool cell_result(bench_t *b, char *buf, size_t n)
{
    const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
    if (st->kind != ZORN_K_STRUCT) return false;
    for (uint32_t i = 0; i < st->count; i++) {
        const zorn_field_desc_t *f = &st->fields[i];
        if (strcmp(f->name, "checksum") != 0) continue;
        const unsigned char *p = (const unsigned char *)b->state + f->offset;
        uint32_t kind = b->d->types[f->type].kind;
        if (kind == ZORN_K_U64) {
            uint64_t v;
            memcpy(&v, p, sizeof v);
            format_u64(buf, n, v);
            return true;
        }
        if (kind == ZORN_K_F64) {
            double v;
            memcpy(&v, p, sizeof v);
            format_f64(buf, n, v);
            return true;
        }
        return false;
    }
    return false;
}

static void ref_result(bench_t *b, char *buf, size_t n)
{
    if (b->ref->result_kind == BENCH_RESULT_U64) format_u64(buf, n, b->ref->result_u64(b->state));
    else format_f64(buf, n, b->ref->result_f64(b->state));
}

static bool check_oracle(bench_t *b, const char *result)
{
    if (!b->has_oracle) return true;
    char *end;
    double actual = strtod(result, &end);
    if (end != result && !*end && fabs(actual - b->expected) <= b->tolerance) return true;
    b->error = "oracle mismatch";
    snprintf(b->detail, sizeof b->detail, "got %s, expected %.17g within %.17g",
             result, b->expected, b->tolerance);
    return false;
}

static bool check_batch(bench_t *b)
{
    if (!b->has_oracle) return true;
    if (b->ref) ref_result(b, b->result_final, sizeof b->result_final);
    else if (!cell_result(b, b->result_final, sizeof b->result_final)) {
        b->error = "the state has no u64 or f64 field named checksum";
        return false;
    }
    return check_oracle(b, b->result_final);
}

/* ---- Content digest of a state (clone validation) ------------------------------------ */

static uint64_t fnv(uint64_t h, const void *p, size_t n)
{
    const unsigned char *c = p;
    for (size_t i = 0; i < n; i++) h = (h ^ c[i]) * UINT64_C(1099511628211);
    return h;
}

/* Values field by field (no padding), arenas by their counts and used slots, never by the
 * buffer addresses, so a correct clone has the digest of its source. */
static uint64_t digest(uint64_t h, const zorn_type_desc_t *types, uint32_t type, const unsigned char *p)
{
    const zorn_type_desc_t *t = &types[type];
    switch (t->kind) {
    case ZORN_K_ARENA: {
        const zorn_arena_t *a = (const zorn_arena_t *)(const void *)p;
        h = fnv(h, &a->high, sizeof a->high);
        h = fnv(h, &a->len, sizeof a->len);
        h = fnv(h, &a->free_head, sizeof a->free_head);
        if (a->high) {
            h = fnv(h, a->slots, (size_t)a->high * a->stride);
            h = fnv(h, a->gens, (size_t)a->high * sizeof(uint32_t));
        }
        return h;
    }
    case ZORN_K_BYTES:
    case ZORN_K_STRING: {
        const zorn_bytes_t *b = (const zorn_bytes_t *)(const void *)p;
        h = fnv(h, &b->len, sizeof b->len);
        return b->len ? fnv(h, b->data, b->len) : h;
    }
    case ZORN_K_SEQ: {
        const zorn_seq_t *s = (const zorn_seq_t *)(const void *)p;
        size_t size = types[t->elem].size;
        h = fnv(h, &s->len, sizeof s->len);
        for (uint32_t i = 0; i < s->len; i++) h = digest(h, types, t->elem, s->data + (size_t)i * size);
        return h;
    }
    case ZORN_K_PAYLOAD_ENUM: {
        uint32_t tag;
        memcpy(&tag, p, sizeof tag);
        h = fnv(h, &tag, sizeof tag);
        if (tag < t->count && t->fields[tag].type != UINT32_MAX)
            h = digest(h, types, t->fields[tag].type, p + t->payload_offset);
        return h;
    }
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++) h = digest(h, types, t->fields[i].type, p + t->fields[i].offset);
        return h;
    case ZORN_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++) h = digest(h, types, t->elem, p + (size_t)i * types[t->elem].size);
        return h;
    case ZORN_K_OPTION:
        h = fnv(h, p, 1);
        return *p ? digest(h, types, t->elem, p + t->payload_offset) : h;
    default:
        return fnv(h, p, t->size);
    }
}

/* ---- Modes ------------------------------------------------------------------------------ */

static bool step_batch(bench_t *b, zorn_guard_t *g)
{
    if (g) {
        for (unsigned long n = 0; n < b->steps; n++)
            if (!guarded(b, g, call_step, "timed step")) return false;
    } else {
        for (unsigned long n = 0; n < b->steps; n++) b->ref->step(b->state, DT);
    }
    return true;
}

static void time_steps(bench_t *b, zorn_guard_t *g)
{
    if (!check_oracle(b, b->result)) return;
    for (unsigned long w = 0; w < b->warmup; w++) {
        if (!g) b->ref->step(b->state, DT);
        else if (!guarded(b, g, call_step, "warm-up step")) return;
        if (!check_batch(b)) return;
    }
    int fds[EVENT_COUNT];
    for (unsigned e = 0; b->counters && e < EVENT_COUNT; e++) {
        fds[e] = open_user_event(e, b->pmu_type);
        if (fds[e] < 0) b->event_errors[e] = errno;
    }
    int pmu_fds[PMU_EVENTS];
    if (b->pmu) open_pmu(pmu_fds);
    for (unsigned long k = 0; k < b->samples; k++) {
        counter_t start[EVENT_COUNT];
        bool counted[EVENT_COUNT];
        for (unsigned e = 0; b->counters && e < EVENT_COUNT; e++)
            counted[e] = fds[e] >= 0 && read(fds[e], &start[e], sizeof start[e]) == sizeof start[e];
        pmu_snapshot_t pmu_start, pmu_end;
        if (b->pmu) read_pmu(pmu_fds, &pmu_start);
        uint64_t t0 = now_ns();
        if (!step_batch(b, g)) break;
        uint64_t t1 = now_ns();
        if (b->pmu) {
            read_pmu(pmu_fds, &pmu_end);
            for (size_t i = 0; i < PMU_EVENTS; i++)
                if (pmu_start.read_ok[i] && pmu_end.read_ok[i])
                    b->pmu[k].events[i] = counter_delta(pmu_start.events[i], pmu_end.events[i]);
        }
        b->ns[k] = (double)(t1 - t0) / (double)b->steps;
        for (unsigned e = 0; b->counters && e < EVENT_COUNT; e++) {
            counter_t end;
            if (counted[e] && read(fds[e], &end, sizeof end) == sizeof end)
                b->events[k][e] = (counter_t){end.value - start[e].value,
                    end.enabled_ns - start[e].enabled_ns, end.running_ns - start[e].running_ns};
        }
        if (!check_batch(b)) break;
    }
    for (unsigned e = 0; b->counters && e < EVENT_COUNT; e++)
        if (fds[e] >= 0) close(fds[e]);
    if (b->pmu)
        for (size_t i = 0; i < PMU_EVENTS; i++)
            if (pmu_fds[i] >= 0) close(pmu_fds[i]);
}

static bool cell_start(bench_t *b, zorn_guard_t *g)
{
    const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
    b->state = zorn_domain_alloc(b->domain, st->size, st->align);
    if (!b->state) {
        b->error = "cannot allocate the state";
        return false;
    }
    memset(b->state, 0, st->size);
    if (!guarded(b, g, call_init, "init")) return false;
    if (b->has_size) {
        bool found = false;
        if (st->kind == ZORN_K_STRUCT) {
            for (uint32_t i = 0; i < st->count; i++) {
                const zorn_field_desc_t *f = &st->fields[i];
                if (!strcmp(f->name, "size") && b->d->types[f->type].kind == ZORN_K_U32) {
                    memcpy((unsigned char *)b->state + f->offset, &b->input_size, sizeof b->input_size);
                    found = true;
                    break;
                }
            }
        }
        if (!found) {
            b->error = "the state has no u32 field named size";
            return false;
        }
    }
    if (!guarded(b, g, call_invariants, "invariants")) return false;
    if (b->invariant >= 0) {
        b->error = "invariant violated after init";
        return false;
    }
    return true;
}

static bool domain_step(bench_t *b, zorn_guard_t *g, char *result)
{
    b->domain = zorn_domain_create(0);
    b->hctx.domain = b->domain;
    if (!b->domain) {
        b->error = "domain allocation";
        return false;
    }
    bool ok = cell_start(b, g) && guarded(b, g, call_step, "domain step");
    if (ok && !cell_result(b, result, sizeof b->result)) {
        b->error = "the state has no u64 or f64 field named checksum";
        ok = false;
    }
    zorn_domain_destroy(b->domain);
    b->domain = NULL;
    b->hctx.domain = NULL;
    b->state = NULL;
    return ok;
}

static void cell_mode(bench_t *b, zorn_guard_t *g)
{
    if (!strcmp(b->mode, "domain")) {
        zorn_domain_destroy(b->domain);
        b->domain = NULL;
        b->hctx.domain = NULL;
        for (unsigned long v = 0; v < b->validate; v++)
            if (!domain_step(b, g, b->result)) return;
        for (unsigned long w = 0; w < b->warmup; w++)
            if (!domain_step(b, g, b->result_final)) return;
        for (unsigned long k = 0; k < b->samples; k++) {
            uint64_t t0 = now_ns();
            for (unsigned long n = 0; n < b->steps; n++)
                if (!domain_step(b, g, b->result_final)) return;
            b->ns[k] = (double)(now_ns() - t0) / (double)b->steps;
        }
        return;
    }
    if (!cell_start(b, g)) return;
    if (!strcmp(b->mode, "guard")) {
        for (unsigned long n = 0; n < b->steps; n++)
            if (!guarded(b, g, call_step, "warm-up guarded call")) return;
        int fd = open_user_event(EVENT_CYCLES, 0);
        for (unsigned long k = 0; k < b->samples; k++) {
            counter_t start, end;
            bool counted = fd >= 0 && read(fd, &start, sizeof start) == sizeof start;
            uint64_t t0 = now_ns(), c0 = clock_ns(CLOCK_THREAD_CPUTIME_ID);
            for (unsigned long n = 0; n < b->steps; n++)
                if (!guarded(b, g, call_step, "guarded call")) break;
            uint64_t c1 = clock_ns(CLOCK_THREAD_CPUTIME_ID), t1 = now_ns();
            if (b->error) break;
            if (counted && read(fd, &end, sizeof end) == sizeof end)
                b->counts[k] = counter_delta(start, end);
            b->ns[k] = (double)(c1 - c0) / (double)b->steps;
            b->wall_ns[k] = (double)(t1 - t0) / (double)b->steps;
            b->khz[k] = read_khz(b->freq_file);
        }
        if (fd >= 0) close(fd);
        return;
    }
    if (!strcmp(b->mode, "clone")) {
        const zorn_type_desc_t *types = b->d->types;
        uint32_t root = b->d->state_type;
        uint64_t want = digest(UINT64_C(14695981039346656037), types, root, b->state);
        for (unsigned long r = 0; r < b->runs; r++) {
            zorn_domain_t *dom = zorn_domain_create(0);
            void *dst = dom ? zorn_domain_alloc(dom, types[root].size, types[root].align) : NULL;
            if (!dst) {
                b->error = "cannot allocate the clone domain";
                zorn_domain_destroy(dom);
                return;
            }
            uint64_t t0 = now_ns();
            bool ok = zorn_reflect_clone(types, root, b->state, dst, dom);
            b->ns[r] = (double)(now_ns() - t0);
            /* Check every clone outside the timed interval: a later sample can fail
             * even when the first one happened to be correct. */
            if (ok && digest(UINT64_C(14695981039346656037), types, root, dst) != want) {
                b->error = "the clone differs from its source";
                ok = false;
            } else if (!ok) {
                b->error = "zorn_reflect_clone failed";
            }
            b->clone_bytes = zorn_domain_bytes(dom);
            zorn_domain_destroy(dom);
            if (!ok) return;
        }
        return;
    }
    uint64_t first_start = b->report_first ? now_ns() : 0;
    for (unsigned long v = 0; v < b->validate; v++)
        if (!guarded(b, g, call_step, "validation step")) return;
    uint64_t first_ns = b->report_first ? now_ns() - first_start : 0;
    if (!cell_result(b, b->result, sizeof b->result)) {
        b->error = "the state has no u64 or f64 field named checksum";
        return;
    }
    if (b->report_first) {
        if (!check_oracle(b, b->result)) return;
        printf("{\"result\":%s,\"first_ns\":%" PRIu64 "}\n", b->result, first_ns);
        fflush(stdout);
    }
    time_steps(b, g);
    for (unsigned long v = 0; !b->error && v < b->post_validate; v++)
        if (!guarded(b, g, call_step, "post-validation step")) return;
    if (!b->error) cell_result(b, b->result_final, sizeof b->result_final);
}

static void ref_mode(bench_t *b)
{
    size_t size = (b->ref->state_size + 63) / 64 * 64;
    b->state = aligned_alloc(64, size);
    if (!b->state) {
        b->error = "cannot allocate the reference state";
        return;
    }
    memset(b->state, 0, size);
    b->ref->init(b->state);
    if (b->has_size && !b->ref_set_size(b->state, b->input_size)) {
        b->error = "invalid reference input size";
        return;
    }
    for (unsigned long v = 0; v < b->validate; v++) b->ref->step(b->state, DT);
    ref_result(b, b->result, sizeof b->result);
    time_steps(b, NULL);
    ref_result(b, b->result_final, sizeof b->result_final);
}

static void *bench_thread(void *arg)
{
    bench_t *b = arg;
    if (b->ref) {
        ref_mode(b);
        return NULL;
    }
    zorn_guard_t *g = zorn_guard_create(&b->ctx, 0);
    if (!g) {
        b->error = "cannot arm the guard";
        return NULL;
    }
    cell_mode(b, g);
    zorn_guard_destroy(g);
    return NULL;
}

static int fail(const char *message, const char *detail)
{
    /* Messages and details never contain quotes or backslashes. */
    printf("{\"error\":\"%s\",\"detail\":\"%s\"}\n", message, detail ? detail : "");
    return 2;
}

static bool load_cell(bench_t *b, void *dl, const char **why)
{
    void *sym = dlsym(dl, ZORN_CELL_DESCRIBE_SYMBOL);
    const zorn_cell_descriptor_t *(*describe)(void) = NULL;
    memcpy(&describe, &sym, sizeof describe);
    if (!describe) return *why = "no " ZORN_CELL_DESCRIBE_SYMBOL, false;
    b->d = describe();
    if (!b->d || b->d->abi_version != ZORN_RT_ABI_VERSION || b->d->descriptor_size != sizeof(zorn_cell_descriptor_t))
        return *why = "descriptor mismatch", false;
    b->imports = calloc(b->d->import_count ? b->d->import_count : 1, sizeof(zorn_fnptr_t));
    zorn_platform_error_t perr = {0};
    /* The benchmark grants exactly the capabilities the cell declares. */
    if (!b->imports || !zorn_platform_resolve(b->d->imports, b->d->import_count, b->d->caps, b->d->cap_count,
                                            false, b->imports, &perr))
        return *why = perr.code ? perr.code : "import allocation", false;
    if (!(b->domain = zorn_domain_create(0))) return *why = "domain allocation", false;
    b->api = (zorn_host_api_t){
        .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t),
        .trap = zorn_guard_trap, .safepoint = zorn_guard_safepoint,
        .arena_init = api_arena_init, .arena_destroy = api_arena_destroy,
        .arena_alloc = api_arena_alloc, .arena_free = api_arena_free,
        .arena_clone_shape = api_arena_clone_shape,
        .bytes_grow = api_bytes_grow, .bytes_destroy = api_bytes_destroy,
        .bytes_clone = api_bytes_clone,
        .seq_append = api_seq_append, .seq_remove = api_seq_remove,
    };
    b->ctx.api = &b->api;
    atomic_init(&b->ctx.poll, 0);
    b->ctx.imports = b->imports;
    b->ctx.host = &b->hctx;
    b->hctx.domain = b->domain;
    b->hctx.resources = &b->resources;
    return true;
}

static void print_ns(const double *v, size_t n)
{
    putchar('[');
    for (size_t i = 0; i < n; i++) printf("%s%.6f", i ? "," : "", v[i]);
    putchar(']');
}

static double scaled_count(counter_t count)
{
    return (double)count.value * (double)count.enabled_ns / (double)count.running_ns;
}

static void print_pmu(const pmu_sample_t *samples, size_t n)
{
    printf(",\"pmu\":[");
    for (size_t k = 0; k < n; k++) {
        const counter_t *events = samples[k].events;
        printf("%s{", k ? "," : "");
        for (size_t i = 0; i < PMU_EVENTS; i++) {
            counter_t count = events[i];
            printf("%s\"%s\":", i ? "," : "", pmu_names[i]);
            if (!count.running_ns) printf("null");
            else printf("{\"raw\":%" PRIu64 ",\"enabled_ns\":%" PRIu64 ",\"running_ns\":%" PRIu64
                        ",\"scaled\":%.17g}", count.value, count.enabled_ns, count.running_ns, scaled_count(count));
        }
        printf(",\"ipc\":");
        if (events[INSTRUCTIONS].running_ns && events[CYCLES].running_ns && events[CYCLES].value)
            printf("%.17g", scaled_count(events[INSTRUCTIONS]) / scaled_count(events[CYCLES]));
        else printf("null");
        putchar('}');
    }
    putchar(']');
}

int main(int argc, char **argv)
{
    static const char usage[] = "bench_host step|domain|ref|guard|clone SO [--steps N] [--calls N] [--samples K] "
                                "[--warmup W] [--validate V] [--post-validate P] [--runs R] [--freq-file PATH] [--size N] "
                                "[--expect-f64 EXPECTED TOLERANCE] [--counters [--pmu-type N]] [--report-first] [--pmu]";
    bench_t b = {.steps = 10, .samples = 5, .warmup = 2, .validate = 3, .runs = 5, .invariant = -1};
    bool pmu = false;
    if (argc < 3) return fail("usage", usage);
    b.mode = argv[1];
    b.so_path = argv[2];
    for (int i = 3; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "--counters")) {
            b.counters = true;
            continue;
        }
        if (!strcmp(a, "--report-first")) {
            b.report_first = true;
            continue;
        }
        if (!strcmp(a, "--pmu")) {
            pmu = true;
            continue;
        }
        if (i + 1 >= argc) return fail("usage", a);
        if (!strcmp(a, "--freq-file")) {
            b.freq_file = argv[++i];
            continue;
        }
        char *end;
        const char *number = argv[++i];
        if (!strcmp(a, "--expect-f64")) {
            b.expected = strtod(number, &end);
            if (end == number || *end || !isfinite(b.expected) || i + 1 >= argc)
                return fail("usage", "expected a finite oracle and tolerance");
            number = argv[++i];
            b.tolerance = strtod(number, &end);
            if (end == number || *end || !isfinite(b.tolerance) || b.tolerance < 0)
                return fail("usage", "tolerance must be finite and nonnegative");
            b.has_oracle = true;
            continue;
        }
        unsigned long v = strtoul(number, &end, 10);
        if (!strcmp(a, "--pmu-type")) {
            if (!v || v > UINT32_MAX || end == number || *end) return fail("usage", "invalid PMU type");
            b.pmu_type = (uint32_t)v;
            continue;
        }
        if (!strcmp(a, "--size")) {
            if (!v || v > UINT32_MAX || end == number || *end) return fail("usage", "size must fit a positive u32");
            b.has_size = true;
            b.input_size = (uint32_t)v;
            continue;
        }
        if (!strcmp(a, "--steps") || !strcmp(a, "--calls")) b.steps = v;
        else if (!strcmp(a, "--samples")) b.samples = v;
        else if (!strcmp(a, "--warmup")) b.warmup = v;
        else if (!strcmp(a, "--validate")) b.validate = v;
        else if (!strcmp(a, "--post-validate")) b.post_validate = v;
        else if (!strcmp(a, "--runs")) b.runs = v;
        else return fail("usage", a);
    }
    bool is_ref = !strcmp(b.mode, "ref"), is_clone = !strcmp(b.mode, "clone");
    if (!is_ref && !is_clone && strcmp(b.mode, "step") && strcmp(b.mode, "domain") &&
        strcmp(b.mode, "guard")) return fail("usage", usage);
    if (b.has_size && strcmp(b.mode, "step") && !is_ref) return fail("usage", "--size requires step or ref");
    if (b.counters && strcmp(b.mode, "step") && !is_ref) return fail("usage", "--counters requires step or ref");
    if (b.pmu_type && !b.counters) return fail("usage", "--pmu-type requires --counters");
    if (pmu && strcmp(b.mode, "step") && !is_ref) return fail("usage", "--pmu requires step or ref");
    if (b.post_validate && strcmp(b.mode, "step")) return fail("usage", "--post-validate requires step");
    if (b.has_oracle && ((strcmp(b.mode, "step") && !is_ref) || !b.validate || b.steps != 1))
        return fail("usage", "--expect-f64 requires step or ref, validation, and --steps 1");
    if (b.report_first && (strcmp(b.mode, "step") || b.validate != 1 || !b.has_oracle))
        return fail("usage", "--report-first requires step, --validate 1, and an oracle");
    if (!b.steps || !b.samples || !b.runs || (!strcmp(b.mode, "domain") && !b.validate))
        return fail("usage", "counts must be positive");
    size_t n_ns = is_clone ? b.runs : b.samples;
    if (!(b.ns = calloc(n_ns, sizeof(double))) || !(b.wall_ns = calloc(n_ns, sizeof(double))) ||
        !(b.khz = calloc(n_ns, sizeof(unsigned long))))
        return fail("alloc", "samples");
    if (!strcmp(b.mode, "guard") && !(b.counts = calloc(n_ns, sizeof *b.counts)))
        return fail("alloc", "counter samples");
    if (b.counters && !(b.events = calloc(n_ns, sizeof *b.events)))
        return fail("alloc", "hardware event samples");
    if (pmu && !(b.pmu = calloc(n_ns, sizeof *b.pmu)))
        return fail("alloc", "PMU samples");

    void *dl = dlopen(b.so_path, RTLD_NOW | RTLD_LOCAL);
    if (!dl) return fail("dlopen", "cannot load the shared object");
    const char *why = NULL;
    if (is_ref) {
        void *sym = dlsym(dl, BENCH_REF_SYMBOL);
        const bench_ref_t *(*describe)(void) = NULL;
        memcpy(&describe, &sym, sizeof describe);
        if (!describe || !(b.ref = describe())) return fail("dlsym", BENCH_REF_SYMBOL);
        if (b.has_size) {
            sym = dlsym(dl, BENCH_REF_SET_SIZE_SYMBOL);
            memcpy(&b.ref_set_size, &sym, sizeof b.ref_set_size);
            if (!b.ref_set_size) return fail("dlsym", BENCH_REF_SET_SIZE_SYMBOL);
        }
    } else if (!load_cell(&b, dl, &why)) {
        return fail("load", why);
    }

    int rc = zorn_host_run_cell_thread(0, bench_thread, &b, NULL);
    if (rc) return fail("thread", strerror(rc));
    if (b.error) return fail(b.error, b.detail);

    printf("{\"mode\":\"%s\"", b.mode);
    if (is_clone) {
        printf(",\"runs\":%lu,\"clone_bytes\":%zu,\"clone_ns\":", b.runs, b.clone_bytes);
        print_ns(b.ns, n_ns);
    } else if (!strcmp(b.mode, "guard")) {
        printf(",\"abi_version\":%" PRIu32, b.d->abi_version);
        printf(",\"calls\":%lu,\"samples\":%lu,\"ns_per_call\":", b.steps, b.samples);
        print_ns(b.ns, n_ns);
        printf(",\"wall_ns_per_call\":");
        print_ns(b.wall_ns, n_ns);
        printf(",\"khz\":[");
        for (size_t i = 0; i < n_ns; i++) printf("%s%lu", i ? "," : "", b.khz[i]);
        putchar(']');
        printf(",\"user_cycles\":[");
        for (size_t i = 0; i < n_ns; i++) {
            counter_t c = b.counts[i];
            if (i) putchar(',');
            if (!c.running_ns) printf("null");
            else printf("{\"cycles\":%" PRIu64 ",\"enabled_ns\":%" PRIu64 ",\"running_ns\":%" PRIu64 "}",
                        c.value, c.enabled_ns, c.running_ns);
        }
        putchar(']');
    } else {
        printf(",\"steps\":%lu,\"samples\":%lu,\"validate_steps\":%lu,\"result\":%s,\"result_final\":%s,"
               "\"ns_per_step\":", b.steps, b.samples, b.validate, b.result, b.result_final);
        print_ns(b.ns, n_ns);
        if (b.pmu) print_pmu(b.pmu, n_ns);
    }
    if (b.counters) {
        printf(",\"counter_open_errno\":{");
        for (unsigned e = 0; e < EVENT_COUNT; e++)
            printf("%s\"%s\":%d", e ? "," : "", event_names[e], b.event_errors[e]);
        printf("},\"hardware_counters\":[");
        for (size_t i = 0; i < n_ns; i++) {
            printf("%s{", i ? "," : "");
            for (unsigned e = 0; e < EVENT_COUNT; e++) {
                counter_t c = b.events[i][e];
                printf("%s\"%s\":", e ? "," : "", event_names[e]);
                if (!c.running_ns) printf("null");
                else printf("{\"value\":%" PRIu64 ",\"enabled_ns\":%" PRIu64 ",\"running_ns\":%" PRIu64 "}",
                            c.value, c.enabled_ns, c.running_ns);
            }
            putchar('}');
        }
        putchar(']');
    }
#ifdef ZORN_BENCH_DOMAIN_PEAK
    printf(",\"peak_domain_bytes\":%zu", zorn_bench_peak_domain_bytes());
#endif
    printf("}\n");
    zorn_resources_destroy(&b.resources);
    if (b.domain) zorn_domain_destroy(b.domain);
    free(b.imports);
    free(b.ns);
    free(b.khz);
    free(b.wall_ns);
    free(b.counts);
    free(b.events);
    free(b.pmu);
    if (b.ref) free(b.state);
    dlclose(dl);
    return 0;
}
