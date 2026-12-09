/* Batch the unchanged numeric kernels; restore inputs and save every output off-clock. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main

void numeric_kernel(uint32_t, size_t, double *, double *, double *, uint8_t *);
enum { N = 64, LANES = 16, BATCHES = 512 };
struct run {
    bench_t host;
    bool cell;
    double input[2*N], twiddle[32];
    FILE *out;
    uint64_t elapsed;
};

static void *member(bench_t *b, const char *name, uint32_t kind)
{
    const zorn_type_desc_t *s = &b->d->types[b->d->state_type];
    for (uint32_t i = 0; i < s->count; ++i) {
        const zorn_field_desc_t *f = &s->fields[i];
        const zorn_type_desc_t *t = &b->d->types[f->type];
        if (!strcmp(f->name, name) && t->kind == kind &&
            (kind != ZORN_K_SEQ || b->d->types[t->elem].kind == ZORN_K_F64))
            return (unsigned char *)b->state + f->offset;
    }
    return NULL;
}

static void *batch(void *arg)
{
    struct run *r = arg;
    bench_t *b = &r->host;
    zorn_guard_t *guard = NULL;
    zorn_seq_t *a = NULL, *im = NULL;
    double *real[LANES], *imag[LANES];
    if (r->cell) {
        guard = zorn_guard_create(&b->ctx, 0);
        if (!guard) { b->error = "cannot arm guard"; return NULL; }
        if (!cell_start(b, guard)) goto done;
        uint32_t *mode = member(b, "mode", ZORN_K_U32);
        zorn_seq_t *c = member(b, "c", ZORN_K_SEQ);
        a = member(b, "a", ZORN_K_SEQ); im = member(b, "b", ZORN_K_SEQ);
        if (!mode || !a || !im || !c) { b->error = "unexpected numeric state"; goto done; }
        *mode = 1;
        a->len = a->cap = im->len = im->cap = N;
        c->len = c->cap = 32;
        c->data = zorn_domain_alloc(b->domain, sizeof r->twiddle, _Alignof(double));
        if (!c->data) { b->error = "cannot allocate twiddles"; goto done; }
        memcpy(c->data, r->twiddle, sizeof r->twiddle);
    }
    for (size_t i = 0; i < LANES; ++i) {
        real[i] = zorn_domain_alloc(b->domain, N*sizeof(double), _Alignof(double));
        imag[i] = zorn_domain_alloc(b->domain, N*sizeof(double), _Alignof(double));
        if (!real[i] || !imag[i]) { b->error = "cannot allocate inputs"; goto done; }
    }
    for (size_t j = 0; j < BATCHES; ++j) {
        for (size_t i = 0; i < LANES; ++i) {
            memcpy(real[i], r->input, N*sizeof(double));
            memcpy(imag[i], r->input+N, N*sizeof(double));
        }
        uint64_t start = now_ns();
        if (r->cell) {
            for (size_t i = 0; i < LANES; ++i) {
                a->data = (uint8_t *)real[i]; im->data = (uint8_t *)imag[i];
                if (!guarded(b, guard, call_step, "FFT")) goto done;
            }
        } else {
            for (size_t i = 0; i < LANES; ++i)
                numeric_kernel(1, N, real[i], imag[i], r->twiddle, NULL);
        }
        r->elapsed += now_ns() - start;
        for (size_t i = 0; i < LANES; ++i) {
            if (fwrite(real[i], sizeof(double), N, r->out) != N ||
                fwrite(imag[i], sizeof(double), N, r->out) != N) { b->error = "output write failed"; goto done; }
        }
    }
done:
    if (guard) zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 4) return fail("usage", "fft_host CELL|- INPUT OUTPUT");
    struct run r = {.host = {.has_size = true, .input_size = N, .invariant = -1}, .cell = strcmp(argv[1], "-") != 0};
    FILE *f = fopen(argv[2], "rb");
    if (!f || fread(r.input, sizeof r.input, 1, f) != 1 || fread(r.twiddle, sizeof r.twiddle, 1, f) != 1 ||
        fgetc(f) != EOF || fclose(f)) return fail("input", "invalid FFT fixture");
    void *dl = NULL;
    if (r.cell) {
        const char *why = NULL;
        dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
        if (!dl || !load_cell(&r.host, dl, &why)) return fail("load", why ? why : "cannot open cell");
    } else if (!(r.host.domain = zorn_domain_create(0))) return fail("setup", "cannot create domain");
    r.out = fopen(argv[3], "wb");
    if (!r.out) return fail("output", "cannot open output");
    int rc = zorn_host_run_cell_thread(0, batch, &r, NULL);
    if (fclose(r.out) || rc || r.host.error) return fail(r.host.error ? r.host.error : "FFT failed", r.host.detail);
    if (r.cell) { zorn_resources_destroy(&r.host.resources); free(r.host.imports); dlclose(dl); }
    zorn_domain_destroy(r.host.domain);
    printf("{\"elapsed_ns\":%" PRIu64 ",\"transforms\":%d}\n", r.elapsed, LANES*BATCHES);
    return 0;
}
