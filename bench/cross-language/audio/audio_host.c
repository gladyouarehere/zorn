/* Reuse the trusted benchmark loader, guard and fixed-stack cell thread. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main
#include "measure.h"

typedef struct {
    bench_t bench;
    char **args;
    zorn_guard_t *guard;
    const int16_t *pcm;
    int status;
} audio_host_t;

static const int16_t *find_pcm(const bench_t *b)
{
    const zorn_type_desc_t *state = &b->d->types[b->d->state_type];
    if (state->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < state->count; ++i) {
        const zorn_field_desc_t *field = &state->fields[i];
        if (strcmp(field->name, "pcm")) continue;
        const zorn_type_desc_t *array = &b->d->types[field->type];
        if (array->kind == ZORN_K_ARRAY && array->count == AUDIO_SAMPLES &&
            b->d->types[array->elem].kind == ZORN_K_I16) {
            return (const void *)((const unsigned char *)b->state + field->offset);
        }
    }
    return NULL;
}

static void call_audio_step(zorn_ctx_t *ctx, void *arg)
{
    bench_t *b = arg;
    b->d->step(ctx, b->state, (double)AUDIO_FRAMES / 48000.0);
}

static const int16_t *audio_step(void *context)
{
    audio_host_t *h = context;
    return guarded(&h->bench, h->guard, call_audio_step, "audio buffer") ? h->pcm : NULL;
}

static void *audio_thread(void *arg)
{
    audio_host_t *h = arg;
    bench_t *b = &h->bench;
    h->guard = zorn_guard_create(&b->ctx, 0);
    if (!h->guard) {
        b->error = "cannot create guard";
        return NULL;
    }
    if (cell_start(b, h->guard)) {
        h->pcm = find_pcm(b);
        if (!h->pcm) b->error = "expected a state field pcm: [i16; 256]";
        else {
            size_t before = zorn_domain_bytes(b->domain);
            h->status = audio_measure(h->args, audio_step, h);
            if (zorn_domain_bytes(b->domain) != before) {
                b->error = "audio callback changed domain allocation size";
                h->status = 2;
            }
        }
    }
    zorn_guard_destroy(h->guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 5) return 2;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) {
        fprintf(stderr, "dlopen: %s\n", dlerror());
        return 2;
    }
    audio_host_t h = {.bench = {.invariant = -1}, .args = argv + 2, .status = 2};
    const char *why = NULL;
    if (!load_cell(&h.bench, dl, &why)) h.bench.error = why;
    else {
        int rc = zorn_host_run_cell_thread(0, audio_thread, &h, NULL);
        if (rc) h.bench.error = strerror(rc);
    }
    if (h.bench.error) fprintf(stderr, "%s: %s\n", h.bench.error, h.bench.detail);
    free(h.bench.imports);
    zorn_domain_destroy(h.bench.domain);
    dlclose(dl);
    return h.bench.error ? 2 : h.status;
}
