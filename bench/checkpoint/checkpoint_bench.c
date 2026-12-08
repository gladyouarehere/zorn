/* checkpoint_bench: durable checkpoint write/restore and journal replay (tk-41ac12).
 *
 *   checkpoint_bench run     --cell CELL.so --dir DIR [--reps K] [--checkpoints C]
 *                            [--json-digest-limit BYTES] [--keep]
 *   checkpoint_bench decode  --cell CELL.so --file F.zornstate --tick T
 *   checkpoint_bench restore --store STORE --gen-dir GEN
 *
 * Embeds runtime/src/zornstate.c and runtime/src/store.c exactly as zorn-host wires them
 * (zorn_store_open, zorn_host_create, zorn_store_attach), links the production compiler services
 * (runtime/qualification/services.c: memcpy, memset, ... used by the runtime and the cell) and
 * exports them to the cell like the host does.
 *
 * run: in DIR (which must be empty or absent) creates a store whose root commit runs the cell's
 *      init (the sized state), then measures on the live state:
 *        - the reflected state digest (an independent walk of the verified type table, see
 *          digest_value) and, up to --json-digest-limit native bytes, the SHA-256 of the
 *          runtime's unpaged reflection JSON (zorn_reflect_write);
 *        - serialization: K encodings into a counting sink (CPU only);
 *        - file write: K encodings through the store's unbuffered fd sink into a temporary
 *          file, fsync, rename and directory sync, each step timed alone;
 *        - C store checkpoints through the host's "checkpoint" method (encode, write, fsync,
 *          rename, directory sync, journal append and journal fsync, retention);
 *      then crashes the store as after kill -9 (the journal keeps what was durable before
 *      shutdown began) and frees the live state; times K warm decodes of its own file (page
 *      cache hot); appends a torn journal line, drops the page cache of every store and
 *      checkpoint file (posix_fadvise DONTNEED; residency is measured with mincore) and runs:
 *        - "restore": a fresh process that reopens the store with --restore: journal load and
 *          torn-tail repair (zorn_store_open), recovery of the newest checkpoint on the commit
 *          chain (zorn_host_create), attach; then the digest of the recovered state;
 *        - "decode": a fresh process that decodes the benchmark's own checkpoint file with
 *          zorn_zornstate_decode (cold read throughput), then its digest;
 *      both report peak RSS (VmHWM) before and after the restore and ru_maxrss.
 *      The digests of both children must equal the digest taken before checkpointing.
 *
 * Prints one JSON object on stdout; {"error": ...} and exit status 2 on failure. */
#define _GNU_SOURCE
#define _XOPEN_SOURCE 700
#include "zorn_host.h"
#include "zorn_json.h"
#include "zorn_mem.h"
#include "zorn_reflect.h"
#include "zorn_store.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define RETIRED (ZORN_ARENA_NIL - 1u)
#define MAX_REPS 64

static _Noreturn void die(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static _Noreturn void die(const char *fmt, ...)
{
    char msg[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(msg, sizeof msg, fmt, ap);
    va_end(ap);
    zorn_json_t j = {0};
    if (zorn_json_object_begin(&j) && zorn_json_key(&j, "error") && zorn_json_string(&j, msg) && zorn_json_object_end(&j))
        printf("%s\n", zorn_json_data(&j));
    else
        printf("{\"error\":\"checkpoint_bench failed\"}\n");
    fflush(stdout);
    _exit(2);
}

static uint64_t now_ns(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}

static char *fmt(const char *f, ...) __attribute__((format(printf, 1, 2)));
static char *fmt(const char *f, ...)
{
    va_list ap;
    va_start(ap, f);
    char *s = NULL;
    if (vasprintf(&s, f, ap) < 0) die("out of memory");
    va_end(ap);
    return s;
}

/* ---- Reflected state digest ------------------------------------------------------------
 * An independent walk of the verified type table: every value contributes its declared
 * scalars, lengths and live contents in declaration/index order, never a pointer, capacity,
 * padding byte, spare slot or inactive payload. It shares no code with the ZRSTATE1 codec. */

typedef struct {
    zorn_sha256_t sha;
    uint64_t live_bytes;  /* native bytes in use: root, arena slots and gens below high, len-based buffers */
    uint64_t alloc_bytes; /* native bytes allocated: root, cap-based buffers */
    uint64_t values;      /* elements visited (arena slots, sequence elements, buffers) */
} digest_t;

static void dput(digest_t *d, const void *p, size_t n) { zorn_sha256_update(&d->sha, p, n); }
static void dput_u32(digest_t *d, uint32_t v)
{
    unsigned char b[4] = {(unsigned char)v, (unsigned char)(v >> 8), (unsigned char)(v >> 16), (unsigned char)(v >> 24)};
    dput(d, b, 4);
}

static unsigned scalar_bytes(uint32_t kind)
{
    switch (kind) {
    case ZORN_K_BOOL: case ZORN_K_I8: case ZORN_K_U8: return 1;
    case ZORN_K_I16: case ZORN_K_U16: return 2;
    case ZORN_K_I32: case ZORN_K_U32: case ZORN_K_F32: case ZORN_K_ENUM: return 4;
    case ZORN_K_I64: case ZORN_K_U64: case ZORN_K_USIZE: case ZORN_K_F64: return 8;
    default: return 0;
    }
}

static void digest_value(digest_t *d, const zorn_type_desc_t *types, uint32_t type, const unsigned char *p)
{
    const zorn_type_desc_t *t = &types[type];
    unsigned w = scalar_bytes(t->kind);
    if (w) {
        unsigned char le[8];
        for (unsigned i = 0; i < w; i++) le[i] = p[i]; /* little-endian host (ABI 1) */
        dput(d, le, w);
        return;
    }
    switch (t->kind) {
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++) digest_value(d, types, t->fields[i].type, p + t->fields[i].offset);
        return;
    case ZORN_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++) digest_value(d, types, t->elem, p + (size_t)i * types[t->elem].size);
        return;
    case ZORN_K_OPTION:
        dput(d, p, 1);
        if (p[0]) digest_value(d, types, t->elem, p + t->payload_offset);
        return;
    case ZORN_K_HANDLE: {
        zorn_handle_t h;
        memcpy(&h, p, sizeof h);
        dput_u32(d, h.index);
        dput_u32(d, h.gen);
        return;
    }
    case ZORN_K_PAYLOAD_ENUM: {
        uint32_t tag;
        memcpy(&tag, p, 4);
        dput_u32(d, tag);
        if (tag >= t->count) die("invalid payload-enum tag %" PRIu32 " in %s", tag, t->name);
        if (t->fields[tag].type != UINT32_MAX) digest_value(d, types, t->fields[tag].type, p + t->payload_offset);
        return;
    }
    case ZORN_K_BYTES: case ZORN_K_STRING: {
        zorn_bytes_t b;
        memcpy(&b, p, sizeof b);
        dput_u32(d, b.len);
        if (b.len) dput(d, b.data, b.len);
        d->live_bytes += b.len;
        d->alloc_bytes += b.cap;
        d->values++;
        return;
    }
    case ZORN_K_SEQ: {
        zorn_seq_t s;
        memcpy(&s, p, sizeof s);
        size_t stride = types[t->elem].size;
        dput_u32(d, s.len);
        for (uint32_t i = 0; i < s.len; i++) digest_value(d, types, t->elem, s.data + (size_t)i * stride);
        d->live_bytes += (uint64_t)s.len * stride;
        d->alloc_bytes += (uint64_t)s.cap * stride;
        d->values += s.len;
        return;
    }
    case ZORN_K_ARENA: {
        zorn_arena_t a;
        memcpy(&a, p, sizeof a);
        dput_u32(d, a.high);
        dput_u32(d, a.free_head);
        for (uint32_t i = 0; i < a.high; i++) {
            uint32_t g = a.gens[i];
            const unsigned char *slot = (const unsigned char *)a.slots + (size_t)i * a.stride;
            dput_u32(d, g);
            if ((g & 1u) && g != ZORN_ARENA_NIL) {
                digest_value(d, types, t->elem, slot);
            } else if (g != RETIRED) {
                uint32_t next;
                memcpy(&next, slot, sizeof next);
                dput_u32(d, next);
            }
        }
        d->live_bytes += (uint64_t)a.high * (a.stride + 4u);
        d->alloc_bytes += (uint64_t)a.cap * (a.stride + 4u);
        d->values += a.high;
        return;
    }
    default:
        die("unknown type kind %" PRIu32 " in the state type table", t->kind);
    }
}

