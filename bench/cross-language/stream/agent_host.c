/* Time the same guarded cell invocation in fresh and reused processes. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

typedef struct {
    bench_t bench;
    const char *path;
    unsigned long iterations;
    uint32_t operation;
    int status;
} stream_t;

static void *field(bench_t *bench, const char *name, uint32_t kind) {
    const zorn_type_desc_t *state = &bench->d->types[bench->d->state_type];
    if (state->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i = 0; i < state->count; ++i) {
        const zorn_field_desc_t *f = &state->fields[i];
        if (!strcmp(f->name, name) && bench->d->types[f->type].kind == kind)
            return (unsigned char *)bench->state + f->offset;
    }
    return NULL;
}

static bool load_input(stream_t *stream, zorn_bytes_t *input) {
    FILE *file = fopen(stream->path, "rb");
    if (!file) return false;
    bool ok = false;
    if (!fseek(file, 0, SEEK_END)) {
        long size = ftell(file);
        if (size >= 0 && (unsigned long)size <= UINT32_MAX && !fseek(file, 0, SEEK_SET)) {
            if (size == 0) ok = true;
            else if (zorn_bytes_reserve_exact_in(stream->bench.domain, input, (uint32_t)size) &&
                     fread(input->data, 1, (size_t)size, file) == (size_t)size) {
                input->len = (uint32_t)size;
                ok = true;
            }
        }
    }
    return fclose(file) == 0 && ok;
}

static void *run_thread(void *arg) {
    stream_t *stream = arg;
    bench_t *bench = &stream->bench;
    zorn_guard_t *guard = zorn_guard_create(&bench->ctx, 0);
    if (!guard) return NULL;
    if (!cell_start(bench, guard)) goto done;
    zorn_bytes_t *input = field(bench, "input", ZORN_K_BYTES);
    zorn_bytes_t *output = field(bench, "output", ZORN_K_BYTES);
    uint32_t *op = field(bench, "operation", ZORN_K_U32);
    bool *valid = field(bench, "valid", ZORN_K_BOOL);
    if (!input || !output || !op || !valid || !load_input(stream, input)) goto done;
    *op = stream->operation;
    for (unsigned long i = 0; i < stream->iterations; ++i) {
        uint64_t start = now_ns();
        if (!guarded(bench, guard, call_step, "stream benchmark step")) goto done;
        uint64_t elapsed = now_ns() - start;
        if (!*valid) {
            stream->status = 3;
            goto done;
        }
        if (output->len && fwrite(output->data, 1, output->len, stdout) != output->len) goto done;
        fprintf(stderr, "%" PRIu64 "\n", elapsed);
    }
    if (!fflush(stdout)) stream->status = 0;
done:
    zorn_guard_destroy(guard);
    return NULL;
}

int main(int argc, char **argv) {
    if (argc != 5) return 2;
    stream_t stream = {.path = argv[3], .status = 2};
    if (!strcmp(argv[2], "http")) stream.operation = 1;
    else if (strcmp(argv[2], "words")) return 2;
    char *end;
    errno = 0;
    stream.iterations = strtoul(argv[4], &end, 10);
    if (errno || *end || !stream.iterations || *argv[4] == '-') return 2;

    void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!dl) {
        fprintf(stderr, "dlopen: %s\n", dlerror());
        return 2;
    }
    const char *why = NULL;
    if (!load_cell(&stream.bench, dl, &why)) {
        fprintf(stderr, "load: %s\n", why);
        dlclose(dl);
        return 2;
    }
    int rc = zorn_host_run_cell_thread(0, run_thread, &stream, NULL);
    if (rc || stream.status == 2) {
        fprintf(stderr, "stream cell failed: %s %s\n",
                stream.bench.error ? stream.bench.error : "launcher", stream.bench.detail);
        stream.status = 2;
    }
    zorn_resources_destroy(&stream.bench.resources);
    zorn_domain_destroy(stream.bench.domain);
    free(stream.bench.imports);
    dlclose(dl);
    return stream.status;
}
