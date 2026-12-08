/* Guarded cell invocation for the regex and lexer workloads.
 * usage: agent-host CELL.so OP PROGRAM INPUT, with the output of native.c. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

typedef struct {
    bench_t b;
    const char *program_path, *input_path;
    uint32_t operation;
    bool ok;
} rl_bench_t;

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

static bool load_bytes(bench_t *b, zorn_bytes_t *dst, const char *path)
{
    FILE *f = fopen(path, "rb");
    if (!f) return false;
    bool ok = true;
    unsigned char block[65536];
    for (;;) {
        size_t count = fread(block, 1, sizeof block, f);
        size_t pos = 0;
        while (pos < count) {
            if (dst->len == dst->cap && !zorn_bytes_grow_in(b->domain, dst)) { ok = false; goto done; }
            size_t available = dst->cap - dst->len;
            size_t take = count - pos < available ? count - pos : available;
            memcpy(dst->data + dst->len, block + pos, take);
            dst->len += (uint32_t)take;
            pos += take;
        }
        if (count < sizeof block) { if (ferror(f)) ok = false; break; }
    }
done:
    if (fclose(f)) ok = false;
    return ok;
}

static void *rl_thread(void *arg)
{
    rl_bench_t *m = arg;
    bench_t *b = &m->b;
    static const char *const names[] = {"lines", "matched", "linesum", "work", "tokens", "hash", "error_offset",
                                        "c1", "c2", "c3", "c4", "c5", "c6", "c7"};
    uint64_t *r[sizeof names / sizeof *names];
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    uint32_t *op = field(b, "operation", ZORN_K_U32), *status = field(b, "status", ZORN_K_U32);
    zorn_bytes_t *program = field(b, "program", ZORN_K_BYTES), *input = field(b, "input", ZORN_K_BYTES);
    if (!op || !status || !program || !input) goto done;
    for (size_t i = 0; i < sizeof names / sizeof *names; ++i)
        if (!(r[i] = field(b, names[i], ZORN_K_U64))) goto done;
    *op = m->operation;
    if (m->operation < 2 && !load_bytes(b, program, m->program_path)) goto done;
    if (!load_bytes(b, input, m->input_path)) goto done;
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "step")) goto done;
    uint64_t elapsed = now_ns() - start;
    int w;
    if (m->operation < 2)
        w = printf("%" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n", *r[0], *r[1], *r[2], *r[3], elapsed);
    else if (*status)
        w = printf("error %" PRIu64 " %" PRIu64 "\n", *r[6], elapsed);
    else {
        w = printf("ok %" PRIu64 " %" PRIu64, *r[4], *r[5]);
        for (size_t i = 7; w >= 0 && i < 14; ++i) w = printf(" %" PRIu64, *r[i]);
        if (w >= 0) w = printf(" %" PRIu64 "\n", elapsed);
    }
    if (w < 0 || fflush(stdout)) goto done;
    m->ok = true;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 5) return 2;
    rl_bench_t m = {.program_path = argv[3], .input_path = argv[4]};
    if (!strcmp(argv[2], "nfa")) m.operation = 0;
    else if (!strcmp(argv[2], "dfa")) m.operation = 1;
    else if (!strcmp(argv[2], "lex")) m.operation = 2;
    else return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    int rc = zorn_host_run_cell_thread(0, rl_thread, &m, NULL);
    if (rc || !m.ok) fprintf(stderr, "regex/lexer cell failed: %s %s\n", m.b.error ? m.b.error : "", m.b.detail);
    zorn_resources_destroy(&m.b.resources);
    zorn_domain_destroy(m.b.domain);
    free(m.b.imports);
    dlclose(dl);
    return rc || !m.ok ? 2 : 0;
}