typedef struct {
    char hex[65];
    uint64_t live_bytes, alloc_bytes, values, ns;
} digest_result_t;

static digest_result_t state_digest(const zorn_cell_descriptor_t *desc, const void *state)
{
    digest_t d = {.live_bytes = desc->types[desc->state_type].size, .alloc_bytes = desc->types[desc->state_type].size};
    zorn_sha256_init(&d.sha);
    uint64_t t0 = now_ns();
    digest_value(&d, desc->types, desc->state_type, state);
    unsigned char out[32];
    zorn_sha256_final(&d.sha, out);
    digest_result_t r = {.live_bytes = d.live_bytes, .alloc_bytes = d.alloc_bytes, .values = d.values,
                         .ns = now_ns() - t0};
    zorn_sha256_hex(out, r.hex);
    return r;
}

/* SHA-256 of the runtime's unpaged reflection JSON (the `state` method's encoding). */
static bool json_digest(const zorn_cell_descriptor_t *desc, const void *state, char hex[65], uint64_t *json_bytes)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page = {0};
    bool ok = zorn_reflect_write(desc->types, desc->state_type, state, &ZORN_REFLECT_UNPAGED, &j, &page) &&
              zorn_json_data(&j) != NULL;
    if (ok) {
        zorn_sha256_t s;
        unsigned char out[32];
        zorn_sha256_init(&s);
        zorn_sha256_update(&s, zorn_json_data(&j), zorn_json_size(&j));
        zorn_sha256_final(&s, out);
        zorn_sha256_hex(out, hex);
        *json_bytes = zorn_json_size(&j);
    }
    zorn_json_destroy(&j);
    return ok;
}

/* ---- Process and file measurements ----------------------------------------------------- */

/* VmHWM / VmRSS of this process in KiB (0 when unavailable). */
static uint64_t status_kib(const char *key)
{
    FILE *f = fopen("/proc/self/status", "r");
    if (!f) return 0;
    char line[256];
    uint64_t v = 0;
    size_t n = strlen(key);
    while (fgets(line, sizeof line, f))
        if (!strncmp(line, key, n) && line[n] == ':') { v = strtoull(line + n + 1, NULL, 10); break; }
    fclose(f);
    return v;
}

/* Resets VmHWM to the current RSS (Linux >= 4.0: writing 5 to clear_refs). */
static bool reset_hwm(void)
{
    int fd = open("/proc/self/clear_refs", O_WRONLY | O_CLOEXEC);
    if (fd < 0) return false;
    bool ok = write(fd, "5", 1) == 1;
    close(fd);
    return ok;
}

static uint64_t maxrss_kib(void)
{
    struct rusage ru;
    return getrusage(RUSAGE_SELF, &ru) == 0 ? (uint64_t)ru.ru_maxrss : 0;
}

/* Fraction of the file's pages resident in the page cache, or -1. */
static double resident_fraction(const char *path)
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    struct stat st;
    double r = -1;
    if (fstat(fd, &st) == 0 && st.st_size > 0) {
        long page = sysconf(_SC_PAGESIZE);
        size_t pages = ((size_t)st.st_size + (size_t)page - 1) / (size_t)page;
        void *m = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_SHARED, fd, 0);
        unsigned char *vec = malloc(pages);
        if (m != MAP_FAILED && vec && mincore(m, (size_t)st.st_size, vec) == 0) {
            size_t in = 0;
            for (size_t i = 0; i < pages; i++) in += vec[i] & 1u;
            r = (double)in / (double)pages;
        }
        free(vec);
        if (m != MAP_FAILED) munmap(m, (size_t)st.st_size);
    }
    close(fd);
    return r;
}

