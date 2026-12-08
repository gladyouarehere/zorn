/* Supply both streams outside the timer; compare every guarded invocation. */
#define main bench_original_main
#include "../../harness/bench_host.c"
#undef main
#include <errno.h>
#include <limits.h>

typedef struct {
  bench_t b;
  unsigned char *input, *expected;
  size_t input_len, expected_len;
  uint32_t operation;
  unsigned long warmup, samples;
  uint64_t *ns;
  bool reject, ok;
} wire_bench_t;

static void *field(bench_t *b, const char *name, uint32_t kind) {
  const zorn_type_desc_t *st = &b->d->types[b->d->state_type];
  if (st->kind != ZORN_K_STRUCT) return NULL;
  for (uint32_t i = 0; i < st->count; ++i) {
    const zorn_field_desc_t *f = &st->fields[i];
    if (!strcmp(f->name, name) && b->d->types[f->type].kind == kind)
      return (unsigned char *)b->state + f->offset;
  }
  return NULL;
}
static void *run_thread(void *arg) {
  wire_bench_t *m = arg;
  bench_t *b = &m->b;
  zorn_guard_t *guard = zorn_guard_create(&b->ctx, 0);
  if (!guard) return NULL;
  if (!cell_start(b, guard)) goto done;
  zorn_bytes_t *input = field(b, "input", ZORN_K_BYTES);
  zorn_bytes_t *output = field(b, "output", ZORN_K_BYTES);
  uint32_t *op = field(b, "operation", ZORN_K_U32);
  bool *valid = field(b, "valid", ZORN_K_BOOL);
  if (!input || !output || !op || !valid) goto done;
  if (m->input_len && !zorn_bytes_reserve_exact_in(b->domain, input, (uint32_t)m->input_len)) goto done;
  if (m->input_len) memcpy(input->data, m->input, m->input_len);
  input->len = (uint32_t)m->input_len;
  *op = m->operation;
  for (unsigned long i = 0; i < m->warmup + m->samples; ++i) {
    uint64_t start = now_ns();
    if (!guarded(b, guard, call_step, "wire benchmark step")) goto done;
    uint64_t elapsed = now_ns() - start;
    if (m->reject ? *valid : (!*valid || output->len != m->expected_len ||
            (output->len && memcmp(output->data, m->expected, output->len)))) goto done;
    if (i >= m->warmup) m->ns[i - m->warmup] = elapsed;
  }
  m->ok = true;
done:
  zorn_guard_destroy(guard);
  return NULL;
}
static bool number(const char *text, unsigned long *value) {
  char *end; errno = 0; *value = strtoul(text, &end, 10);
  return !errno && *text && *text != '-' && !*end;
}
static bool read_file(const char *path, unsigned char **bytes, size_t *len) {
  FILE *f = fopen(path, "rb");
  if (!f || fseek(f, 0, SEEK_END)) return false;
  long n = ftell(f);
  if (n < 0 || (unsigned long)n > UINT32_MAX || fseek(f, 0, SEEK_SET)) return false;
  *len = (size_t)n; *bytes = malloc(*len ? *len : 1);
  if (!*bytes) return false;
  bool ok = fread(*bytes, 1, *len, f) == *len;
  return fclose(f) == 0 && ok;
}
int main(int argc, char **argv) {
  if (argc != 8) return 2;
  const char *names[] = {"protobuf", "msgpack", "cbor", "websocket"};
  unsigned fmt = 0; while (fmt < 4 && strcmp(names[fmt], argv[2])) ++fmt;
  bool encoding = !strcmp(argv[3], "encode");
  if (fmt == 4 || (!encoding && strcmp(argv[3], "decode"))) return 2;
  unsigned long samples, warmup;
  if (!number(argv[6], &samples) || !samples || !number(argv[7], &warmup) || warmup > ULONG_MAX - samples) return 2;
  wire_bench_t m = {.operation = fmt * 2u + (encoding ? 0u : 1u), .warmup = warmup,
                    .samples = samples, .reject = !strcmp(argv[5], "-")};
  if (!read_file(argv[4], &m.input, &m.input_len) ||
      (!m.reject && !read_file(argv[5], &m.expected, &m.expected_len))) return 2;
  m.ns = calloc(samples, sizeof(*m.ns));
  if (!m.ns) return 2;
  void *dl = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
  if (!dl) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 2; }
  const char *why = NULL;
  if (!load_cell(&m.b, dl, &why)) { fprintf(stderr, "load: %s\n", why); return 2; }
  int rc = zorn_host_run_cell_thread(0, run_thread, &m, NULL);
  if (rc || !m.ok) {
    fprintf(stderr, "wire cell failed: %s %s\n", m.b.error ? m.b.error : "validation", m.b.detail);
    return 2;
  }
  if (m.reject) puts("{\"rejected\":true}");
  else {
    fputs("{\"ns_per_step\":[", stdout);
    for (unsigned long i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", m.ns[i]);
    puts("]}");
  }
  zorn_resources_destroy(&m.b.resources);
  zorn_domain_destroy(m.b.domain);
  free(m.b.imports); free(m.input); free(m.expected); free(m.ns); dlclose(dl);
  return 0;
}
