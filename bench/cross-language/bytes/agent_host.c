/* Supply the input outside the clock and validate every guarded invocation. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main

#include <errno.h>
#include <limits.h>

typedef struct {
  bench_t b;
  unsigned char *input;
  size_t input_len;
  uint32_t operation;
  unsigned long warmup, samples;
  uint64_t *ns;
  const char *expected;
  const char *compressed_path;
  bool ok;
  char digest[65];
} byte_bench_t;

static void *field(bench_t *b, const char *name, uint32_t kind) {
  const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
  if (st->kind != ZORN_K_STRUCT)
    return NULL;
  for (uint32_t i = 0; i < st->count; ++i) {
    const zorn_field_desc_t *f = &st->fields[i];
    if (!strcmp(f->name, name) && b->d->types[f->type].kind == kind)
      return (unsigned char *)b->state + f->offset;
  }
  return NULL;
}

static void *run_thread(void *arg) {
  byte_bench_t *m = arg;
  bench_t *b = &m->b;
  zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
  if (!guard)
    return NULL;
  if (!cell_start(b, guard))
    goto done;
  zorn_bytes_t *input = field(b, "input", ZORN_K_BYTES);
  zorn_bytes_t *output = field(b, "output", ZORN_K_BYTES);
  zorn_bytes_t *compressed = field(b, "compressed", ZORN_K_BYTES);
  uint32_t *op = field(b, "operation", ZORN_K_U32);
  uint32_t *digest = field(b, "digest", ZORN_K_ARRAY);
  bool *valid = field(b, "valid", ZORN_K_BOOL);
  if (!input || !output || !compressed || !op || !digest || !valid)
    goto done;
  if (m->input_len &&
      !zorn_bytes_reserve_exact_in(b->domain, input, (uint32_t)m->input_len))
    goto done;
  if (m->input_len)
    memcpy(input->data, m->input, m->input_len);
  input->len = (uint32_t)m->input_len;
  *op = m->operation;
  for (unsigned long i = 0; i < m->warmup + m->samples; ++i) {
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "byte benchmark step"))
      goto done;
    uint64_t elapsed = now_ns() - start;
    if (!*valid)
      goto done;
    if (*op == 3) {
      if (output->len != m->input_len ||
          (m->input_len && memcmp(output->data, m->input, m->input_len)))
        goto done;
    } else {
      unsigned words = *op == 0 ? 8u : 1u;
      for (unsigned j = 0; j < words; ++j)
        snprintf(m->digest + 8u * j, 9u, "%08" PRIx32, digest[j]);
      if (strcmp(m->digest, m->expected))
        goto done;
    }
    if (i >= m->warmup)
      m->ns[i - m->warmup] = elapsed;
  }
  if (*op == 3 && m->compressed_path) {
    FILE *f = fopen(m->compressed_path, "wb");
    if (!f)
      goto done;
    size_t written = fwrite(compressed->data, 1, compressed->len, f);
    if (fclose(f) || written != compressed->len)
      goto done;
  }
  m->ok = true;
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
  if (argc != 7 && argc != 8)
    return 2;
  unsigned long op, warmup, samples;
  if (!number(argv[3], &op) || op > 3 || !number(argv[4], &warmup) ||
      !number(argv[5], &samples) || !samples || warmup > ULONG_MAX - samples)
    return 2;
  byte_bench_t m = {.operation = (uint32_t)op,
                    .warmup = warmup,
                    .samples = samples,
                    .expected = argv[6],
                    .compressed_path = argc == 8 ? argv[7] : NULL};
  FILE *f = fopen(argv[2], "rb");
  if (!f || fseek(f, 0, SEEK_END))
    return 2;
  long n = ftell(f);
  if (n < 0 || (unsigned long)n > UINT32_MAX || fseek(f, 0, SEEK_SET))
    return 2;
  m.input_len = (size_t)n;
  m.input = malloc(m.input_len ? m.input_len : 1);
  m.ns = calloc(samples, sizeof(*m.ns));
  if (!m.input || !m.ns || fread(m.input, 1, m.input_len, f) != m.input_len ||
      fclose(f))
    return 2;
  void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
  if (!dl) {
    fprintf(stderr, "dlopen: %s\n", dlerror());
    return 2;
  }
  const char *why = NULL;
  if (!load_cell(&m.b, dl, &why)) {
    fprintf(stderr, "load: %s\n", why);
    return 2;
  }
  int rc = zorn_host_run_cell_thread(0, run_thread, &m, NULL);
  if (rc || !m.ok) {
    fprintf(stderr, "byte cell failed: %s %s\n",
            m.b.error ? m.b.error : "validation", m.b.detail);
    return 2;
  }
  printf("{\"digest\":\"%s\",\"ns_per_step\":[", m.digest);
  for (unsigned long i = 0; i < samples; ++i)
    printf("%s%" PRIu64, i ? "," : "", m.ns[i]);
  puts("]}");
  zorn_resources_destroy(&m.b.resources);
  zorn_domain_destroy(m.b.domain);
  free(m.b.imports);
  free(m.input);
  free(m.ns);
  dlclose(dl);
  return 0;
}