static void drop_cache_file(const char *path)
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return;
    (void)fdatasync(fd); /* DONTNEED drops clean pages only */
    (void)posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED);
    close(fd);
}

static void drop_cache_tree(const char *dir)
{
    DIR *d = opendir(dir);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        char *p = fmt("%s/%s", dir, e->d_name);
        struct stat st;
        if (lstat(p, &st) == 0) {
            if (S_ISDIR(st.st_mode)) drop_cache_tree(p);
            else if (S_ISREG(st.st_mode)) drop_cache_file(p);
        }
        free(p);
    }
    closedir(d);
}

static void remove_tree(const char *dir)
{
    DIR *d = opendir(dir);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        char *p = fmt("%s/%s", dir, e->d_name);
        struct stat st;
        if (lstat(p, &st) == 0) {
            if (S_ISDIR(st.st_mode)) remove_tree(p);
            else unlink(p);
        }
        free(p);
    }
    closedir(d);
    rmdir(dir);
}

static bool sync_dir(const char *dir)
{
    int fd = open(dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return false;
    bool ok = fsync(fd) == 0;
    close(fd);
    return ok;
}

static uint64_t file_size(const char *path, uint64_t *allocated)
{
    struct stat st;
    if (stat(path, &st) != 0) die("stat %s: %s", path, strerror(errno));
    if (allocated) *allocated = (uint64_t)st.st_blocks * 512u;
    return (uint64_t)st.st_size;
}

static uint64_t count_lines(const char *path)
{
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    uint64_t n = 0;
    int c;
    while ((c = getc(f)) != EOF) n += c == '\n';
    fclose(f);
    return n;
}

/* ---- Sinks ------------------------------------------------------------------------------ */

static bool sha_sink(void *user, const void *bytes, size_t len)
{
    zorn_sha256_update(user, bytes, len);
    return true;
}

static void sha_file(const char *path, char hex[65])
{
    FILE *f = fopen(path, "rb");
    if (!f) die("open %s: %s", path, strerror(errno));
    zorn_sha256_t s;
    zorn_sha256_init(&s);
    static unsigned char buf[1 << 16];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) zorn_sha256_update(&s, buf, n);
    fclose(f);
    unsigned char out[32];
    zorn_sha256_final(&s, out);
    zorn_sha256_hex(out, hex);
}

/* The runtime's reflection JSON digest of a state, under the size limit. */
static void kv_json_digest(zorn_json_t *j, const zorn_cell_descriptor_t *desc, const void *state,
                           const digest_result_t *d, uint64_t limit);

static bool count_sink(void *user, const void *bytes, size_t len)
{
    (void)bytes;
    *(uint64_t *)user += len;
    return true;
}

typedef struct { int fd; uint64_t calls; } fd_sink_t;

