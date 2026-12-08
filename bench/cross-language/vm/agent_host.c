/* Guarded cell invocation and result capture for the dispatch benchmark. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>
#include <limits.h>

#define CODE_CAP 512u
#define MEM_CAP 128u
#define REGS 8u

typedef struct {
    int64_t regs[REGS], memory[MEM_CAP], ast;
    uint64_t steps, visits, vm_ns, ast_ns;
} sample_t;

typedef struct {
    bench_t bench;
    uint32_t codes[CODE_CAP];
    int64_t args[CODE_CAP];
    size_t length;
    unsigned long warmup, count;
    sample_t *samples;
    bool ok;
} run_t;

static void *field(bench_t *b, const char *name, uint32_t kind) {
    const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
    if (st->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < st->count; i++) {
        const zorn_field_desc_t *f = &st->fields[i];
        if (!strcmp(f->name, name) && b->d->types[f->type].kind == kind)
            return (unsigned char *)b->state + f->offset;
    }
    return NULL;
}

static void *run_thread(void *argument) {
    run_t *run = argument;
    bench_t *b = &run->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    uint32_t *codes = field(b, "codes", ZORN_K_ARRAY);
    int64_t *args = field(b, "args", ZORN_K_ARRAY);
    size_t *length = field(b, "length", ZORN_K_USIZE);
    uint32_t *mode = field(b, "mode", ZORN_K_U32);
    int64_t *regs = field(b, "registers", ZORN_K_ARRAY);
    int64_t *memory = field(b, "memory", ZORN_K_ARRAY);
    int64_t *ast = field(b, "ast_result", ZORN_K_I64);
    uint64_t *visits = field(b, "ast_visits", ZORN_K_U64);
    uint64_t *steps = field(b, "steps", ZORN_K_U64);
    if (!codes || !args || !length || !mode || !regs || !memory || !ast || !visits || !steps) goto done;
    memcpy(codes, run->codes, run->length * sizeof *codes);
    memcpy(args, run->args, run->length * sizeof *args);
    *length = run->length;
    *mode = 0;
    if (!guarded(b, guard, call_step, "decode")) goto done;
    for (unsigned long i = 0; i < run->warmup + run->count; i++) {
        sample_t *sample = &run->samples[i];
        *mode = 1;
        uint64_t start = now_ns();
        if (!guarded(b, guard, call_step, "VM")) goto done;
        sample->vm_ns = now_ns() - start;
        memcpy(sample->regs, regs, sizeof sample->regs);
        memcpy(sample->memory, memory, sizeof sample->memory);
        sample->steps = *steps;
        *mode = 2;
        start = now_ns();
        if (!guarded(b, guard, call_step, "AST")) goto done;
        sample->ast_ns = now_ns() - start;
        sample->ast = *ast;
        sample->visits = *visits;
    }
    run->ok = true;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

static bool number(const char *text, unsigned long *value) {
    char *end;
    errno = 0;
    *value = strtoul(text, &end, 10);
    return !errno && *text && *text != '-' && !*end;
}

int main(int argc, char **argv) {
    if (argc != 5) return 2;
    run_t run = {0};
    if (!number(argv[3], &run.warmup) || !number(argv[4], &run.count) ||
        !run.count || run.warmup > 10000 || run.count > 10000 || run.warmup > ULONG_MAX - run.count) return 2;
    FILE *f = fopen(argv[2], "r");
    if (!f || fscanf(f, "%zu", &run.length) != 1 || !run.length || run.length > CODE_CAP) return 2;
    for (size_t i = 0; i < run.length; i++) {
        if (fscanf(f, "%" SCNu32 " %" SCNd64, &run.codes[i], &run.args[i]) != 2 || run.codes[i] >= 32) return 2;
    }
    if (fclose(f)) return 2;
    run.samples = calloc(run.warmup + run.count, sizeof *run.samples);
    if (!run.samples) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&run.bench, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    int rc = zorn_host_run_cell_thread(0, run_thread, &run, NULL);
    if (rc || !run.ok) {
        fprintf(stderr, "VM cell failed: %s %s\n", run.bench.error ? run.bench.error : "invalid fields", run.bench.detail);
        return 2;
    }
    putchar('[');
    for (unsigned long i = 0; i < run.warmup + run.count; i++) {
        const sample_t *s = &run.samples[i];
        printf("%s{\"vm\":{\"registers\":[", i ? "," : "");
        for (size_t j = 0; j < REGS; j++) printf("%s%" PRId64, j ? "," : "", s->regs[j]);
        fputs("],\"memory\":[", stdout);
        for (size_t j = 0; j < MEM_CAP; j++) printf("%s%" PRId64, j ? "," : "", s->memory[j]);
        printf("],\"steps\":%" PRIu64 "},\"ast\":%" PRId64 ",\"ast_visits\":%" PRIu64
               ",\"vm_ns\":%" PRIu64 ",\"ast_ns\":%" PRIu64 "}", s->steps, s->ast, s->visits, s->vm_ns, s->ast_ns);
    }
    puts("]");
    zorn_resources_destroy(&run.bench.resources);
    zorn_domain_destroy(run.bench.domain);
    free(run.bench.imports);
    free(run.samples);
    dlclose(dl);
    return 0;
}
