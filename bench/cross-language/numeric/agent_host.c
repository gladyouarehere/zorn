/* The same inputs and output format as the native launcher; only the guarded
 * cell activation is timed. Buffer setup and output inspection are excluded. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

struct numeric_run {
    bench_t bench;
    uint32_t mode;
    FILE *input;
    uint64_t elapsed;
    zorn_seq_t *a, *b, *c, *pixels;
};
static void *field(bench_t *b, const char *name, uint32_t kind, uint32_t elem)
{
    const zorn_type_desc_t *state = &b->d->types[b->d->state_type];
    if (state->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < state->count; ++i) {
        const zorn_field_desc_t *f = &state->fields[i];
        const zorn_type_desc_t *t = &b->d->types[f->type];
        if (!strcmp(f->name, name) && t->kind == kind &&
            (kind != ZORN_K_SEQ || b->d->types[t->elem].kind == elem))
            return (unsigned char *)b->state + f->offset;
    }
    return NULL;
}
static bool setup(bench_t *b, zorn_seq_t *s, size_t count, size_t elem, FILE *f, bool read_input)
{
    if (count > UINT32_MAX || (count && count > SIZE_MAX / elem)) return false;
    if (count) {
        s->data = zorn_domain_alloc(b->domain, count * elem, elem == sizeof(double) ? _Alignof(double) : 1);
        if (!s->data) return false;
        memset(s->data, 0, count * elem);
        if (read_input && fread(s->data, elem, count, f) != count) return false;
    }
    s->len = (uint32_t)count;
    s->cap = (uint32_t)count;
    return true;
}
static void *numeric_thread(void *arg)
{
    struct numeric_run *r = arg; bench_t *b = &r->bench;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) { b->error = "cannot arm guard"; return NULL; }
    if (!cell_start(b, guard)) goto done;
    uint32_t *mode = field(b, "mode", ZORN_K_U32, 0);
    r->a = field(b, "a", ZORN_K_SEQ, ZORN_K_F64); r->b = field(b, "b", ZORN_K_SEQ, ZORN_K_F64);
    r->c = field(b, "c", ZORN_K_SEQ, ZORN_K_F64); r->pixels = field(b, "pixels", ZORN_K_SEQ, ZORN_K_U8);
    if (!mode || !r->a || !r->b || !r->c || !r->pixels) { b->error = "missing state fields"; goto done; }
    *mode = r->mode;
    size_t n = b->input_size, count = r->mode == 0 ? n*n : r->mode == 1 ? n : 0;
    size_t nc = r->mode == 0 ? count : r->mode == 1 ? 32 : 0;
    size_t np = r->mode >= 2 ? n*n*4 : 0;
    if (!setup(b,r->a,count,sizeof(double),r->input,true) ||
        !setup(b,r->b,count,sizeof(double),r->input,true) ||
        !setup(b,r->c,nc,sizeof(double),r->input,r->mode == 1) ||
        !setup(b,r->pixels,np,1,r->input,false) || fgetc(r->input) != EOF) {
        b->error = "invalid input or allocation"; goto done;
    }
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "numeric kernel")) goto done;
    r->elapsed = now_ns() - start;
done:
    zorn_guard_destroy(guard);
    return NULL;
}
int main(int argc, char **argv)
{
    if (argc != 6) return fail("usage", "agent_host SO MODE SIZE INPUT OUTPUT");
    char *end; unsigned long mode = strtoul(argv[2], &end, 10); if (*end || mode > 3) return 2;
    unsigned long n = strtoul(argv[3], &end, 10); if (*end || n < 2 || n > 65536) return 2;
    if ((mode == 1 && (n & (n - 1))) || (mode != 1 && n > 512)) return 2;
    struct numeric_run r = {.bench = {.has_size = true, .input_size = (uint32_t)n, .invariant = -1}, .mode = (uint32_t)mode};
    r.input = fopen(argv[4], "rb"); if (!r.input) return fail("input", "cannot open fixture");
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL); if (!dl) return fail("dlopen", "cannot load cell");
    const char *why = NULL; if (!load_cell(&r.bench, dl, &why)) return fail("load", why);
    int rc = zorn_host_run_cell_thread(0, numeric_thread, &r, NULL);
    if (fclose(r.input) || rc || r.bench.error) {
        char detail[sizeof r.bench.detail + 128];
        snprintf(detail, sizeof detail, "%s %s", r.bench.error ? r.bench.error : "thread or input error", r.bench.detail);
        return fail("numeric", detail);
    }
    FILE *f = fopen(argv[5], "wb"); if (!f) return fail("output", "cannot open result");
    int bad;
    if (mode == 0) bad = fwrite(r.c->data, sizeof(double), r.c->len, f) != r.c->len;
    else if (mode == 1) bad = fwrite(r.a->data, sizeof(double), r.a->len, f) != r.a->len ||
                              fwrite(r.b->data, sizeof(double), r.b->len, f) != r.b->len;
    else bad = fwrite(r.pixels->data, 1, r.pixels->len, f) != r.pixels->len;
    if (fclose(f) || bad) return fail("output", "cannot write result");
    printf("{\"elapsed_ns\":%" PRIu64 "}\n", r.elapsed);
    zorn_resources_destroy(&r.bench.resources); zorn_domain_destroy(r.bench.domain);
    free(r.bench.imports); dlclose(dl); return 0;
}