/* The store's fd_sink: one write per encoder chunk, no extra buffering. */
static bool fd_sink(void *user, const void *bytes, size_t len)
{
    fd_sink_t *s = user;
    s->calls++;
    const char *p = bytes;
    while (len) {
        ssize_t n = write(s->fd, p, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return false;
        p += n;
        len -= (size_t)n;
    }
    return true;
}

/* ---- JSON helpers ----------------------------------------------------------------------- */

static void kv_u64(zorn_json_t *j, const char *k, uint64_t v) { zorn_json_key(j, k); zorn_json_u64(j, v); }
static void kv_f64(zorn_json_t *j, const char *k, double v) { zorn_json_key(j, k); zorn_json_f64(j, v); }
static void kv_str(zorn_json_t *j, const char *k, const char *v) { zorn_json_key(j, k); zorn_json_string(j, v); }
static void kv_bool(zorn_json_t *j, const char *k, bool v) { zorn_json_key(j, k); zorn_json_bool(j, v); }

static int cmp_u64(const void *a, const void *b)
{
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}

/* {"samples_ns": [...], "min_ns", "median_ns", "max_ns"} */
static void kv_samples(zorn_json_t *j, const char *k, const uint64_t *v, size_t n)
{
    uint64_t sorted[MAX_REPS];
    memcpy(sorted, v, n * sizeof *v);
    qsort(sorted, n, sizeof *sorted, cmp_u64);
    zorn_json_key(j, k);
    zorn_json_object_begin(j);
    zorn_json_key(j, "samples_ns");
    zorn_json_array_begin(j);
    for (size_t i = 0; i < n; i++) zorn_json_u64(j, v[i]);
    zorn_json_array_end(j);
    kv_u64(j, "min_ns", sorted[0]);
    kv_u64(j, "median_ns", n % 2 ? sorted[n / 2] : (sorted[n / 2 - 1] + sorted[n / 2]) / 2);
    kv_u64(j, "max_ns", sorted[n - 1]);
    zorn_json_object_end(j);
}

static uint64_t median(const uint64_t *v, size_t n)
{
    uint64_t sorted[MAX_REPS];
    memcpy(sorted, v, n * sizeof *v);
    qsort(sorted, n, sizeof *sorted, cmp_u64);
    return n % 2 ? sorted[n / 2] : (sorted[n / 2 - 1] + sorted[n / 2]) / 2;
}

static double mib_s(uint64_t bytes, uint64_t ns) { return ns ? (double)bytes / 1048576.0 / ((double)ns / 1e9) : 0; }

static void kv_digest(zorn_json_t *j, const char *k, const digest_result_t *d)
{
    zorn_json_key(j, k);
    zorn_json_object_begin(j);
    kv_str(j, "sha256", d->hex);
    kv_u64(j, "native_live_bytes", d->live_bytes);
    kv_u64(j, "native_alloc_bytes", d->alloc_bytes);
    kv_u64(j, "values", d->values);
    kv_u64(j, "ns", d->ns);
    zorn_json_object_end(j);
}

static void emit(zorn_json_t *j)
{
    if (!zorn_json_data(j)) die("cannot encode the result");
    printf("%s\n", zorn_json_data(j));
    fflush(stdout);
    zorn_json_destroy(j);
}

static const char *host_error_text(zorn_json_t *j, const zorn_host_error_t *err)
{
    if (zorn_json_data(j)) return zorn_json_data(j);
    static char buf[512];
    snprintf(buf, sizeof buf, "%s: %s", err->code ? err->code : "error", err->message);
    return buf;
}

static void kv_json_digest(zorn_json_t *j, const zorn_cell_descriptor_t *desc, const void *state,
                           const digest_result_t *d, uint64_t limit)
{
    char hex[65];
    uint64_t bytes = 0;
    if (d->live_bytes > limit || !json_digest(desc, state, hex, &bytes)) return;
    kv_str(j, "reflect_json_sha256", hex);
    kv_u64(j, "reflect_json_bytes", bytes);
}

/* ---- Child: restore --------------------------------------------------------------------- */

static int cmd_restore(const char *store_dir, const char *gen_dir, uint64_t json_limit)
{
    bool hwm_reset = reset_hwm();
    uint64_t hwm0 = status_kib("VmHWM"), rss0 = status_kib("VmRSS");
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.gen_dir = gen_dir;
    cfg.start_paused = true;
    zorn_store_options_t o = {.dir = store_dir, .restore = true};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_json_t ej = {0};
    uint64_t t0 = now_ns();
    zorn_store_t *s = zorn_store_open(&o, &cfg, &err);
    if (!s) die("restore: zorn_store_open: %s", host_error_text(&ej, &err));
    uint64_t t1 = now_ns();
    zorn_host_t *h = zorn_host_create(&cfg, &ej);
    if (!h) die("restore: zorn_host_create: %s", host_error_text(&ej, &err));
    uint64_t t2 = now_ns();
    if (!zorn_store_attach(s, h, &err)) die("restore: zorn_store_attach: %s", host_error_text(&ej, &err));
    uint64_t t3 = now_ns();
    uint64_t hwm1 = status_kib("VmHWM"), rss1 = status_kib("VmRSS"), maxrss = maxrss_kib();
    const zorn_cell_descriptor_t *desc = zorn_host_active_descriptor(h);
    digest_result_t d = state_digest(desc, zorn_host_live_state(h));

    zorn_json_t j = {0};
    zorn_json_object_begin(&j);
    kv_u64(&j, "store_open_ns", t1 - t0);
    kv_u64(&j, "host_create_ns", t2 - t1);
    kv_u64(&j, "attach_ns", t3 - t2);
    kv_u64(&j, "total_ns", t3 - t0);
    kv_u64(&j, "tick", zorn_host_tick_count(h));
    kv_u64(&j, "gen", zorn_host_generation(h));
    kv_bool(&j, "hwm_reset", hwm_reset);
    kv_u64(&j, "vm_hwm_before_kib", hwm0);
    kv_u64(&j, "vm_rss_before_kib", rss0);
    kv_u64(&j, "vm_hwm_after_kib", hwm1);
    kv_u64(&j, "vm_rss_after_kib", rss1);
    kv_u64(&j, "ru_maxrss_kib", maxrss);
    kv_digest(&j, "digest", &d);
    kv_json_digest(&j, desc, zorn_host_live_state(h), &d, json_limit);
    zorn_json_key(&j, "report");
    zorn_json_object_begin(&j);
    zorn_store_report(s, &j);
    zorn_json_object_end(&j);
    zorn_json_object_end(&j);
    emit(&j);
    /* As after kill -9: no shutdown checkpoint, no journal write; the lock dies with us. */
    _exit(0);
}

/* ---- Child: decode ---------------------------------------------------------------------- */

static const zorn_cell_descriptor_t *describe(const char *cell)
{
    void *dl = dlopen(cell, RTLD_NOW | RTLD_LOCAL);
    if (!dl) die("dlopen %s: %s", cell, dlerror());
    void *sym = dlsym(dl, ZORN_CELL_DESCRIBE_SYMBOL);
    if (!sym) die("%s does not export %s", cell, ZORN_CELL_DESCRIBE_SYMBOL);
    const zorn_cell_descriptor_t *(*fn)(void);
    memcpy(&fn, &sym, sizeof fn);
    const zorn_cell_descriptor_t *d = fn();
    if (!d || d->abi_version != ZORN_RT_ABI_VERSION) die("%s: unexpected descriptor", cell);
    return d;
}

static zorn_zornstate_anchor_t bench_anchor(const zorn_cell_descriptor_t *d, uint64_t tick)
{
    return (zorn_zornstate_anchor_t){.target = zorn_zornstate_host_target(), .commit_id = 1, .gen = 1, .tick = tick,
                                 .ir_hash = d->ir_hash, .state_type_hash = d->state_type_hash};
}

static int cmd_decode(const char *cell, const char *file, uint64_t tick, uint64_t json_limit)
{
    const zorn_cell_descriptor_t *desc = describe(cell);
    zorn_zornstate_anchor_t anchor = bench_anchor(desc, tick);
    bool hwm_reset = reset_hwm();
    uint64_t hwm0 = status_kib("VmHWM"), rss0 = status_kib("VmRSS");
    uint64_t t0 = now_ns();
    int fd = open(file, O_RDONLY | O_CLOEXEC);
    if (fd < 0) die("open %s: %s", file, strerror(errno));
    zorn_zornstate_reader_t reader;
    if (!zorn_zornstate_fd_reader(fd, &reader)) die("%s is not a regular file", file);
    void *state = NULL;
    zorn_domain_t *domain = NULL;
    zorn_zornstate_error_t ae = {0};
    zorn_zornstate_decode_opts_t opts = {0};
    if (!zorn_zornstate_decode(&reader, &anchor, desc->types, desc->state_type, &opts, &state, &domain, &ae))
        die("decode %s: %s: %s at %" PRIu64, file, ae.code, ae.reason, ae.offset);
    uint64_t t1 = now_ns();
    close(fd);
    uint64_t hwm1 = status_kib("VmHWM"), rss1 = status_kib("VmRSS"), maxrss = maxrss_kib();
    digest_result_t d = state_digest(desc, state);
    const char *reason = NULL;
    bool valid = zorn_reflect_validate(desc->types, desc->state_type, state, &reason);

    zorn_json_t j = {0};
    zorn_json_object_begin(&j);
    kv_u64(&j, "decode_ns", t1 - t0);
    kv_u64(&j, "file_bytes", reader.size);
    kv_u64(&j, "domain_bytes", zorn_domain_bytes(domain));
    kv_u64(&j, "domain_blocks", zorn_domain_count(domain));
    kv_bool(&j, "valid", valid);
    kv_bool(&j, "hwm_reset", hwm_reset);
    kv_u64(&j, "vm_hwm_before_kib", hwm0);
    kv_u64(&j, "vm_rss_before_kib", rss0);
    kv_u64(&j, "vm_hwm_after_kib", hwm1);
    kv_u64(&j, "vm_rss_after_kib", rss1);
    kv_u64(&j, "ru_maxrss_kib", maxrss);
    kv_digest(&j, "digest", &d);
    kv_json_digest(&j, desc, state, &d, json_limit);
    {
        /* Re-encoding the restored state under the same anchor must give the same file. */
        zorn_sha256_t sha;
        zorn_sha256_init(&sha);
        if (!zorn_zornstate_encode(desc->types, desc->state_type, state, &anchor, sha_sink, &sha, NULL, &ae))
            die("re-encode: %s: %s", ae.code, ae.reason);
        unsigned char out[32];
        char hex[65];
        zorn_sha256_final(&sha, out);
        zorn_sha256_hex(out, hex);
        kv_str(&j, "reencode_sha256", hex);
    }
    zorn_json_object_end(&j);
    emit(&j);
    zorn_domain_destroy(domain);
    return 0;
}

/* ---- Children from the parent ----------------------------------------------------------- */

typedef struct {
    char *text;
    zorn_json_doc_t doc;
    const zorn_json_value_t *root;
} child_t;

static child_t run_child(char *const argv[])
{
    int pipefd[2];
    if (pipe(pipefd) != 0) die("pipe: %s", strerror(errno));
    fflush(stdout);
    pid_t pid = fork();
    if (pid < 0) die("fork: %s", strerror(errno));
    if (pid == 0) {
        dup2(pipefd[1], STDOUT_FILENO);
        close(pipefd[0]);
        close(pipefd[1]);
        execv("/proc/self/exe", argv);
        _exit(127);
    }
    close(pipefd[1]);
    size_t len = 0, cap = 4096;
    char *buf = malloc(cap);
    for (;;) {
        if (len + 1 >= cap && !(buf = realloc(buf, cap *= 2))) die("out of memory");
        ssize_t n = read(pipefd[0], buf + len, cap - len - 1);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        len += (size_t)n;
    }
    close(pipefd[0]);
    buf[len] = 0;
    int status;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    child_t c = {.text = buf};
    zorn_json_error_t je;
    if (!zorn_json_parse(&c.doc, buf, len, &je)) die("%s child printed no JSON: %.300s", argv[1], buf);
    c.root = zorn_json_root(&c.doc);
    const zorn_json_value_t *e = zorn_json_get(&c.doc, c.root, "error");
    if (e) die("%s child failed: %s", argv[1], zorn_json_get_string(&c.doc, e, NULL));
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) die("%s child exited abnormally", argv[1]);
    return c;
}

