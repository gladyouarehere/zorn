/* Guarded cell invocation, with its own fresh allocation domain per process. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>
#include <limits.h>

typedef struct {
    bench_t b;
    const char *table_path, *input_path;
    unsigned operation;
    unsigned long iterations;
    bool ok;
} dna_bench_t;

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

static void *dna_thread(void *arg)
{
    dna_bench_t *m = arg;
    bench_t *b = &m->b;
    zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
    zorn_domain_t *retained_domain = NULL;
    void *retained_state = NULL;
    if (!guard) return NULL;
    if (!cell_start(b, guard)) goto done;
    uint32_t *op = field(b, "operation", ZORN_K_U32);
    zorn_bytes_t *tables = field(b, "tables", ZORN_K_BYTES);
    zorn_bytes_t *input = field(b, "input", ZORN_K_BYTES);
    zorn_bytes_t *output = field(b, "output", ZORN_K_BYTES);
    uint64_t *checksum = field(b, "checksum", ZORN_K_U64);
    if (!op || !tables || !input || !output || !checksum) goto done;
    *op = m->operation;
    if (m->operation && !load_bytes(b, tables, m->table_path)) goto done;
    if (m->operation == 2 && !load_bytes(b, input, m->input_path)) goto done;
    if (m->operation == 0) {
        /* Stretch tree in its own domain. */
        uint32_t *size = field(b, "size", ZORN_K_U32);
        if (!size) goto done;
        *size += 1;
        size_t before = zorn_domain_bytes(b->domain);
        if (!guarded(b, guard, call_step, "stretch tree") ||
            zorn_domain_bytes(b->domain) != before || printf("%" PRIu64 "\n", *checksum) < 0) goto done;
        zorn_domain_destroy(b->domain);
        b->domain = zorn_domain_create(0);
        b->hctx.domain = b->domain;
        if (!b->domain || !cell_start(b, guard)) goto done;

        /* Keep a separate tree and its entire domain live through the sweep. */
        op = field(b, "operation", ZORN_K_U32);
        checksum = field(b, "checksum", ZORN_K_U64);
        if (!op || !checksum) goto done;
        *op = 3;
        if (!guarded(b, guard, call_step, "retained tree") || printf("%" PRIu64 "\n", *checksum) < 0) goto done;
        retained_domain = b->domain;
        retained_state = b->state;
        for (unsigned long i = 0; i < m->iterations; ++i) {
            b->domain = zorn_domain_create(0);
            b->hctx.domain = b->domain;
            if (!b->domain || !cell_start(b, guard)) goto done;
            checksum = field(b, "checksum", ZORN_K_U64);
            if (!checksum) goto done;
            before = zorn_domain_bytes(b->domain);
            if (!guarded(b, guard, call_step, "tree step")) goto done;
            if (zorn_domain_bytes(b->domain) != before) {
                b->error = "tree arena retained domain allocations after the step";
                goto done;
            }
            if (printf("%" PRIu64 "\n", *checksum) < 0) goto done;
            zorn_domain_destroy(b->domain);
            b->domain = NULL;
        }
        b->domain = retained_domain;
        b->hctx.domain = retained_domain;
        b->state = retained_state;
        op = field(b, "operation", ZORN_K_U32);
        checksum = field(b, "checksum", ZORN_K_U64);
        if (!op || !checksum) goto done;
        *op = 4;
        if (!guarded(b, guard, call_step, "retained tree validation") ||
            printf("%" PRIu64 "\n", *checksum) < 0) goto done;
    } else {
        if (!guarded(b, guard, call_step, "dna step")) goto done;
        if (output->len && fwrite(output->data, 1, output->len, stdout) != output->len) goto done;
    }
    if (fflush(stdout)) goto done;
    m->ok = true;
done:
    if (retained_domain && b->domain != retained_domain) {
        if (b->domain) zorn_domain_destroy(b->domain);
        b->domain = retained_domain;
        b->hctx.domain = retained_domain;
    }
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc != 7) return 2;
    char *end;
    errno = 0;
    unsigned long operation = strtoul(argv[2], &end, 10);
    if (errno || *end || operation > 2) return 2;
    unsigned long size = strtoul(argv[3], &end, 10);
    if (errno || *end || size > UINT32_MAX || (operation == 0 && size > 30)) return 2;
    unsigned long iterations = strtoul(argv[6], &end, 10);
    if (errno || *end || !iterations || iterations > 65536) return 2;
    dna_bench_t m = {.table_path = argv[4], .input_path = argv[5], .operation = (unsigned)operation, .iterations = iterations};
    m.b.has_size = true;
    m.b.input_size = (uint32_t)size;
    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
    const char *why = NULL;
    if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
    int rc = zorn_host_run_cell_thread(0, dna_thread, &m, NULL);
    if (rc || !m.ok) fprintf(stderr, "dna cell failed: %s %s\n", m.b.error ? m.b.error : "", m.b.detail);
    zorn_resources_destroy(&m.b.resources);
    zorn_domain_destroy(m.b.domain);
    free(m.b.imports);
    dlclose(dl);
    return rc || !m.ok ? 2 : 0;
}
