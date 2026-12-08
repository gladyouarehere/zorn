/* Benchmark adapter: the generated cell owns and traverses the complete AST. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>

static size_t growths;
static void count_bytes_grow(zorn_ctx_t *ctx, zorn_bytes_t *b, uint32_t site)
{
    ++growths;
    api_bytes_grow(ctx, b, site);
}
static void *count_seq_grow(zorn_ctx_t *ctx, zorn_seq_t *s, size_t size, uint32_t site)
{
    ++growths;
    return api_seq_append(ctx, s, size, site);
}

typedef struct {
    bench_t b;
    const unsigned char *input;
    size_t input_len;
    uint32_t format;
    const char *output_path, *ast_path;
    uint64_t parse_ns, serialize_ns;
    size_t parse_allocs, serialize_allocs;
    bool ok;
} structured_bench_t;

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

static bool save(const char *path, const zorn_bytes_t *bytes)
{
    FILE *f = fopen(path, "wb");
    if (!f) return false;
    bool ok = fwrite(bytes->data, 1, bytes->len, f) == bytes->len;
    return fclose(f) == 0 && ok;
}

static void *run_cell(void *arg)
{
    structured_bench_t *m = arg;
    bench_t *b = &m->b;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    zorn_bytes_t *input = field(b, "input", ZORN_K_BYTES);
    zorn_bytes_t *output = field(b, "output", ZORN_K_STRING);
    uint32_t *format = field(b, "format", ZORN_K_U32);
    uint32_t *mode = field(b, "mode", ZORN_K_U32);
    if (!input || !output || !format || !mode) goto done;
    if (m->input_len && !zorn_bytes_reserve_exact_in(b->domain, input, (uint32_t)m->input_len)) goto done;
    if (m->input_len) memcpy(input->data, m->input, m->input_len);
    input->len = (uint32_t)m->input_len;
    *format = m->format;
    *mode = 0;
    growths = 0;
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "parse")) goto done;
    m->parse_ns = now_ns() - start;
    m->parse_allocs = growths;
    *mode = 1;
    growths = 0;
    start = now_ns();
    if (!guarded(b, guard, call_step, "serialize")) goto done;
    m->serialize_ns = now_ns() - start;
    m->serialize_allocs = growths;
    if (!save(m->output_path, output)) goto done;
    *mode = 2;
    if (!guarded(b, guard, call_step, "canonical AST") || !save(m->ast_path, output)) goto done;
    m->ok = true;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 6) return 2;
    char *end;
    errno = 0;
    unsigned long format = strtoul(argv[3], &end, 10);
    if (errno || *end || format > 3) return 2;
    FILE *f = fopen(argv[2], "rb");
    if (!f || fseek(f, 0, SEEK_END)) return 2;
    long length = ftell(f);
    if (length < 0 || (unsigned long)length > UINT32_MAX || fseek(f, 0, SEEK_SET)) return 2;
    unsigned char *input = malloc(length ? (size_t)length : 1);
    if (!input || fread(input, 1, (size_t)length, f) != (size_t)length || fclose(f)) return 2;
    structured_bench_t m = {.input = input, .input_len = (size_t)length, .format = (uint32_t)format,
                            .output_path = argv[4], .ast_path = argv[5]};
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    m.b.api.bytes_grow = count_bytes_grow;
    m.b.api.seq_append = count_seq_grow;
    int rc = zorn_host_run_cell_thread(0, run_cell, &m, NULL);
    if (rc || !m.ok) fprintf(stderr, "structured cell failed: %s %s\n", m.b.error ? m.b.error : "", m.b.detail);
    if (!rc && m.ok)
        printf("{\"parse_ns\":%" PRIu64 ",\"serialize_ns\":%" PRIu64
               ",\"parse_allocations\":%zu,\"serialize_allocations\":%zu}\n",
               m.parse_ns, m.serialize_ns, m.parse_allocs, m.serialize_allocs);
    zorn_resources_destroy(&m.b.resources);
    zorn_domain_destroy(m.b.domain);
    free(m.b.imports);
    free(input);
    dlclose(dl);
    return rc || !m.ok ? 2 : 0;
}