static void child_free(child_t *c)
{
    zorn_json_doc_destroy(&c->doc);
    free(c->text);
}

static const char *child_digest(const child_t *c)
{
    const zorn_json_value_t *d = zorn_json_get(&c->doc, c->root, "digest");
    const zorn_json_value_t *s = d ? zorn_json_get(&c->doc, d, "sha256") : NULL;
    return s ? zorn_json_get_string(&c->doc, s, NULL) : "";
}

static const char *child_str(const child_t *c, const char *key)
{
    const zorn_json_value_t *v = zorn_json_get(&c->doc, c->root, key);
    const char *s = v ? zorn_json_get_string(&c->doc, v, NULL) : NULL;
    return s ? s : "";
}

static void kv_child(zorn_json_t *j, const char *k, const child_t *c)
{
    zorn_json_key(j, k);
    zorn_json_raw(j, c->text, strcspn(c->text, "\n"));
}

/* ---- run -------------------------------------------------------------------------------- */

typedef struct {
    zorn_store_t *s;
    zorn_host_t *h;
} session_t;

static void make_dir(const char *p)
{
    if (mkdir(p, 0700) != 0 && errno != EEXIST) die("mkdir %s: %s", p, strerror(errno));
}

static void append_torn_tail(const char *journal, uint64_t seq)
{
    int fd = open(journal, O_WRONLY | O_APPEND | O_CLOEXEC);
    if (fd < 0) die("open %s: %s", journal, strerror(errno));
    char line[128];
    int n = snprintf(line, sizeof line, "{\"seq\":%" PRIu64 ",\"type\":\"checkpoint\",\"commit\":1,\"ge", seq);
    if (write(fd, line, (size_t)n) != n || fsync(fd) != 0) die("cannot append the torn journal tail");
    close(fd);
}

static int cmd_run(const char *cell, const char *dir, unsigned reps, unsigned checkpoints, uint64_t json_limit,
                   bool keep)
{
    make_dir(dir);
    char *store_dir = fmt("%s/store", dir), *gen_dir = fmt("%s/gen", dir), *work = fmt("%s/work", dir);
    char *journal = fmt("%s/journal.ndjson", store_dir);
    make_dir(gen_dir);
    make_dir(work);

    /* 1. A store whose root commit runs init: the sized state and the start-up checkpoint. */
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.so_path = cell;
    cfg.gen_dir = gen_dir;
    cfg.start_paused = true;
    zorn_store_options_t o = {.dir = store_dir};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_json_t ej = {0};
    session_t se;
    bool hwm_reset = reset_hwm();
    uint64_t create_hwm0 = status_kib("VmHWM");
    uint64_t t0 = now_ns();
    if (!(se.s = zorn_store_open(&o, &cfg, &err))) die("zorn_store_open: %s", host_error_text(&ej, &err));
    uint64_t t1 = now_ns();
    if (!(se.h = zorn_host_create(&cfg, &ej))) die("zorn_host_create: %s", host_error_text(&ej, &err));
    uint64_t t2 = now_ns();
    if (!zorn_store_attach(se.s, se.h, &err)) die("zorn_store_attach: %s", host_error_text(&ej, &err));
    uint64_t t3 = now_ns();
    uint64_t create_hwm1 = status_kib("VmHWM");
    const zorn_cell_descriptor_t *desc = zorn_host_active_descriptor(se.h);
    const void *state = zorn_host_live_state(se.h);
    uint64_t live_domain_bytes = zorn_domain_bytes(zorn_host_live_domain(se.h));
    uint64_t live_domain_blocks = zorn_domain_count(zorn_host_live_domain(se.h));
    uint64_t tick = zorn_host_tick_count(se.h);
    /* desc dies with the host (step 7): keep its identity. */
    char *cell_name = fmt("%s", desc->cell_name), *ir_hash = fmt("%s", desc->ir_hash);
    char *state_hash = fmt("%s", desc->state_type_hash);

    /* 2. Digests before checkpointing. */
    digest_result_t before = state_digest(desc, state);
    char jhex[65] = "";
    uint64_t json_bytes = 0;
    bool have_json = before.live_bytes <= json_limit && json_digest(desc, state, jhex, &json_bytes);
    uint64_t payload = 0;
    zorn_zornstate_error_t ae = {0};
    if (!zorn_zornstate_payload_size(desc->types, desc->state_type, state, &payload, &ae))
        die("payload size: %s: %s", ae.code, ae.reason);
    zorn_zornstate_anchor_t anchor = bench_anchor(desc, tick);

    /* 3. Serialization alone (CPU): encoder + CRC into a counting sink. */
    uint64_t ser[MAX_REPS], file_bytes = 0;
    for (unsigned r = 0; r < reps; r++) {
        uint64_t counted = 0, total = 0;
        uint64_t a = now_ns();
        if (!zorn_zornstate_encode(desc->types, desc->state_type, state, &anchor, count_sink, &counted, &total, &ae))
            die("encode: %s: %s", ae.code, ae.reason);
        ser[r] = now_ns() - a;
        if (counted != total) die("encoder reported %" PRIu64 " bytes, sink saw %" PRIu64, total, counted);
        file_bytes = total;
    }

    /* 4. Durable file write, as checkpoint_file in store.c: temporary file, encode through an
     *    unbuffered fd sink, fsync, close, rename, directory sync. */
    uint64_t wr[MAX_REPS], fs[MAX_REPS], pub[MAX_REPS], tot[MAX_REPS], sink_calls = 0;
    char *final = fmt("%s/bench.zornstate", work), *tmp = fmt("%s/.tmp-bench.zornstate", work);
    for (unsigned r = 0; r < reps; r++) {
        unlink(final);
        sync_dir(work);
        uint64_t a = now_ns();
        fd_sink_t sink = {.fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600)};
        if (sink.fd < 0) die("open %s: %s", tmp, strerror(errno));
        uint64_t total = 0;
        if (!zorn_zornstate_encode(desc->types, desc->state_type, state, &anchor, fd_sink, &sink, &total, &ae))
            die("encode to %s: %s: %s (%s)", tmp, ae.code, ae.reason, strerror(errno));
        uint64_t b = now_ns();
        if (fsync(sink.fd) != 0) die("fsync: %s", strerror(errno));
        uint64_t c = now_ns();
        if (close(sink.fd) != 0 || rename(tmp, final) != 0 || !sync_dir(work)) die("publish: %s", strerror(errno));
        uint64_t e = now_ns();
        wr[r] = b - a;
        fs[r] = c - b;
        pub[r] = e - c;
        tot[r] = e - a;
        sink_calls = sink.calls;
    }
    uint64_t disk_alloc = 0, disk_size = file_size(final, &disk_alloc);
    if (disk_size != file_bytes) die("file has %" PRIu64 " bytes, encoder %" PRIu64, disk_size, file_bytes);

    /* 5. Store checkpoints through the host method. */
    uint64_t ck[MAX_REPS];
    for (unsigned r = 0; r < checkpoints; r++) {
        zorn_json_doc_t doc = {0};
        const char *req = "{\"v\":1,\"id\":\"b\",\"method\":\"checkpoint\",\"params\":{}}";
        if (!zorn_json_parse(&doc, req, strlen(req), NULL)) die("request");
        zorn_json_t reply = {0};
        uint64_t a = now_ns();
        zorn_host_request(se.h, &doc, zorn_json_root(&doc), &reply);
        ck[r] = now_ns() - a;
        const char *text = zorn_json_data(&reply);
        if (!text || !strstr(text, "\"ok\":true")) die("checkpoint failed: %s", text ? text : "(no reply)");
        zorn_json_destroy(&reply);
        zorn_json_doc_destroy(&doc);
    }
    uint64_t journal_bytes = file_size(journal, NULL), journal_records = count_lines(journal);

    /* 6. Crash as after kill -9, then a torn line from an interrupted append. The live state
     *    goes away here, so no later step holds two copies of the state at once. */
    zorn_host_destroy(se.h);
    zorn_store_close(se.s);
    desc = NULL;
    state = NULL;
    if (truncate(journal, (off_t)journal_bytes) != 0) die("truncate: %s", strerror(errno));
    remove_tree(gen_dir);

    /* 7. Warm decode in this process (page cache hot): codec read throughput without I/O,
     *    with the type table of a private load of the cell (the host's copy is unloaded). */
    uint64_t warm[MAX_REPS];
    {
        const zorn_cell_descriptor_t *wdesc = describe(cell);
        anchor = bench_anchor(wdesc, tick);
        for (unsigned r = 0; r < reps; r++) {
            int fd = open(final, O_RDONLY | O_CLOEXEC);
            zorn_zornstate_reader_t reader;
            if (fd < 0 || !zorn_zornstate_fd_reader(fd, &reader)) die("open %s", final);
            void *st = NULL;
            zorn_domain_t *dom = NULL;
            zorn_zornstate_decode_opts_t opts = {0};
            uint64_t a = now_ns();
            if (!zorn_zornstate_decode(&reader, &anchor, wdesc->types, wdesc->state_type, &opts, &st, &dom, &ae))
                die("warm decode: %s: %s", ae.code, ae.reason);
            warm[r] = now_ns() - a;
            close(fd);
            if (r == 0) {
                digest_result_t d = state_digest(wdesc, st);
                if (strcmp(d.hex, before.hex)) die("warm decode digest %s != %s", d.hex, before.hex);
            }
            zorn_domain_destroy(dom);
        }
    }

    /* 8. Cold children. */
    char *ckpt_dir = fmt("%s/checkpoints", store_dir);
    char *newest = NULL;
    {
        DIR *d = opendir(ckpt_dir);
        uint64_t best = 0;
        struct dirent *e;
        while (d && (e = readdir(d))) {
            char *end;
            uint64_t seq = strtoull(e->d_name, &end, 10);
            if (end != e->d_name && !strcmp(end, ".zornstate") && seq >= best) {
                best = seq;
                free(newest);
                newest = fmt("%s/%s", ckpt_dir, e->d_name);
            }
        }
        if (d) closedir(d);
        if (!newest) die("no checkpoint in %s", ckpt_dir);
    }
    uint64_t store_ckpt_alloc = 0, store_ckpt_bytes = file_size(newest, &store_ckpt_alloc);

    append_torn_tail(journal, journal_records + 100);
    char *gen2 = fmt("%s/gen-restore", dir);
    make_dir(gen2);
    drop_cache_tree(store_dir);
    double resident_restore = resident_fraction(newest);
    char limit_s[32];
    snprintf(limit_s, sizeof limit_s, "%" PRIu64, json_limit);
    char *rargv[] = {"checkpoint_bench", "restore", "--store", store_dir, "--gen-dir", gen2,
                     "--json-digest-limit", limit_s, NULL};
    child_t restore = run_child(rargv);
    remove_tree(gen2);

    drop_cache_file(final);
    double resident_decode = resident_fraction(final);
    char tick_s[32];
    snprintf(tick_s, sizeof tick_s, "%" PRIu64, tick);
    char *dargv[] = {"checkpoint_bench", "decode", "--cell", (char *)cell, "--file", final, "--tick", tick_s,
                     "--json-digest-limit", limit_s, NULL};
    child_t decode = run_child(dargv);
    char file_sha[65];
    sha_file(final, file_sha);

    bool restore_match = !strcmp(child_digest(&restore), before.hex);
    bool decode_match = !strcmp(child_digest(&decode), before.hex);
    const char *rj = child_str(&restore, "reflect_json_sha256"), *dj = child_str(&decode, "reflect_json_sha256");
    bool json_match = !have_json || (!strcmp(rj, jhex) && !strcmp(dj, jhex));
    bool reencode_match = !strcmp(child_str(&decode, "reencode_sha256"), file_sha);

    /* 9. Report. */
    zorn_json_t j = {0};
    zorn_json_object_begin(&j);
    kv_str(&j, "cell", cell_name);
    kv_str(&j, "ir_hash", ir_hash);
    kv_str(&j, "state_type_hash", state_hash);
    kv_u64(&j, "reps", reps);
    zorn_json_key(&j, "create");
    zorn_json_object_begin(&j);
    kv_u64(&j, "store_open_ns", t1 - t0);
    kv_u64(&j, "host_create_ns", t2 - t1);
    kv_u64(&j, "attach_ns", t3 - t2);
    kv_bool(&j, "hwm_reset", hwm_reset);
    kv_u64(&j, "vm_hwm_before_kib", create_hwm0);
    kv_u64(&j, "vm_hwm_after_kib", create_hwm1);
    kv_u64(&j, "live_domain_bytes", live_domain_bytes);
    kv_u64(&j, "live_domain_blocks", live_domain_blocks);
    zorn_json_object_end(&j);
    kv_digest(&j, "digest_before", &before);
    if (have_json) {
        kv_str(&j, "reflect_json_sha256", jhex);
        kv_u64(&j, "reflect_json_bytes", json_bytes);
    }
    kv_u64(&j, "payload_bytes", payload);
    kv_u64(&j, "file_bytes", file_bytes);
    kv_u64(&j, "disk_allocated_bytes", disk_alloc);
    kv_u64(&j, "store_checkpoint_bytes", store_ckpt_bytes);
    kv_u64(&j, "store_checkpoint_allocated_bytes", store_ckpt_alloc);
    kv_f64(&j, "amplification_file_vs_native", (double)file_bytes / (double)before.live_bytes);
    kv_f64(&j, "amplification_disk_vs_native", (double)disk_alloc / (double)before.live_bytes);
    kv_f64(&j, "file_overhead_vs_payload", (double)file_bytes / (double)payload);
    kv_samples(&j, "serialize", ser, reps);
    kv_f64(&j, "serialize_mib_s", mib_s(file_bytes, median(ser, reps)));
    kv_samples(&j, "write", wr, reps);
    kv_samples(&j, "fsync", fs, reps);
    kv_samples(&j, "rename_dirsync", pub, reps);
    kv_samples(&j, "durable_write", tot, reps);
    kv_u64(&j, "write_syscalls", sink_calls);
    kv_f64(&j, "write_mib_s", mib_s(file_bytes, median(wr, reps)));
    kv_f64(&j, "durable_write_mib_s", mib_s(file_bytes, median(tot, reps)));
    kv_samples(&j, "warm_decode", warm, reps);
    kv_f64(&j, "warm_read_mib_s", mib_s(file_bytes, median(warm, reps)));
    if (checkpoints) {
        kv_samples(&j, "store_checkpoint", ck, checkpoints);
        kv_f64(&j, "store_checkpoint_mib_s", mib_s(store_ckpt_bytes, median(ck, checkpoints)));
    }
    kv_u64(&j, "journal_bytes", journal_bytes);
    kv_u64(&j, "journal_records", journal_records);
    kv_f64(&j, "page_cache_resident_before_restore", resident_restore);
    kv_f64(&j, "page_cache_resident_before_decode", resident_decode);
    kv_child(&j, "restore", &restore);
    kv_child(&j, "decode", &decode);
    {
        uint64_t ns = 0, dns = 0;
        const zorn_json_value_t *v = zorn_json_get(&restore.doc, restore.root, "total_ns");
        if (v) zorn_json_get_u64(v, &ns);
        v = zorn_json_get(&decode.doc, decode.root, "decode_ns");
        if (v) zorn_json_get_u64(v, &dns);
        kv_f64(&j, "cold_restore_mib_s", mib_s(store_ckpt_bytes, ns));
        kv_f64(&j, "cold_read_mib_s", mib_s(file_bytes, dns));
    }
    kv_bool(&j, "restore_digest_match", restore_match);
    kv_bool(&j, "decode_digest_match", decode_match);
    kv_bool(&j, "reflect_json_compared", have_json);
    kv_bool(&j, "reflect_json_match", json_match);
    kv_str(&j, "file_sha256", file_sha);
    kv_bool(&j, "reencode_match", reencode_match);
    zorn_json_object_end(&j);
    if (!json_match || !reencode_match)
        die("reflection JSON digest match %d, re-encoded file match %d", json_match, reencode_match);
    if (!restore_match || !decode_match)
        die("digest mismatch: before %s, restore %s, decode %s", before.hex, child_digest(&restore),
            child_digest(&decode));
    emit(&j);
    if (!keep) remove_tree(dir);
    child_free(&restore);
    child_free(&decode);
    char *owned[] = {store_dir, gen_dir, work, journal, cell_name, ir_hash, state_hash, final, tmp, ckpt_dir, newest, gen2};
    for (size_t i = 0; i < sizeof owned / sizeof owned[0]; i++) free(owned[i]);
    zorn_json_destroy(&ej);
    return 0;
}

/* ---- main ------------------------------------------------------------------------------- */

static const char *opt(int argc, char **argv, const char *name, const char *fallback)
{
    for (int i = 2; i + 1 < argc; i++)
        if (!strcmp(argv[i], name)) return argv[i + 1];
    return fallback;
}

static bool has_flag(int argc, char **argv, const char *name)
{
    for (int i = 2; i < argc; i++)
        if (!strcmp(argv[i], name)) return true;
    return false;
}

static uint64_t num(const char *s, const char *what)
{
    char *end;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (errno || end == s || *end) die("invalid %s: %s", what, s);
    return v;
}

static int real_main(int argc, char **argv)
{
    if (argc < 2) die("usage: checkpoint_bench run|decode|restore ...");
    const char *cmd = argv[1];
    if (!strcmp(cmd, "restore")) {
        const char *store = opt(argc, argv, "--store", NULL), *gen = opt(argc, argv, "--gen-dir", NULL);
        if (!store || !gen) die("restore needs --store and --gen-dir");
        return cmd_restore(store, gen, num(opt(argc, argv, "--json-digest-limit", "4194304"), "--json-digest-limit"));
    }
    const char *cell = opt(argc, argv, "--cell", NULL);
    if (!cell) die("%s needs --cell", cmd);
    if (!strcmp(cmd, "decode")) {
        const char *file = opt(argc, argv, "--file", NULL);
        if (!file) die("decode needs --file");
        return cmd_decode(cell, file, num(opt(argc, argv, "--tick", "0"), "--tick"),
                          num(opt(argc, argv, "--json-digest-limit", "4194304"), "--json-digest-limit"));
    }
    if (!strcmp(cmd, "run")) {
        const char *dir = opt(argc, argv, "--dir", NULL);
        if (!dir) die("run needs --dir");
        uint64_t reps = num(opt(argc, argv, "--reps", "3"), "--reps");
        uint64_t cks = num(opt(argc, argv, "--checkpoints", "3"), "--checkpoints");
        if (reps < 1 || reps > MAX_REPS || cks > MAX_REPS) die("--reps must be 1..%d, --checkpoints 0..%d", MAX_REPS, MAX_REPS);
        uint64_t limit = num(opt(argc, argv, "--json-digest-limit", "4194304"), "--json-digest-limit");
        return cmd_run(cell, dir, (unsigned)reps, (unsigned)cks, limit, has_flag(argc, argv, "--keep"));
    }
    die("unknown command %s", cmd);
}

/* The guard needs a cell thread with a fixed stack mapping, as in zorn-host. */
typedef struct { int argc; char **argv; int status; } main_args_t;

static void *cell_main(void *arg)
{
    main_args_t *a = arg;
    a->status = real_main(a->argc, a->argv);
    return NULL;
}

int main(int argc, char **argv)
{
    main_args_t a = {argc, argv, 2};
    if (zorn_host_run_cell_thread(0, cell_main, &a, NULL) != 0) die("cannot start the cell thread");
    return a.status;
}
