#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE /* MAP_ANONYMOUS and MAP_STACK for the cell-thread stack */
#include "agentlang_host.h"
#include "agentlang_host_base.h"
#include "agentlang_resource.h"
#include "agentlang_native.h"
#include "agentlang_platform.h"
#include "agentlang_reflect.h"

#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define NS_PER_MS UINT64_C(1000000)
#define NS_PER_SEC UINT64_C(1000000000)
#define DEFAULT_CELL_STACK ((size_t)16 * 1024 * 1024)
static const char invalid_state_message[] =
    "live state failed structural validation; restore a snapshot or restart from a checkpoint";

/* ==== Internal types ======================================================== */

struct al_host_image {
    void *dl;
    char *path;
    const void *desc;
};

/* A loaded cell image with its imports resolved; shared by the generations running it. */
typedef struct code {
    al_host_image_t *image;
    const al_cell_descriptor_t *d;
    al_fnptr_t *imports;
    char ir_hash[65], state_hash[65];
    unsigned refs;
} code_t;

/* A state instance owns one allocation domain (DESIGN.md §7.7). */
typedef struct inst {
    void *state;
    al_domain_t *domain;
    uint64_t tick;
    bool invalid; /* quarantine belongs to this instance, not the process or its fault history */
} inst_t;

/* A committed generation: the active one or one in the history ring. */
typedef struct gen_rec {
    uint64_t gen, seq;
    size_t entry; /* index of its commit in the history */
    code_t *code;
    inst_t snap;  /* pre-commit snapshot taken when it was superseded */
} gen_rec_t;

struct al_host_snapshot {
    inst_t inst;
};

typedef struct method {
    char *name;
    al_host_method_fn fn;
    void *user;
} method_t;

struct al_host_reply {
    al_json_t json;
    const al_json_doc_t *doc;
    const al_json_value_t *id;
    int open; /* 0: nothing written, 1: result or details open, 2: complete */
    bool error;
    uint32_t wire; /* envelope version: 1, or 3 on a negotiated managed stream */
};

typedef struct host_ctx {
    al_ctx_host_t base; /* ctx->host points here; base must stay first */
    al_host_t *host;
} host_ctx_t;

struct al_host {
    al_resources_t resources;
    al_ctx_t ctx;
    host_ctx_t hctx;
    al_host_api_t api;
    al_guard_t *guard;
    al_host_config_t cfg;
    char *gen_dir, *cell_name;
    uint64_t image_counter;
    size_t images_loaded;

    gen_rec_t active;
    inst_t live;
    gen_rec_t ring[AL_HOST_RING]; /* superseded generations, oldest first */
    uint32_t ring_len;

    int status;
    al_host_fault_t last_fault;
    bool tainted, dirty, shutdown_done, stopped;
    uint64_t next_gen, next_seq, since_check;
    char **grants;
    uint32_t grant_count;

    al_host_history_entry_t *hist;
    size_t hist_len, hist_cap;
    size_t hist_reserved; /* slots promised to commits in flight (hist_len + reserved <= cap) */
    method_t *methods;
    size_t method_count, method_cap;

    bool scheduled_step_started;
    /* prev_step_start and last_step_end bracket the most recent step on CLOCK_MONOTONIC. */
    uint64_t prev_step_start, last_step_end, last_step_ns, max_step_ns, total_step_ns, timed_steps;

    _Atomic uint64_t step_started;
    _Atomic bool exit_requested;
    _Atomic int exit_status;
};

static uint64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * NS_PER_SEC + (uint64_t)t.tv_nsec;
}

static int64_t wall_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void copy_text(char *dst, size_t cap, const char *src)
{
    snprintf(dst, cap, "%s", src ? src : "");
}

static bool same(const char *a, const char *b)
{
    return a == b || (a && b && strcmp(a, b) == 0);
}

/* ==== Errors and fault records ============================================== */

void al_host_error_init(al_host_error_t *e)
{
    memset(e, 0, sizeof(*e));
    e->rolled_back = -1;
    e->fault.invariant_index = -1;
}

void al_host_error_set(al_host_error_t *e, const char *code, const char *fmt, ...)
{
    va_list args;
    e->code = code;
    va_start(args, fmt);
    vsnprintf(e->message, sizeof(e->message), fmt, args);
    va_end(args);
}

static al_host_detail_t *add_detail(al_host_error_t *e, const char *key, al_host_detail_kind_t kind)
{
    if (e->detail_count == AL_HOST_MAX_DETAILS) return NULL;
    al_host_detail_t *d = &e->details[e->detail_count++];
    memset(d, 0, sizeof(*d));
    d->key = key;
    d->kind = kind;
    return d;
}

void al_host_error_str(al_host_error_t *e, const char *key, const char *value)
{
    al_host_detail_t *d = add_detail(e, key, value ? AL_DETAIL_STRING : AL_DETAIL_NULL);
    if (d && value) copy_text(d->str, sizeof(d->str), value);
}

void al_host_error_u64(al_host_error_t *e, const char *key, uint64_t value)
{
    al_host_detail_t *d = add_detail(e, key, AL_DETAIL_U64);
    if (d) d->u64 = value;
}

void al_host_error_bool(al_host_error_t *e, const char *key, bool value)
{
    al_host_detail_t *d = add_detail(e, key, AL_DETAIL_BOOL);
    if (d) d->u64 = value;
}

static bool kv_str(al_json_t *j, const char *k, const char *v)
{
    return al_json_key(j, k) && (v ? al_json_string(j, v) : al_json_null(j));
}

static bool kv_u64(al_json_t *j, const char *k, uint64_t v)
{
    return al_json_key(j, k) && al_json_u64(j, v);
}

static bool kv_bool(al_json_t *j, const char *k, bool v)
{
    return al_json_key(j, k) && al_json_bool(j, v);
}

static bool kv_opt_u64(al_json_t *j, const char *k, bool has, uint64_t v)
{
    return al_json_key(j, k) && (has ? al_json_u64(j, v) : al_json_null(j));
}

bool al_host_fault_is_timeout(const al_host_fault_t *f)
{
    return f->trapped && (f->forced || f->code == AL_TRAP_DEADLINE);
}

bool al_host_fault_write(al_json_t *j, const al_host_fault_t *f)
{
    if (!f->present) return al_json_null(j);
    bool ok = al_json_object_begin(j) && kv_str(j, "kind", f->kind) &&
              kv_str(j, "phase", f->phase);
    if (ok && f->trapped) {
        /* A forced landing stopped a deadline overrun that never reached a safepoint.
         * A signal has no site, nor has the guard's own stack check. */
        ok = kv_str(j, "trap", f->forced ? "TRAP_DEADLINE" : al_trap_name(f->code)) &&
             kv_u64(j, "code", f->code) &&
             kv_opt_u64(j, "site", !f->signo && f->site != AL_GUARD_DISPATCH_SITE, f->site) &&
             kv_str(j, "function", f->has_site ? f->function : NULL) &&
             kv_opt_u64(j, "line", f->has_site, f->line) &&
             kv_opt_u64(j, "column", f->has_site, f->column) &&
             kv_str(j, "expr", f->has_site ? f->expr : NULL);
        if (ok && f->signo)
            ok = kv_u64(j, "signal", (uint64_t)f->signo) && kv_bool(j, "forced", f->forced);
    }
    if (ok && f->invariant_index >= 0)
        ok = kv_u64(j, "invariant_index", (uint64_t)f->invariant_index) &&
             kv_str(j, "invariant", f->invariant);
    else if (ok && strcmp(f->kind, "invariant") == 0)
        ok = al_json_key(j, "invariant_index") && al_json_null(j) && kv_str(j, "invariant", NULL);
    ok = ok && kv_u64(j, "tick", f->tick) && kv_u64(j, "gen", f->gen) &&
         kv_bool(j, "tainted", f->tainted);
    if (ok && f->validated)
        ok = al_json_key(j, "validation") && al_json_object_begin(j) &&
             kv_bool(j, "valid", f->valid) &&
             kv_str(j, "reason", f->valid ? NULL : f->validate_reason) && al_json_object_end(j);
    return ok && al_json_object_end(j);
}

static bool write_details(al_json_t *j, const al_host_error_t *e)
{
    bool ok = true;
    for (uint32_t i = 0; ok && i < e->detail_count; i++) {
        const al_host_detail_t *d = &e->details[i];
        ok = al_json_key(j, d->key);
        switch (d->kind) {
        case AL_DETAIL_STRING: ok = ok && al_json_string(j, d->str); break;
        case AL_DETAIL_U64: ok = ok && al_json_u64(j, d->u64); break;
        case AL_DETAIL_BOOL: ok = ok && al_json_bool(j, d->u64 != 0); break;
        case AL_DETAIL_NULL: ok = ok && al_json_null(j); break;
        }
    }
    if (ok && e->rolled_back >= 0) ok = kv_bool(j, "rolled_back", e->rolled_back != 0);
    if (ok && e->fault.present) ok = al_json_key(j, "fault") && al_host_fault_write(j, &e->fault);
    return ok;
}

bool al_host_error_write(al_json_t *j, const al_host_error_t *e)
{
    return al_json_object_begin(j) && kv_str(j, "code", e->code ? e->code : "E_INTERNAL") &&
           kv_str(j, "message", e->message) && al_json_key(j, "details") &&
           al_json_object_begin(j) && write_details(j, e) && al_json_object_end(j) &&
           al_json_object_end(j);
}

void al_host_fault_describe(al_host_t *host, const al_trap_site_t *sites, uint32_t count,
                            const al_guard_result_t *r, const char *phase, al_host_fault_t *f)
{
    memset(f, 0, sizeof(*f));
    f->present = true;
    f->invariant_index = -1;
    f->phase = phase;
    f->trapped = r->kind != AL_GUARD_OK;
    f->kind = r->kind == AL_GUARD_SIGNAL ? "signal" : "trap";
    f->code = r->code;
    f->site = r->site;
    f->signo = r->signo;
    f->forced = r->forced;
    f->tainted = r->tainted || r->kind == AL_GUARD_SIGNAL;
    /* Site ids index the trap-site table of the code that ran. */
    if (r->kind == AL_GUARD_TRAP && sites && r->site < count) {
        const al_trap_site_t *s = &sites[r->site];
        f->has_site = true;
        copy_text(f->function, sizeof(f->function), s->fn);
        copy_text(f->expr, sizeof(f->expr), s->what);
        f->line = s->line;
        f->column = s->col;
    }
    if (host) {
        f->tick = host->live.tick;
        f->gen = host->active.gen;
    }
}

/* ==== Images and code ======================================================= */

static int copy_file(const char *src, const char *dst)
{
    int in = open(src, O_RDONLY | O_CLOEXEC);
    if (in < 0) return errno;
    struct stat st;
    if (fstat(in, &st) != 0) {
        int e = errno ? errno : EINVAL;
        close(in);
        return e;
    }
    if (!S_ISREG(st.st_mode)) {
        close(in);
        return EINVAL;
    }
    int out = open(dst, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0700);
    if (out < 0) {
        int e = errno;
        close(in);
        return e;
    }
    char buf[65536];
    int err = 0;
    for (;;) {
        ssize_t n = read(in, buf, sizeof(buf));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            if (n < 0) err = errno;
            break;
        }
        for (ssize_t done = 0; done < n;) {
            ssize_t w = write(out, buf + done, (size_t)(n - done));
            if (w < 0 && errno == EINTR) continue;
            if (w < 0) {
                err = errno;
                break;
            }
            done += w;
        }
        if (err) break;
    }
    close(in);
    if (close(out) != 0 && !err) err = errno;
    if (err) unlink(dst);
    return err;
}

typedef const al_cell_descriptor_t *(*cell_describe_fn)(void);
typedef const al_unit_descriptor_t *(*unit_describe_fn)(void);
_Static_assert(sizeof(cell_describe_fn) == sizeof(void *), "dlsym result must fit a function pointer");

al_host_image_t *al_host_image_load(al_host_t *host, const char *so_path, const char *symbol,
                                    al_host_error_t *err)
{
    bool cell = same(symbol, AL_CELL_DESCRIBE_SYMBOL);
    if (!cell && !same(symbol, AL_UNIT_DESCRIBE_SYMBOL)) {
        al_host_error_set(err, "E_LOAD_FAILED", "unknown descriptor symbol");
        return NULL;
    }
    if (!so_path || !*so_path) {
        al_host_error_set(err, "E_LOAD_FAILED", "no shared object path");
        return NULL;
    }
    al_host_image_t *img = calloc(1, sizeof(*img));
    size_t cap = strlen(host->gen_dir) + 48;
    char *path = malloc(cap);
    if (!img || !path) {
        free(img);
        free(path);
        al_host_error_set(err, "E_OOM", "cannot allocate an image record");
        return NULL;
    }
    int rc;
    do {
        snprintf(path, cap, "%s/gen-%llu.so", host->gen_dir,
                 (unsigned long long)++host->image_counter);
        rc = copy_file(so_path, path);
    } while (rc == EEXIST);
    if (rc) {
        al_host_error_set(err, "E_LOAD_FAILED", "cannot copy %s into the generation directory: %s",
                          so_path, strerror(rc));
        al_host_error_str(err, "so_path", so_path);
        goto fail;
    }
    img->path = path;
    img->dl = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!img->dl) {
        const char *why = dlerror();
        al_host_error_set(err, "E_LOAD_FAILED", "dlopen failed: %s", why ? why : "unknown error");
        al_host_error_str(err, "so_path", so_path);
        unlink(path);
        goto fail;
    }
    void *sym = dlsym(img->dl, symbol);
    if (!sym) {
        al_host_error_set(err, "E_LOAD_FAILED", "the image does not export %s", symbol);
        al_host_error_str(err, "symbol", symbol);
        goto unload;
    }
    /* POSIX guarantees the conversion; copy it to stay within ISO C. */
    if (cell) {
        cell_describe_fn fn;
        memcpy(&fn, &sym, sizeof(fn));
        img->desc = fn();
    } else {
        unit_describe_fn fn;
        memcpy(&fn, &sym, sizeof(fn));
        img->desc = fn();
    }
    if (!img->desc) {
        al_host_error_set(err, "E_LOAD_FAILED", "%s returned no descriptor", symbol);
        goto unload;
    }
    host->images_loaded++;
    return img;

unload:
    dlclose(img->dl);
    unlink(path);
fail:
    free(path);
    free(img);
    return NULL;
}

const void *al_host_image_descriptor(const al_host_image_t *img) { return img->desc; }
const char *al_host_image_path(const al_host_image_t *img) { return img->path; }

void al_host_image_unload(al_host_t *host, al_host_image_t *img)
{
    if (!img) return;
    dlclose(img->dl);
    unlink(img->path);
    free(img->path);
    free(img);
    host->images_loaded--;
}

static bool hash_ok(const char *h, bool optional)
{
    if (!h) return optional;
    size_t n = strlen(h);
    return n > 0 && n <= 64;
}

/* initial: the program the host starts with, which may be run-once (no step, DESIGN.md §10.6.1). */
static const char *descriptor_problem(const al_cell_descriptor_t *d, bool initial)
{
    if (!d->cell_name || !*d->cell_name) return "missing cell name";
    if (!hash_ok(d->ir_hash, false) || !hash_ok(d->state_type_hash, false) ||
        !hash_ok(d->base_ir_hash, true) || !hash_ok(d->migrate_from_hash, true))
        return "malformed hash";
    if (!d->types || d->state_type >= d->type_count) return "missing state type";
    const al_type_desc_t *st = &d->types[d->state_type];
    if (!st->size || !st->align || st->align > 64 || (st->align & (st->align - 1)))
        return "invalid state layout";
    if (!d->init || (!d->step && !initial) || !d->check_invariants) return "missing lifecycle hook";
    if ((d->trap_site_count && !d->trap_sites) || (d->import_count && !d->imports) ||
        (d->cap_count && !d->caps) || (d->invariant_count && !d->invariants))
        return "missing table";
    for (uint32_t i = 0; i < d->import_count; i++)
        if (!d->imports[i].name || !d->imports[i].sig) return "malformed import";
    for (uint32_t i = 0; i < d->cap_count; i++)
        if (!d->caps[i]) return "malformed capability";
    for (uint32_t i = 0; i < d->invariant_count; i++)
        if (!d->invariants[i]) return "malformed invariant";
    return NULL;
}

static void code_unref(al_host_t *host, code_t *c)
{
    if (!c || --c->refs) return;
    al_host_image_unload(host, c->image);
    free(c->imports);
    free(c);
}

/* Gate 1 of DESIGN.md §7.3 up to the ABI check, plus descriptor sanity. */
/* Only abi_version and descriptor_size may be read before this check passes. */
static bool abi_gate(const al_cell_descriptor_t *d, bool initial, al_host_error_t *err)
{
    if (d->abi_version != AL_RT_ABI_VERSION || d->descriptor_size != sizeof(*d)) {
        al_host_error_set(err, "E_ABI_MISMATCH", "descriptor ABI %u (size %u), host ABI %u (size %zu)",
                          d->abi_version, d->descriptor_size, AL_RT_ABI_VERSION, sizeof(*d));
        al_host_error_u64(err, "abi_version", d->abi_version);
        al_host_error_u64(err, "expected_abi_version", AL_RT_ABI_VERSION);
        al_host_error_u64(err, "descriptor_size", d->descriptor_size);
        al_host_error_u64(err, "expected_descriptor_size", sizeof(*d));
        return false;
    }
    const char *problem = descriptor_problem(d, initial);
    if (problem) {
        al_host_error_set(err, "E_LOAD_FAILED", "malformed descriptor: %s", problem);
        return false;
    }
    uint32_t index;
    problem = al_reflect_types_problem(d->types, d->type_count, &index);
    if (problem) {
        al_host_error_set(err, "E_LOAD_FAILED", "malformed descriptor: type %u: %s", index, problem);
        al_host_error_u64(err, "type_index", index);
    }
    return problem == NULL;
}

static code_t *code_load(al_host_t *host, const char *so_path, bool initial, al_host_error_t *err)
{
    al_host_image_t *img = al_host_image_load(host, so_path, AL_CELL_DESCRIBE_SYMBOL, err);
    if (!img) return NULL;
    const al_cell_descriptor_t *d = img->desc;
    if (!abi_gate(d, initial, err)) {
        al_host_image_unload(host, img);
        return NULL;
    }
    code_t *c = calloc(1, sizeof(*c));
    al_fnptr_t *slots = c ? calloc(d->import_count ? d->import_count : 1, sizeof(*slots)) : NULL;
    if (!slots) {
        al_host_error_set(err, "E_OOM", "cannot allocate the code record");
        free(c);
        al_host_image_unload(host, img);
        return NULL;
    }
    c->image = img;
    c->d = d;
    c->imports = slots;
    c->refs = 1;
    copy_text(c->ir_hash, sizeof(c->ir_hash), d->ir_hash);
    copy_text(c->state_hash, sizeof(c->state_hash), d->state_type_hash);
    return c;
}

static bool granted(const char *const *grants, uint32_t n, const char *cap)
{
    for (uint32_t i = 0; i < n; i++)
        if (strcmp(grants[i], cap) == 0) return true;
    return false;
}

/* Gate 2 (imports and capabilities) against a (provisional) grant set. */
static bool resolve_into(al_host_t *host, const al_cell_descriptor_t *d, al_fnptr_t *slots,
                         const char *const *grants, uint32_t n, bool allow_run_once, al_host_error_t *err)
{
    if (host->cfg.controlled && granted(grants, n, "process")) {
        al_host_error_set(err, "E_CAP_NOT_GRANTED", "native child execution is unavailable on a controlled host");
        al_host_error_str(err, "cap", "process");
        return false;
    }
    al_platform_error_t pe = {0};
    if (!al_platform_resolve(d->imports, d->import_count, grants, n, allow_run_once, slots, &pe)) {
        al_host_error_set(err, pe.code, "import %s: %s", pe.name,
                          strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0
                              ? "its capability is not granted"
                              : "not provided for this execution mode, signature and capability");
        al_host_error_str(err, "import", pe.name);
        al_host_error_str(err, "sig", pe.actual_sig);
        if (strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0) {
            for (uint32_t i = 0; i < d->import_count; i++)
                if (same(d->imports[i].name, pe.name)) al_host_error_str(err, "cap", d->imports[i].cap);
        } else {
            al_host_error_str(err, "expected_sig", pe.expected_sig);
        }
        return false;
    }
    for (uint32_t i = 0; i < d->cap_count; i++) {
        if (!granted(grants, n, d->caps[i])) {
            al_host_error_set(err, "E_CAP_NOT_GRANTED", "declared capability %s is not granted",
                              d->caps[i]);
            al_host_error_str(err, "cap", d->caps[i]);
            return false;
        }
    }
    return true;
}

static bool resolve_imports(al_host_t *host, code_t *c, char *const *grants, uint32_t n, al_host_error_t *err)
{
    return resolve_into(host, c->d, c->imports, (const char *const *)grants, n, false, err);
}

/* ==== Grants ================================================================ */

static void grants_free(char **g, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++) free(g[i]);
    free(g);
}

static bool known_cap(const char *cap)
{
    size_t n;
    const char *const *caps = al_platform_caps(&n);
    for (size_t i = 0; i < n; i++)
        if (strcmp(caps[i], cap) == 0) return true;
    return false;
}

/* out = base followed by every name of extra not in base (deduplicated). */
static bool grants_union(char *const *base, uint32_t nb, const char *const *extra, uint32_t ne,
                         char ***out, uint32_t *nout)
{
    char **g = calloc((size_t)nb + ne + 1, sizeof(*g));
    uint32_t n = 0;
    if (!g) return false;
    for (uint32_t i = 0; i < nb + ne; i++) {
        const char *cap = i < nb ? base[i] : extra[i - nb];
        if (granted((const char *const *)g, n, cap)) continue;
        if (!(g[n] = strdup(cap))) {
            grants_free(g, n);
            return false;
        }
        n++;
    }
    *out = g;
    *nout = n;
    return true;
}

/* ==== Guarded invocation ==================================================== */

AL_SERVICE static al_domain_t *ctx_domain(al_ctx_t *ctx)
{
    return ((al_ctx_host_t *)ctx->host)->domain;
}

AL_SERVICE static void api_arena_init(al_ctx_t *ctx, al_arena_t *a, uint32_t size, uint32_t align)
{
    (void)ctx;
    al_arena_init_in(a, size, align);
}

AL_SERVICE static void api_arena_destroy(al_ctx_t *ctx, al_arena_t *a)
{
    al_arena_destroy_in(ctx_domain(ctx), a);
}

AL_SERVICE static al_handle_t api_arena_alloc(al_ctx_t *ctx, al_arena_t *a, const void *elem,
                                              uint32_t size, uint32_t site)
{
    al_handle_t h;
    if (!al_arena_alloc_in(ctx_domain(ctx), a, elem, size, &h)) al_guard_trap(ctx, AL_TRAP_OOM, site);
    return h;
}

AL_SERVICE static bool api_arena_free(al_ctx_t *ctx, al_arena_t *a, al_handle_t h)
{
    (void)ctx;
    return al_arena_free_in(a, h);
}

AL_SERVICE static void api_arena_clone_shape(al_ctx_t *ctx, const al_arena_t *src, al_arena_t *dst,
                                             uint32_t size, uint32_t align, uint32_t site)
{
    if (!al_arena_clone_shape_in(ctx_domain(ctx), src, dst, size, align))
        al_guard_trap(ctx, AL_TRAP_OOM, site);
}

AL_SERVICE static void api_bytes_grow(al_ctx_t *ctx, al_bytes_t *b, uint32_t site)
{
    if (!al_bytes_grow_in(ctx_domain(ctx), b)) al_guard_trap(ctx, AL_TRAP_OOM, site);
}

AL_SERVICE static void api_bytes_destroy(al_ctx_t *ctx, al_bytes_t *b)
{
    al_bytes_destroy_in(ctx_domain(ctx), b);
}

AL_SERVICE static void api_bytes_clone(al_ctx_t *ctx, const al_bytes_t *src, al_bytes_t *dst,
                                       uint32_t site)
{
    if (!al_bytes_clone_in(ctx_domain(ctx), src, dst)) al_guard_trap(ctx, AL_TRAP_OOM, site);
}

AL_SERVICE static void *api_seq_append(al_ctx_t *ctx, al_seq_t *s, size_t size, uint32_t site)
{
    void *slot = al_seq_append_in(ctx_domain(ctx), s, size);
    if (!slot) al_guard_trap(ctx, AL_TRAP_OOM, site);
    return slot;
}

AL_SERVICE static void api_seq_remove(al_ctx_t *ctx, al_seq_t *s, size_t i, size_t size,
                                      void *out, uint32_t site)
{
    if (!al_seq_remove_in(s, i, size, out)) al_guard_trap(ctx, AL_TRAP_INDEX_OOB, site);
}

void al_host_run_guarded(al_host_t *host, al_domain_t *domain, const al_fnptr_t *imports,
                         al_guard_fn fn, void *arg, uint32_t deadline_ms, al_guard_result_t *out)
{
    host->hctx.base.domain = domain;
    host->ctx.imports = imports;
    atomic_store(&host->step_started, now_ns());
    al_guard_run(host->guard, fn, arg, deadline_ms, out);
    /* Every outcome delivers the activation's log lines before the caller acts on it (§8.5). */
    al_platform_log_flush();
    atomic_store(&host->step_started, 0);
    host->hctx.base.domain = NULL;
    host->ctx.imports = NULL;
    if (out->kind == AL_GUARD_SIGNAL || out->tainted) host->tainted = true;
}

typedef struct call {
    const al_cell_descriptor_t *d;
    void *state;
    const void *input; /* invariants and migration read this state */
    double dt;
    int32_t violated;
} call_t;

/* One dispatch entry per descriptor function, with no switch: the qualified
 * native closure (runtime/qualification/check.py) bounds each entry's frame up
 * to its indirect call into the cell, and a jump table would hide that edge. */
AL_SERVICE static void call_init(al_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->init(ctx, c->state);
}

AL_SERVICE static void call_step(al_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->step(ctx, c->state, c->dt);
}

AL_SERVICE static void call_inv(al_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->violated = c->d->check_invariants(ctx, c->input);
}

AL_SERVICE static void call_migrate(al_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->migrate(ctx, c->input, c->state);
}

AL_SERVICE static void call_destroy(al_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->destroy(ctx, c->state);
}

static void invoke(al_host_t *host, const code_t *code, al_domain_t *domain, al_guard_fn entry,
                   call_t *c, uint32_t deadline_ms, al_guard_result_t *r)
{
    c->d = code->d;
    al_host_run_guarded(host, domain, code->imports, entry, c, deadline_ms, r);
}

/* ==== State instances ======================================================= */

static void inst_free(inst_t *i)
{
    if (i->domain) al_domain_destroy(i->domain);
    *i = (inst_t){0};
}

static bool inst_new(al_host_t *host, const al_cell_descriptor_t *d, inst_t *out)
{
    const al_type_desc_t *t = &d->types[d->state_type];
    *out = (inst_t){0};
    out->domain = al_domain_create(host->cfg.mem_limit);
    if (!out->domain) return false;
    out->state = al_domain_alloc(out->domain, t->size, t->align);
    if (!out->state) {
        inst_free(out);
        return false;
    }
    return true;
}

static bool inst_clone(al_host_t *host, const al_cell_descriptor_t *d, const inst_t *src, inst_t *dst)
{
    if (!inst_new(host, d, dst)) return false;
    if (!al_reflect_clone(d->types, d->state_type, src->state, dst->state, dst->domain)) {
        inst_free(dst);
        return false;
    }
    dst->tick = src->tick;
    return true;
}

typedef struct keep {
    al_domain_t *domain;
    bool check_owner;
} keep_t;

static bool keep_arena(const al_arena_t *a, uint32_t elem, void *user)
{
    (void)elem;
    const keep_t *k = user;
    al_domain_keep_block(k->domain, a->slots, k->check_owner);
    al_domain_keep_block(k->domain, a->gens, k->check_owner);
    return true;
}

static bool keep_bytes(const al_bytes_t *b, void *user)
{
    const keep_t *k = user;
    al_domain_keep_block(k->domain, b->data, k->check_owner);
    return true;
}

/* After a trapped invocation on a kept state: free the blocks that only the
 * abandoned call's locals referenced (DESIGN.md §7.7). */
static void reclaim(const al_cell_descriptor_t *d, const void *state, al_domain_t *domain,
                    bool check_owner)
{
    keep_t k = {domain, check_owner};
    al_domain_keep_block(domain, state, false);
    al_reflect_walk_owned(d->types, d->state_type, state, keep_arena, keep_bytes, &k);
    al_domain_release_unkept(domain);
}

/* Validation after a tier-2 event, then reclamation when the structure is sound. */
static void after_trap(al_host_t *host, const al_cell_descriptor_t *d, const void *state,
                       al_domain_t *domain, const al_guard_result_t *r, al_host_fault_t *f)
{
    bool sound = true;
    if (r->kind == AL_GUARD_SIGNAL) {
        const char *why = NULL;
        host->tainted = true;
        f->validated = true;
        f->valid = sound = al_reflect_validate(d->types, d->state_type, state, &why);
        if (!sound && state == host->live.state) host->live.invalid = true;
        copy_text(f->validate_reason, sizeof(f->validate_reason), why);
    }
    if (sound && domain) reclaim(d, state, domain, host->tainted);
}

bool al_host_check_invariants(al_host_t *host, const al_cell_descriptor_t *d,
                              const al_fnptr_t *imports, const void *state, al_domain_t *domain,
                              uint32_t deadline_ms, al_host_fault_t *f)
{
    if (!d) {
        d = host->active.code->d;
        imports = host->active.code->imports;
    }
    call_t c = {.d = d, .input = state};
    al_guard_result_t r;
    al_host_run_guarded(host, domain, imports, call_inv, &c, deadline_ms, &r);
    uint32_t active_invariant = host->ctx.reserved;
    host->ctx.reserved = 0;
    if (r.kind == AL_GUARD_OK && c.violated < 0) return true;
    int32_t index;
    if (r.kind != AL_GUARD_OK) {
        al_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "invariant", f);
        after_trap(host, d, state, domain, &r, f);
        index = -1;
        if (active_invariant && active_invariant <= d->invariant_count &&
            active_invariant - 1 <= INT32_MAX)
            index = (int32_t)(active_invariant - 1);
        else if (!active_invariant && r.kind == AL_GUARD_TRAP && d->invariant_count == 1)
            index = 0; /* Legacy bundles with one invariant do not set the marker. */
    } else {
        memset(f, 0, sizeof(*f));
        f->present = true;
        f->phase = "invariant";
        f->tick = host->live.tick;
        f->gen = host->active.gen;
        index = c.violated;
    }
    f->kind = "invariant";
    f->invariant_index = index;
    if (index >= 0 && (uint32_t)index < d->invariant_count)
        copy_text(f->invariant, sizeof(f->invariant), d->invariants[index]);
    else if (index >= 0)
        snprintf(f->invariant, sizeof(f->invariant), "<invalid invariant index %d>", (int)index);
    return false;
}

/* ==== History and events ==================================================== */

static void emit(al_host_t *host, const al_host_event_t *ev)
{
    for (uint32_t i = 0; i < host->cfg.observer_count; i++)
        if (host->cfg.observers[i].on_event)
            host->cfg.observers[i].on_event(host->cfg.observers[i].user, host, ev);
}

static void set_status(al_host_t *host, int status)
{
    if (host->status == status) return;
    host->status = status;
    al_host_event_t ev = {.kind = AL_HOST_EV_STATUS, .status = status, .gen = host->active.gen,
                          .fault = status == AL_HOST_PARKED ? &host->last_fault : NULL};
    emit(host, &ev);
}

static char *dup_or_null(const char *s)
{
    return s ? strdup(s) : NULL;
}

/* The resources of one history entry, acquired before its generation is offered to
 * vetoes and the store, so that recording a commit cannot fail afterwards (§7.3, §7.6). */
typedef struct hist_slot {
    char *note, *source, *grant;
    bool held;
} hist_slot_t;

static bool history_reserve(al_host_t *host, const al_host_history_entry_t *e, hist_slot_t *s)
{
    *s = (hist_slot_t){.note = dup_or_null(e->note), .source = dup_or_null(e->source),
                       .grant = dup_or_null(e->grant)};
    if ((e->note && !s->note) || (e->source && !s->source) || (e->grant && !s->grant))
        goto fail;
    if (host->hist_len + host->hist_reserved == host->hist_cap) {
        size_t cap = host->hist_cap ? 2 * host->hist_cap : 32;
        al_host_history_entry_t *h = realloc(host->hist, cap * sizeof(*h));
        if (!h) goto fail;
        host->hist = h;
        host->hist_cap = cap;
    }
    host->hist_reserved++;
    s->held = true;
    return true;

fail:
    free(s->note);
    free(s->source);
    free(s->grant);
    *s = (hist_slot_t){0};
    return false;
}

static void history_release(al_host_t *host, hist_slot_t *s)
{
    if (!s->held) return;
    free(s->note);
    free(s->source);
    free(s->grant);
    host->hist_reserved--;
    *s = (hist_slot_t){0};
}

/* Appends e into a reserved slot; allocates nothing and cannot fail. */
static size_t history_commit(al_host_t *host, const al_host_history_entry_t *e, hist_slot_t *s,
                             bool notify)
{
    al_host_history_entry_t n = *e;
    n.note = s->note;
    n.source = s->source;
    n.grant = s->grant;
    *s = (hist_slot_t){0};
    host->hist_reserved--;
    if (!n.seq) n.seq = host->next_seq++;
    else if (n.seq >= host->next_seq) host->next_seq = n.seq + 1;
    if (!n.timestamp_ms) n.timestamp_ms = wall_ms();
    size_t index = host->hist_len++;
    host->hist[index] = n;
    if (notify) {
        al_host_event_t ev = {.kind = AL_HOST_EV_HISTORY, .entry = &host->hist[index], .gen = n.gen};
        emit(host, &ev);
    }
    return index;
}

static size_t history_push(al_host_t *host, const al_host_history_entry_t *e, bool notify)
{
    hist_slot_t s;
    if (!history_reserve(host, e, &s)) return SIZE_MAX;
    return history_commit(host, e, &s, notify);
}

uint64_t al_host_history_append(al_host_t *host, const al_host_history_entry_t *e)
{
    size_t i = history_push(host, e, true);
    return i == SIZE_MAX ? 0 : host->hist[i].seq;
}


void al_host_stop_service(al_host_t *host)
{
    host->stopped = true;
    atomic_store(&host->exit_status, AL_HOST_EXIT_FAULT);
    atomic_store(&host->exit_requested, true);
}

bool al_host_history_prepare_exec(al_host_t *host, al_host_history_entry_t *e,
                                  al_json_t *record, al_host_error_t *err)
{
    const al_host_store_t *s = &host->cfg.store;
    if (!s->prepare_exec) return true;
    e->timestamp_ms = wall_ms();
    return s->prepare_exec(s->user, host, e, record, err);
}

al_host_store_outcome_t al_host_history_publish(al_host_t *host, const al_host_history_entry_t *e,
                                                const al_json_t *record, al_host_error_t *err)
{
    uint64_t next_seq = host->next_seq;
    size_t i = history_push(host, e, false);
    if (i == SIZE_MAX) {
        al_host_error_set(err, "E_OOM", "cannot record the entry in history");
        return AL_HOST_STORE_VETO;
    }
    al_host_event_t ev = {.kind = AL_HOST_EV_HISTORY, .entry = &host->hist[i], .gen = host->hist[i].gen,
                          .publish = err, .journal_record = al_json_data(record) ? record : NULL};
    for (uint32_t k = 0; k < host->cfg.observer_count && !err->code && !host->stopped; k++)
        if (host->cfg.observers[k].on_event)
            host->cfg.observers[k].on_event(host->cfg.observers[k].user, host, &ev);
    if (host->stopped) {
        if (!err->code)
            al_host_error_set(err, "E_STORE_WRITE", "whether the record is durable is unknown; service stopped");
        al_host_error_bool(err, "indeterminate", true);
        return AL_HOST_STORE_INDETERMINATE;
    }
    if (!err->code) return AL_HOST_STORE_COMMITTED;
    /* Not published: the entry never happened (it is the last one; observers do not append). */
    al_host_history_entry_t *n = &host->hist[i];
    free(n->note);
    free(n->source);
    free(n->grant);
    host->hist_len = i;
    host->next_seq = next_seq;
    return AL_HOST_STORE_VETO;
}

const al_host_history_entry_t *al_host_history(const al_host_t *host, size_t *count)
{
    *count = host->hist_len;
    return host->hist;
}

static void entry_init(al_host_t *host, al_host_history_entry_t *e, const char *kind,
                       const char *status)
{
    memset(e, 0, sizeof(*e));
    e->kind = kind;
    e->status = status;
    e->fault.invariant_index = -1;
    e->has_parent = host->active.gen != 0;
    e->parent_gen = host->active.gen;
}

/* ==== Ring, snapshots and the commit pipeline (DESIGN.md §7.3, §7.6) ========= */

const char *al_host_transition_name(al_host_transition_t t)
{
    switch (t) {
    case AL_HOST_TR_START: return "start";
    case AL_HOST_TR_PATCH: return "patch";
    case AL_HOST_TR_ROLLBACK_CODE: return "rollback-code";
    case AL_HOST_TR_ROLLBACK_SNAPSHOT: return "rollback-snapshot";
    }
    return "unknown";
}

static void gen_release(al_host_t *host, gen_rec_t *g)
{
    inst_free(&g->snap);
    code_unref(host, g->code);
    *g = (gen_rec_t){0};
}

static void ring_push(al_host_t *host, gen_rec_t rec, bool notify)
{
    if (host->ring_len == AL_HOST_RING) {
        gen_release(host, &host->ring[0]);
        memmove(host->ring, host->ring + 1, (AL_HOST_RING - 1) * sizeof(host->ring[0]));
        host->ring_len--;
    }
    host->ring[host->ring_len++] = rec;
    if (rec.entry < host->hist_len) {
        al_host_history_entry_t *e = &host->hist[rec.entry];
        e->status = "superseded";
        if (!notify) return;
        al_host_event_t ev = {.kind = AL_HOST_EV_HISTORY, .entry = e, .gen = rec.gen};
        emit(host, &ev);
    }
}

/* --snapshots N counts retained snapshots, newest first; a generation without one is a gap that
 * evicts nothing (DESIGN.md §7.6, A41). */
static void apply_snapshot_budget(al_host_t *host)
{
    uint32_t kept = 0;
    for (uint32_t i = host->ring_len; i-- > 0;) {
        if (!host->ring[i].snap.state) continue;
        if (kept < host->cfg.snapshots) kept++;
        else inst_free(&host->ring[i].snap);
    }
}

static void request_exit(al_host_t *host, int status)
{
    bool expected = false;
    if (atomic_load(&host->exit_requested)) return;
    atomic_store(&host->exit_status, status);
    atomic_compare_exchange_strong(&host->exit_requested, &expected, true);
}

typedef struct trial {
    al_host_transition_t tr;
    const char *kind, *mode, *note;
    code_t *code;  /* reference held by the trial */
    bool in_place; /* code-only: the candidate runs on the live state */
    inst_t cand;   /* !in_place: candidate state */
    inst_t snap;   /* in_place: pre-commit clone, or none */
    uint32_t probation, deadline;
    char **grants; /* provisional full set */
    uint32_t grant_count;
    char *grant_added;
    uint64_t target_gen, target_seq, discarded;
    bool migrated, has_discarded;
    bool drop_parent_state; /* on-fault restore: never retain the faulted state */
} trial_t;

static void trial_free(al_host_t *host, trial_t *t)
{
    inst_free(&t->cand);
    inst_free(&t->snap);
    code_unref(host, t->code);
    grants_free(t->grants, t->grant_count);
    free(t->grant_added);
    memset(t, 0, sizeof(*t));
}

static void record_attempt(al_host_t *host, const trial_t *t, const char *status, uint64_t gen,
                           uint64_t seq, const al_host_error_t *err, const char *ir_hash)
{
    al_host_history_entry_t e;
    entry_init(host, &e, t->kind, status);
    e.seq = seq;
    e.has_gen = gen != 0;
    e.gen = gen;
    copy_text(e.ir_hash, sizeof(e.ir_hash), t->code ? t->code->ir_hash : ir_hash);
    copy_text(e.state_type_hash, sizeof(e.state_type_hash), t->code ? t->code->state_hash : NULL);
    e.note = (char *)t->note;
    e.grant = t->grant_added;
    e.mode = t->mode;
    e.target_gen = t->target_gen;
    e.probation_ticks = t->probation;
    e.migrated = t->migrated;
    e.error = err ? err->code : NULL;
    if (err) e.fault = err->fault;
    history_push(host, &e, true);
}

/* A gate refused the candidate before activation: no generation number. */
static bool reject(al_host_t *host, trial_t *t, al_host_error_t *err, const char *ir_hash)
{
    err->rolled_back = 0;
    record_attempt(host, t, "rejected", 0, 0, err, ir_hash);
    trial_free(host, t);
    return false;
}

static void step_timing(al_host_t *host, uint64_t elapsed)
{
    host->last_step_ns = elapsed;
    host->total_step_ns += elapsed;
    host->timed_steps++;
    if (elapsed > host->max_step_ns) host->max_step_ns = elapsed;
}

static void run_step(al_host_t *host, const code_t *code, inst_t *inst, double dt,
                     uint32_t deadline_ms, al_guard_result_t *r)
{
    call_t c = {.state = inst->state, .dt = dt};
    host->prev_step_start = now_ns();
    invoke(host, code, inst->domain, call_step, &c, deadline_ms, r);
    host->last_step_end = now_ns();
    step_timing(host, r->elapsed_ns);
    if (r->kind == AL_GUARD_OK) inst->tick++;
}

static double nominal_dt(const al_host_t *host)
{
    return (double)host->cfg.tick_ms / 1000.0;
}

typedef enum { VOTE_COMMIT, VOTE_VETO, VOTE_UNCERTAIN } vote_t;

/* All vetoes first, then the single terminal participant (DESIGN.md §7.3 step 6). */
static vote_t decide(al_host_t *host, const al_host_commit_t *c, al_host_error_t *err)
{
    for (uint32_t i = 0; i < host->cfg.observer_count; i++) {
        const al_host_observer_t *o = &host->cfg.observers[i];
        if (!o->on_commit) continue;
        al_host_error_t veto;
        al_host_error_init(&veto);
        if (!o->on_commit(o->user, host, c, &veto)) {
            al_host_error_set(err, veto.code ? veto.code : "E_STORE_WRITE", "%s",
                              veto.message[0] ? veto.message : "commit vetoed by an observer");
            al_host_error_bool(err, "vetoed", true);
            return VOTE_VETO;
        }
    }
    if (!host->cfg.store.commit) return VOTE_COMMIT;
    al_host_error_t serr;
    al_host_error_init(&serr);
    switch (host->cfg.store.commit(host->cfg.store.user, host, c, &serr)) {
    case AL_HOST_STORE_COMMITTED: return VOTE_COMMIT;
    case AL_HOST_STORE_VETO:
        al_host_error_set(err, serr.code ? serr.code : "E_STORE_WRITE", "%s",
                          serr.message[0] ? serr.message : "the store refused the commit");
        return VOTE_VETO;
    case AL_HOST_STORE_INDETERMINATE: break;
    }
    al_host_error_set(err, "E_STORE_WRITE",
                      "the store could not determine whether the commit is durable; service stopped");
    al_host_error_bool(err, "indeterminate", true);
    al_host_stop_service(host);
    return VOTE_UNCERTAIN;
}

static bool reserve(al_host_t *host, uint64_t gen, al_host_error_t *err)
{
    if (!host->cfg.store.reserve_gen) return true;
    if (host->cfg.store.reserve_gen(host->cfg.store.user, host, gen, err)) return true;
    if (!err->code) al_host_error_set(err, "E_STORE_WRITE", "the store could not reserve generation %llu",
                                      (unsigned long long)gen);
    return false;
}

static void fill_commit(al_host_t *host, const trial_t *t, uint64_t gen, uint64_t seq,
                        const gen_rec_t *parent, const void *state, uint64_t tick, uint32_t ran,
                        al_host_commit_t *c)
{
    *c = (al_host_commit_t){
        .transition = t->tr, .gen = gen, .seq = seq,
        .parent_gen = parent->gen, .parent_seq = parent->seq,
        .target_gen = t->target_gen, .target_seq = t->target_seq,
        .artifact_path = t->code->image->path, .desc = t->code->d,
        .state = state, .tick = tick, .dirty_since_parent = host->dirty,
        .probation_ticks = ran, .grants = (const char *const *)t->grants,
        .grant_count = t->grant_count, .note = t->note,
    };
}

/* Gates 4-6: invariant gate, activation, probation, vetoes, commit or rollback. */
static bool run_trial(al_host_t *host, trial_t *t, al_host_error_t *err, uint64_t *old_gen,
                      uint64_t *new_gen)
{
    inst_t *run = t->in_place ? &host->live : &t->cand;
    if (!al_host_check_invariants(host, t->code->d, t->code->imports, run->state, run->domain,
                                  t->deadline, &err->fault)) {
        err->fault.tick = run->tick; /* the candidate's tick, not the parent's */
        al_host_error_set(err, "E_INVARIANT_VIOLATION", "invariant violated by the candidate: %s",
                          err->fault.invariant);
        if (t->in_place && host->live.invalid) {
            if (t->snap.state) {
                inst_free(&host->live);
                host->live = t->snap;
                t->snap = (inst_t){0};
            } else {
                host->last_fault = err->fault;
                set_status(host, AL_HOST_PARKED);
            }
        }
        return reject(host, t, err, NULL);
    }
    /* Its history entry is reserved before anything is published or offered to the store. */
    hist_slot_t slot;
    al_host_history_entry_t want = {.note = (char *)t->note, .grant = t->grant_added};
    if (!history_reserve(host, &want, &slot)) {
        al_host_error_set(err, "E_OOM", "cannot reserve the history entry of the candidate");
        return reject(host, t, err, NULL);
    }
    uint64_t gen = host->next_gen++; /* never reused, even when reservation fails */
    if (!reserve(host, gen, err)) {
        history_release(host, &slot);
        return reject(host, t, err, NULL);
    }
    uint64_t seq = host->next_seq++;

    gen_rec_t prev = host->active;
    host->active = (gen_rec_t){.gen = gen, .seq = seq, .code = t->code};
    al_host_event_t ev = {.kind = AL_HOST_EV_ACTIVATE, .gen = gen};
    emit(host, &ev);

    al_resources_begin(&host->resources);
    uint32_t ran = 0;
    double dt = nominal_dt(host);
    for (; ran < t->probation; ran++) {
        al_guard_result_t r;
        run_step(host, t->code, run, dt, t->deadline, &r);
        if (r.kind != AL_GUARD_OK) {
            al_host_fault_describe(host, t->code->d->trap_sites, t->code->d->trap_site_count, &r,
                                   "probation", &err->fault);
            /* A distinct candidate (migration or snapshot) has its own tick (§7.5). */
            err->fault.tick = run->tick;
            if (r.kind == AL_GUARD_SIGNAL) after_trap(host, t->code->d, run->state, NULL, &r, &err->fault);
            bool timeout = al_host_fault_is_timeout(&err->fault);
            al_host_error_set(err, timeout ? "E_PROBATION_TIMEOUT" : "E_PROBATION_TRAP",
                              "probation step %u %s", ran + 1, timeout ? "exceeded its deadline" : "trapped");
            ran++;
            goto rollback;
        }
        if (!al_host_check_invariants(host, t->code->d, t->code->imports, run->state, run->domain,
                                      t->deadline, &err->fault)) {
            err->fault.phase = "probation";
            err->fault.tick = run->tick;
            al_host_error_set(err, "E_INVARIANT_VIOLATION", "invariant violated during probation: %s",
                              err->fault.invariant);
            ran++;
            goto rollback;
        }
    }

    al_host_commit_t c;
    fill_commit(host, t, gen, seq, &prev, run->state, run->tick, ran, &c);
    vote_t vote = decide(host, &c, err);
    if (vote == VOTE_VETO) goto rollback;
    al_resources_finish(&host->resources, true);

    /* Publish: the new generation, its state and the grants, together. */
    grants_free(host->grants, host->grant_count);
    host->grants = t->grants;
    host->grant_count = t->grant_count;
    t->grants = NULL;
    t->grant_count = 0;
    if (t->in_place) {
        prev.snap = t->snap;
    } else {
        prev.snap = host->live;
        host->live = t->cand;
    }
    if (t->drop_parent_state || prev.snap.invalid) inst_free(&prev.snap);
    t->snap = t->cand = (inst_t){0};

    al_host_history_entry_t e;
    entry_init(host, &e, t->kind, "active");
    e.has_parent = prev.gen != 0;
    e.parent_gen = prev.gen;
    e.seq = seq;
    e.has_gen = true;
    e.gen = gen;
    copy_text(e.ir_hash, sizeof(e.ir_hash), t->code->ir_hash);
    copy_text(e.state_type_hash, sizeof(e.state_type_hash), t->code->state_hash);
    e.note = (char *)t->note;
    e.grant = t->grant_added;
    e.mode = t->mode;
    e.target_gen = t->target_gen;
    e.discarded_ticks = t->discarded;
    e.probation_ticks = ran;
    e.migrated = t->migrated;
    bool notify = vote == VOTE_COMMIT;
    ring_push(host, prev, notify);
    host->active.entry = history_commit(host, &e, &slot, notify);
    apply_snapshot_budget(host);
    host->dirty = false;
    t->code = NULL; /* the reference now belongs to the active generation */
    *old_gen = prev.gen;
    *new_gen = gen;
    trial_free(host, t);
    if (vote == VOTE_UNCERTAIN) return false;
    if (host->status == AL_HOST_PARKED) set_status(host, AL_HOST_RUNNING);
    return true;

rollback:
    al_resources_finish(&host->resources, false);
    history_release(host, &slot);
    host->active = prev;
    if (t->in_place && ran > 0) {
        /* Probation mutated the live state: the clone is the pre-patch state. */
        inst_free(&host->live);
        host->live = t->snap;
        t->snap = (inst_t){0};
    }
    err->rolled_back = 1;
    record_attempt(host, t, "rolled_back", gen, seq, err, NULL);
    trial_free(host, t);
    return false;
}

/* ==== Patch, rollback and restore =========================================== */

typedef struct patch_req {
    const char *so_path, *ir_hash, *base_ir_hash, *note;
    bool snapshot_full, has_base_generation;
    uint64_t base_generation;
    uint32_t probation, deadline;
    const char **grant;
    uint32_t grant_n;
} patch_req_t;

/* The old state is read-only; the new one is built in a fresh domain (DESIGN.md §4.9). */
static bool run_migrate(al_host_t *host, const al_cell_descriptor_t *d, const al_fnptr_t *imports,
                        const void *old_state, uint32_t deadline_ms, inst_t *out, al_host_error_t *err)
{
    if (!inst_new(host, d, out)) {
        al_host_error_set(err, "E_OOM", "cannot allocate the candidate state");
        return false;
    }
    call_t c = {.d = d, .state = out->state, .input = old_state};
    al_guard_result_t r;
    al_host_run_guarded(host, out->domain, imports, call_migrate, &c, deadline_ms, &r);
    if (r.kind == AL_GUARD_OK) return true;
    al_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "migrate", &err->fault);
    after_trap(host, d, out->state, NULL, &r, &err->fault);
    bool timeout = al_host_fault_is_timeout(&err->fault);
    al_host_error_set(err, timeout ? "E_MIGRATION_TIMEOUT" : "E_MIGRATION_TRAP",
                      "migration %s", timeout ? "exceeded its deadline" : "trapped");
    inst_free(out);
    return false;
}

static bool migrate_candidate(al_host_t *host, trial_t *t, al_host_error_t *err)
{
    if (!run_migrate(host, t->code->d, t->code->imports, host->live.state, t->deadline, &t->cand, err))
        return false;
    t->cand.tick = host->live.tick;
    t->migrated = true;
    return true;
}

static bool lineage_check(al_host_t *host, const al_cell_descriptor_t *d, const char *want_ir,
                          const char *request_base, const char *active_ir, const char *active_state,
                          al_host_error_t *err);

bool al_host_cell_gates(al_host_t *host, const al_host_image_t *image, const al_host_lineage_t *lineage,
                        al_fnptr_t *slots, al_host_error_t *err)
{
    const al_cell_descriptor_t *d = image->desc;
    return abi_gate(d, false, err) &&
           lineage_check(host, d, lineage->ir_hash, lineage->base_ir_hash, lineage->base_ir_hash,
                         lineage->state_type_hash, err) &&
           resolve_into(host, d, slots, lineage->grants, lineage->grant_count, false, err);
}

bool al_host_migrate(al_host_t *host, const al_cell_descriptor_t *desc, const al_fnptr_t *imports,
                     const void *old_state, uint32_t deadline_ms, void **state_out,
                     al_domain_t **domain_out, al_host_error_t *err)
{
    inst_t out;
    if (!desc->migrate) {
        al_host_error_set(err, "E_STATE_HASH_MISMATCH", "the artifact has no migration");
        return false;
    }
    if (!run_migrate(host, desc, imports, old_state, deadline_ms, &out, err)) return false;
    *state_out = out.state;
    *domain_out = out.domain;
    return true;
}

/* Gates 1-2 of DESIGN.md §7.3 after the ABI check. active_ir NULL: a root artifact. */
static bool lineage_check(al_host_t *host, const al_cell_descriptor_t *d, const char *want_ir,
                          const char *request_base, const char *active_ir, const char *active_state,
                          al_host_error_t *err)
{
    if (strcmp(d->cell_name, host->cell_name) != 0) {
        al_host_error_set(err, "E_CELL_MISMATCH", "bundle is for cell %s, this host runs %s",
                          d->cell_name, host->cell_name);
        al_host_error_str(err, "expected", host->cell_name);
        al_host_error_str(err, "actual", d->cell_name);
        return false;
    }
    if (!same(d->ir_hash, want_ir)) {
        al_host_error_set(err, "E_BUNDLE_MISMATCH", "the loaded image is not the submitted program");
        al_host_error_str(err, "expected", want_ir);
        al_host_error_str(err, "loaded", d->ir_hash);
        return false;
    }
    if (!active_ir) return true;
    if (!same(request_base, active_ir) || !same(d->base_ir_hash, active_ir)) {
        al_host_error_set(err, "E_PATCH_STALE_BASE", "the patch was not built against the running program");
        al_host_error_str(err, "active_ir_hash", active_ir);
        al_host_error_str(err, "request_base_ir_hash", request_base);
        al_host_error_str(err, "bundle_base_ir_hash", d->base_ir_hash);
        return false;
    }
    const char *why = NULL;
    if (!d->migrate && d->migrate_from_hash) why = "migration source hash without a migration hook";
    else if (d->migrate && !same(d->migrate_from_hash, active_state))
        why = "the migration does not start from the running state type";
    else if (!d->migrate && !same(d->state_type_hash, active_state))
        why = "the state type changed without a migration";
    if (why) {
        al_host_error_set(err, "E_STATE_HASH_MISMATCH", "%s", why);
        al_host_error_str(err, "active_state_type_hash", active_state);
        al_host_error_str(err, "state_type_hash", d->state_type_hash);
        al_host_error_str(err, "migrate_from_hash", d->migrate_from_hash);
        return false;
    }
    return true;
}

static bool do_patch(al_host_t *host, const patch_req_t *p, al_host_error_t *err,
                     uint64_t *old_gen, uint64_t *new_gen, bool *migrated)
{
    trial_t t = {.tr = AL_HOST_TR_PATCH, .kind = "patch", .note = p->note,
                 .probation = p->probation, .deadline = p->deadline};
    if (!grants_union(host->grants, host->grant_count, p->grant, p->grant_n, &t.grants, &t.grant_count)) {
        al_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        return false;
    }
    if (t.grant_count > host->grant_count) {
        size_t len = 1;
        for (uint32_t i = host->grant_count; i < t.grant_count; i++) len += strlen(t.grants[i]) + 1;
        if ((t.grant_added = calloc(1, len)))
            for (uint32_t i = host->grant_count; i < t.grant_count; i++) {
                if (i > host->grant_count) strcat(t.grant_added, ",");
                strcat(t.grant_added, t.grants[i]);
            }
    }
    if (p->has_base_generation && p->base_generation != host->active.gen) {
        al_host_error_set(err, "E_PATCH_STALE_BASE", "the running generation differs from the request's base");
        al_host_error_u64(err, "active_generation", host->active.gen);
        al_host_error_u64(err, "request_generation", p->base_generation);
        return reject(host, &t, err, p->ir_hash);
    }
    t.code = code_load(host, p->so_path, false, err);
    if (!t.code) return reject(host, &t, err, p->ir_hash);
    if (!lineage_check(host, t.code->d, p->ir_hash, p->base_ir_hash, host->active.code->ir_hash,
                       host->active.code->state_hash, err) ||
        !resolve_imports(host, t.code, t.grants, t.grant_count, err))
        return reject(host, &t, err, p->ir_hash);
    if (t.code->d->migrate) {
        t.in_place = false;
        if (!migrate_candidate(host, &t, err)) return reject(host, &t, err, NULL);
    } else {
        t.in_place = true;
        if (!p->snapshot_full && p->probation > 0) {
            al_host_error_set(err, "E_BAD_REQUEST",
                              "a code-only patch with snapshot none requires probation_ticks 0");
            return reject(host, &t, err, NULL);
        }
        if (p->snapshot_full && !inst_clone(host, host->active.code->d, &host->live, &t.snap)) {
            al_host_error_set(err, "E_OOM", "cannot clone the live state");
            return reject(host, &t, err, NULL);
        }
    }
    *migrated = t.migrated;
    return run_trial(host, &t, err, old_gen, new_gen);
}

bool al_host_patch(al_host_t *host, const al_host_patch_args_t *a, al_host_error_t *err,
                   uint64_t *old_gen, uint64_t *new_gen, bool *migrated)
{
    if (host->stopped || host->shutdown_done) {
        al_host_error_set(err, "E_SHUTTING_DOWN", "the host is shutting down");
        return false;
    }
    if (host->live.invalid) {
        al_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return false;
    }
    for (uint32_t i = 0; i < a->grant_count; i++) {
        if (!known_cap(a->grant[i])) {
            al_host_error_set(err, "E_BAD_REQUEST", "unknown capability in grant");
            al_host_error_str(err, "cap", a->grant[i]);
            return false;
        }
    }
    patch_req_t p = {.so_path = a->so_path, .ir_hash = a->ir_hash, .base_ir_hash = a->base_ir_hash,
                     .note = a->note ? a->note : "", .snapshot_full = a->snapshot_full,
                     .probation = a->probation_ticks, .deadline = a->deadline_ms,
                     .grant = (const char **)a->grant, .grant_n = a->grant_count};
    *migrated = false;
    return do_patch(host, &p, err, old_gen, new_gen, migrated);
}

static gen_rec_t *ring_find(al_host_t *host, uint64_t gen)
{
    for (uint32_t i = 0; i < host->ring_len; i++)
        if (host->ring[i].gen == gen) return &host->ring[i];
    return NULL;
}

static gen_rec_t *default_target(al_host_t *host)
{
    for (uint32_t i = host->ring_len; i-- > 0;)
        if (strcmp(host->ring[i].code->ir_hash, host->active.code->ir_hash) != 0) return &host->ring[i];
    return NULL;
}

static bool start_rollback(al_host_t *host, trial_t *t, gen_rec_t *target, bool snapshot,
                           al_host_error_t *err)
{
    t->tr = snapshot ? AL_HOST_TR_ROLLBACK_SNAPSHOT : AL_HOST_TR_ROLLBACK_CODE;
    t->kind = "rollback";
    t->mode = snapshot ? "snapshot" : "code";
    t->target_gen = target->gen;
    t->target_seq = target->seq;
    if (!snapshot && strcmp(target->code->state_hash, host->active.code->state_hash) != 0) {
        al_host_error_set(err, "E_ROLLBACK_NEEDS_MIGRATION",
                          "generation %llu has a different state type; write a forward patch with a "
                          "migration or use snapshot mode", (unsigned long long)target->gen);
        al_host_error_u64(err, "generation", target->gen);
        return false;
    }
    if (snapshot && !target->snap.state) {
        al_host_error_set(err, "E_ROLLBACK_UNAVAILABLE", "the snapshot of generation %llu is not retained",
                          (unsigned long long)target->gen);
        al_host_error_u64(err, "generation", target->gen);
        return false;
    }
    if (!grants_union(host->grants, host->grant_count, NULL, 0, &t->grants, &t->grant_count)) {
        al_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        return false;
    }
    t->code = target->code;
    t->code->refs++;
    if (snapshot) {
        if (!inst_clone(host, t->code->d, &target->snap, &t->cand)) {
            al_host_error_set(err, "E_OOM", "cannot restore the snapshot");
            trial_free(host, t);
            return false;
        }
        t->has_discarded = true;
        t->discarded = host->live.tick > target->snap.tick ? host->live.tick - target->snap.tick : 0;
    } else {
        t->in_place = true;
        if (!inst_clone(host, host->active.code->d, &host->live, &t->snap)) {
            al_host_error_set(err, "E_OOM", "cannot clone the live state");
            trial_free(host, t);
            return false;
        }
    }
    return true;
}

/* On-fault policy restore: snapshot rollback to the newest retained snapshot. */
static bool restore_on_fault(al_host_t *host)
{
    gen_rec_t *target = NULL;
    for (uint32_t i = host->ring_len; i-- > 0 && !target;)
        if (host->ring[i].snap.state) target = &host->ring[i];
    if (target) {
        trial_t t = {.note = "on-fault restore", .deadline = host->cfg.step_deadline_ms,
                     .drop_parent_state = true};
        al_host_error_t err;
        al_host_error_init(&err);
        uint64_t old_gen, new_gen;
        if (start_rollback(host, &t, target, true, &err) &&
            run_trial(host, &t, &err, &old_gen, &new_gen))
            return true;
        if (host->stopped) return false;
    }
    return host->cfg.store.fault_restore && host->cfg.store.fault_restore(host->cfg.store.user, host);
}

/* ==== Ticking and faults (DESIGN.md §7.2, §7.5) ============================== */

static void park(al_host_t *host)
{
    set_status(host, AL_HOST_PARKED);
}

/* A fault outside probation; the tick method always parks. */
static void steady_fault(al_host_t *host, const al_host_fault_t *f, bool debug)
{
    host->last_fault = *f;
    if (debug || host->cfg.on_fault == AL_ON_FAULT_PARK) {
        park(host);
    } else if (host->cfg.on_fault == AL_ON_FAULT_EXIT) {
        park(host);
        request_exit(host, AL_HOST_EXIT_FAULT);
    } else if (!restore_on_fault(host) && !host->stopped) {
        park(host);
    }
}

void al_host_after_unit_trap(al_host_t *host, const al_guard_result_t *r,
                             bool restores_state, al_host_fault_t *f)
{
    after_trap(host, host->active.code->d, host->live.state, NULL, r, f);
    if (!restores_state && host->live.invalid) {
        host->last_fault = *f;
        park(host);
    }
}

static double scheduled_dt(al_host_t *host)
{
    double nominal = nominal_dt(host);
    if (host->cfg.dt_mode != AL_DT_MEASURED) return nominal;
    if (!host->scheduled_step_started) {
        host->scheduled_step_started = true;
        return nominal;
    }
    double dt = (double)(now_ns() - host->prev_step_start) / (double)NS_PER_SEC;
    return dt < 0 ? 0 : dt > 10 * nominal ? 10 * nominal : dt;
}

static bool do_step(al_host_t *host, bool debug, al_host_fault_t *f, al_host_error_t *checkpoint_error)
{
    const code_t *code = host->active.code;
    if (!code->d->step) return false; /* a run-once program never ticks */
    double dt = debug ? nominal_dt(host) : scheduled_dt(host);
    al_guard_result_t r;
    run_step(host, code, &host->live, dt, host->cfg.step_deadline_ms, &r);
    host->dirty = true;
    if (r.kind != AL_GUARD_OK) {
        al_host_fault_describe(host, code->d->trap_sites, code->d->trap_site_count, &r, "step", f);
        after_trap(host, code->d, host->live.state, host->live.domain, &r, f);
        steady_fault(host, f, debug);
        return false;
    }
    uint32_t every = host->cfg.check_invariants;
    if (every && ++host->since_check >= every) {
        host->since_check = 0;
        if (!al_host_check_invariants(host, NULL, NULL, host->live.state, host->live.domain,
                                      host->cfg.step_deadline_ms, f)) {
            f->phase = "step";
            steady_fault(host, f, debug);
            return false;
        }
    }
    if (host->cfg.max_ticks && host->live.tick >= host->cfg.max_ticks) request_exit(host, 0);
    if (host->cfg.store.after_step)
        host->cfg.store.after_step(host->cfg.store.user, host, checkpoint_error);
    return true;
}

void al_host_tick(al_host_t *host)
{
    if (host->stopped || host->shutdown_done || atomic_load(&host->exit_requested)) return;
    if (host->status != AL_HOST_RUNNING || host->live.invalid) return;
    al_host_fault_t f;
    do_step(host, false, &f, NULL);
}

bool al_host_finalize(al_host_t *host, al_host_error_t *err)
{
    if (host->stopped || host->shutdown_done) return true;
    if (host->live.state && !host->live.invalid && host->cfg.store.before_destroy &&
        !host->cfg.store.before_destroy(host->cfg.store.user, host, err)) {
        if (!host->stopped && host->status == AL_HOST_RUNNING) set_status(host, AL_HOST_PAUSED);
        return false;
    }
    host->shutdown_done = true;
    if (!host->live.state || host->live.invalid) return true;
    const al_cell_descriptor_t *d = host->active.code->d;
    if (host->status == AL_HOST_PARKED || !d->destroy) return true;
    call_t c = {.state = host->live.state};
    al_guard_result_t r;
    invoke(host, host->active.code, host->live.domain, call_destroy, &c, host->cfg.step_deadline_ms, &r);
    if (r.kind != AL_GUARD_OK)
        al_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "destroy", &host->last_fault);
    return true;
}

/* ==== Replies and parameters ================================================ */

static bool write_id(al_host_reply_t *r)
{
    al_json_t *j = &r->json;
    int64_t i;
    uint64_t u;
    size_t len;
    const char *s;
    if ((s = al_json_get_string(r->doc, r->id, &len))) return al_json_string_n(j, s, len);
    if (al_json_get_i64(r->id, &i)) return al_json_i64(j, i);
    if (al_json_get_u64(r->id, &u)) return al_json_u64(j, u);
    return al_json_null(j);
}

static void reply_reset(al_host_reply_t *r)
{
    al_json_destroy(&r->json);
    r->open = 0;
}

static bool envelope(al_host_reply_t *r, bool ok)
{
    al_json_t *j = &r->json;
    return al_json_object_begin(j) && kv_u64(j, "v", r->wire ? r->wire : 1) && al_json_key(j, "id") && write_id(r) &&
           kv_bool(j, "ok", ok);
}

al_json_t *al_host_reply_result(al_host_reply_t *r)
{
    if (r->open) reply_reset(r);
    (void)(envelope(r, true) && al_json_key(&r->json, "result") && al_json_object_begin(&r->json));
    r->open = 1;
    r->error = false;
    return &r->json;
}

al_json_t *al_host_reply_error(al_host_reply_t *r, const char *code, const char *message)
{
    if (r->open) reply_reset(r);
    al_json_t *j = &r->json;
    (void)(envelope(r, false) && al_json_key(j, "error") && al_json_object_begin(j) &&
           kv_str(j, "code", code) && kv_str(j, "message", message ? message : "") &&
           al_json_key(j, "details") && al_json_object_begin(j));
    r->open = 1;
    r->error = true;
    return j;
}

void al_host_reply_host_error(al_host_reply_t *r, const al_host_error_t *e)
{
    al_json_t *j = al_host_reply_error(r, e->code ? e->code : "E_INTERNAL", e->message);
    write_details(j, e);
}

static void reply_finish(al_host_reply_t *r)
{
    if (r->open == 0) al_host_reply_error(r, "E_INTERNAL", "the method produced no reply");
    if (r->open == 1) {
        al_json_t *j = &r->json;
        (void)(al_json_object_end(j) && al_json_object_end(j) && (!r->error || al_json_object_end(j)));
        r->open = 2;
    }
    if (!al_json_data(&r->json)) {
        reply_reset(r);
        al_host_reply_error(r, "E_OOM", "cannot build the reply");
        (void)(al_json_object_end(&r->json) && al_json_object_end(&r->json) &&
               al_json_object_end(&r->json));
        r->open = 2;
    }
}

static const al_json_value_t *param(const al_host_req_t *req, const char *key)
{
    const al_json_value_t *v = req->params ? al_json_get(req->doc, req->params, key) : NULL;
    return al_json_kind(v) == AL_JSON_NULL ? NULL : v;
}

static bool bad_param(al_host_reply_t *reply, const char *key, const char *expected)
{
    char msg[160];
    snprintf(msg, sizeof(msg), "parameter %s must be %s", key, expected);
    al_json_t *j = al_host_reply_error(reply, "E_BAD_REQUEST", msg);
    (void)(kv_str(j, "param", key) && kv_str(j, "expected", expected));
    return false;
}

bool al_host_param_u64(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                       uint64_t fallback, uint64_t *out)
{
    const al_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    return al_json_get_u64(v, out) || bad_param(reply, key, "a non-negative integer");
}

bool al_host_check_base_generation(const al_host_t *host, const al_host_req_t *req,
                                   al_host_reply_t *reply, const char *code)
{
    const al_json_value_t *v = param(req, "base_generation");
    if (!v) return true;
    uint64_t want;
    if (!al_json_get_u64(v, &want)) return bad_param(reply, "base_generation", "a non-negative integer");
    if (want == host->active.gen) return true;
    al_json_t *j = al_host_reply_error(reply, code, "the running generation differs from the request's base");
    (void)(kv_u64(j, "active_generation", host->active.gen) && kv_u64(j, "request_generation", want));
    return false;
}

bool al_host_param_bool(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                        bool fallback, bool *out)
{
    const al_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    return al_json_get_bool(v, out) || bad_param(reply, key, "a boolean");
}

bool al_host_param_string(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                          const char *fallback, const char **out)
{
    const al_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    return (*out = al_json_get_string(req->doc, v, NULL)) || bad_param(reply, key, "a string");
}

static bool param_u32(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                      uint32_t fallback, uint32_t *out)
{
    uint64_t v;
    if (!al_host_param_u64(req, reply, key, fallback, &v)) return false;
    if (v > UINT32_MAX) return bad_param(reply, key, "an integer below 2^32");
    *out = (uint32_t)v;
    return true;
}

static void reply_error_text(al_host_reply_t *reply, const char *code, const char *message)
{
    al_host_reply_error(reply, code, message);
}

/* ==== Methods (DESIGN.md §8.2) ============================================== */

static const char *status_name(int status)
{
    switch (status) {
    case AL_HOST_RUNNING: return "running";
    case AL_HOST_PAUSED: return "paused";
    default: return "parked";
    }
}

static bool write_strings(al_json_t *j, const char *const *s, uint32_t n)
{
    bool ok = al_json_array_begin(j);
    for (uint32_t i = 0; ok && i < n; i++) ok = al_json_string(j, s[i]);
    return ok && al_json_array_end(j);
}

static bool write_domain(al_json_t *j, const al_domain_t *d)
{
    return al_json_object_begin(j) && kv_u64(j, "bytes", al_domain_bytes(d)) &&
           kv_u64(j, "blocks", al_domain_count(d)) && al_json_object_end(j);
}

/* The embedded manifest is an artifact, not a request: the 1 MiB request-line
 * limit does not apply to it (DESIGN.md §6, §8.2). */
static bool write_manifest(al_json_t *j, const char *manifest)
{
    al_json_doc_t doc = {0};
    size_t len = manifest ? strlen(manifest) : 0;
    bool valid = len && al_json_parse_artifact(&doc, manifest, len, NULL) &&
                 al_json_kind(al_json_root(&doc)) == AL_JSON_OBJECT;
    al_json_doc_destroy(&doc);
    return valid ? al_json_raw(j, manifest, len) : al_json_null(j);
}

static void m_inspect(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    bool brief;
    if (!al_host_param_bool(req, reply, "brief", false, &brief)) return;
    const code_t *c = host->active.code;
    const al_cell_descriptor_t *d = c->d;
    al_json_t *j = al_host_reply_result(reply);
    static const char *const policies[] = {"park", "exit", "restore"};
    bool ok = kv_str(j, "cell_name", host->cell_name) && kv_str(j, "status", status_name(host->status)) &&
              kv_u64(j, "generation", host->active.gen) && kv_str(j, "ir_hash", c->ir_hash) &&
              kv_str(j, "base_ir_hash", d->base_ir_hash) &&
              kv_str(j, "state_type", d->types[d->state_type].name) &&
              kv_str(j, "state_type_hash", c->state_hash) && kv_u64(j, "tick", host->live.tick);
    ok = ok && al_json_key(j, "timing") && al_json_object_begin(j) &&
         kv_u64(j, "tick_ms", host->cfg.tick_ms) &&
         kv_str(j, "dt", host->cfg.dt_mode == AL_DT_MEASURED ? "measured" : "nominal") &&
         kv_u64(j, "steps", host->timed_steps) && kv_u64(j, "last_step_ns", host->last_step_ns) &&
         kv_u64(j, "avg_step_ns", host->timed_steps ? host->total_step_ns / host->timed_steps : 0) &&
         kv_u64(j, "max_step_ns", host->max_step_ns) &&
         kv_u64(j, "last_step_start_ns", host->timed_steps ? host->prev_step_start : 0) &&
         kv_u64(j, "last_step_end_ns", host->timed_steps ? host->last_step_end : 0) &&
         kv_u64(j, "step_deadline_ms", host->cfg.step_deadline_ms) && al_json_object_end(j);
    size_t total = al_domain_bytes(host->live.domain);
    ok = ok && al_json_key(j, "memory") && al_json_object_begin(j) &&
         kv_u64(j, "limit", host->cfg.mem_limit) && al_json_key(j, "live") &&
         write_domain(j, host->live.domain) && al_json_key(j, "snapshots") && al_json_array_begin(j);
    for (uint32_t i = 0; ok && i < host->ring_len; i++) {
        const gen_rec_t *g = &host->ring[i];
        if (!g->snap.state) continue;
        total += al_domain_bytes(g->snap.domain);
        ok = al_json_object_begin(j) && kv_u64(j, "gen", g->gen) && kv_u64(j, "tick", g->snap.tick) &&
             kv_u64(j, "bytes", al_domain_bytes(g->snap.domain)) &&
             kv_u64(j, "blocks", al_domain_count(g->snap.domain)) && al_json_object_end(j);
    }
    ok = ok && al_json_array_end(j) && kv_u64(j, "total_bytes", total) && al_json_object_end(j);
    ok = ok && al_json_key(j, "caps") && al_json_object_begin(j) && al_json_key(j, "declared") &&
         write_strings(j, d->caps, d->cap_count) && al_json_key(j, "granted") &&
         write_strings(j, (const char *const *)host->grants, host->grant_count) && al_json_object_end(j);
    ok = ok && al_json_key(j, "invariants") && write_strings(j, d->invariants, d->invariant_count) &&
         al_json_key(j, "last_fault") && al_host_fault_write(j, &host->last_fault) &&
         kv_bool(j, "tainted", host->tainted) &&
         kv_str(j, "restart_advice", host->tainted ? "A native signal tainted this process; restart the host." : NULL) &&
         kv_bool(j, "dirty", host->dirty) && kv_str(j, "on_fault", policies[host->cfg.on_fault]) &&
         kv_u64(j, "check_invariants", host->cfg.check_invariants) &&
         kv_u64(j, "images_loaded", host->images_loaded);
    uint64_t entries, last_seq;
    if (host->cfg.store.history_summary) {
        host->cfg.store.history_summary(host->cfg.store.user, &entries, &last_seq);
    } else {
        entries = host->hist_len;
        last_seq = entries ? host->hist[host->hist_len - 1].seq : 0;
    }
    ok = ok && al_json_key(j, "history") && al_json_object_begin(j) &&
         kv_u64(j, "entries", entries) && kv_u64(j, "last_seq", last_seq) &&
         al_json_key(j, "ring") && al_json_array_begin(j);
    for (uint32_t i = 0; ok && i < host->ring_len; i++)
        ok = al_json_object_begin(j) && kv_u64(j, "gen", host->ring[i].gen) &&
             kv_str(j, "ir_hash", host->ring[i].code->ir_hash) &&
             kv_bool(j, "snapshot", host->ring[i].snap.state != NULL) && al_json_object_end(j);
    ok = ok && al_json_array_end(j) && al_json_object_end(j);
    if (ok && !brief) (void)(al_json_key(j, "manifest") && write_manifest(j, d->manifest_json));
}

static void m_source(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    const char *format;
    if (!al_host_param_string(req, reply, "format", "al", &format)) return;
    const al_cell_descriptor_t *d = host->active.code->d;
    const char *text;
    if (strcmp(format, "al") == 0) text = d->source_al;
    else if (strcmp(format, "ir") == 0) text = d->ir_json;
    else {
        bad_param(reply, "format", "\"al\" or \"ir\"");
        return;
    }
    al_json_t *j = al_host_reply_result(reply);
    (void)(kv_str(j, "format", format) && kv_str(j, "text", text ? text : "") &&
           kv_str(j, "ir_hash", host->active.code->ir_hash));
}

static const char *kind_name(uint32_t kind)
{
    static const char *const names[] = {
        [AL_K_BOOL] = "bool", [AL_K_I8] = "i8", [AL_K_I16] = "i16", [AL_K_I32] = "i32",
        [AL_K_I64] = "i64", [AL_K_U8] = "u8", [AL_K_U16] = "u16", [AL_K_U32] = "u32",
        [AL_K_U64] = "u64", [AL_K_USIZE] = "usize", [AL_K_F32] = "f32", [AL_K_F64] = "f64",
    };
    return kind < sizeof(names) / sizeof(names[0]) ? names[kind] : NULL;
}

static void path_error_reply(al_host_reply_t *reply, const char *path, const al_path_error_t *e)
{
    char msg[200];
    snprintf(msg, sizeof(msg), "invalid state path: %s", e->reason ? e->reason : "unknown error");
    al_json_t *j = al_host_reply_error(reply, e->code ? e->code : "E_PATH_INVALID", msg);
    bool ok = kv_str(j, "path", path) && kv_str(j, "reason", e->reason) && al_json_key(j, "segment") &&
              (e->segment ? al_json_string_n(j, e->segment, e->segment_len) : al_json_null(j));
    if (ok && e->bound) ok = kv_u64(j, "bound", e->bound);
    if (ok && e->fields) {
        ok = al_json_key(j, "fields") && al_json_array_begin(j);
        for (uint32_t i = 0; ok && i < e->field_count; i++) ok = al_json_string(j, e->fields[i].name);
        ok = ok && al_json_array_end(j);
    }
}

static void m_state(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    const char *path;
    uint64_t offset, limit, depth;
    if (!al_host_param_string(req, reply, "path", "", &path) ||
        !al_host_param_u64(req, reply, "offset", 0, &offset) ||
        !al_host_param_u64(req, reply, "limit", 64, &limit) ||
        !al_host_param_u64(req, reply, "depth", SIZE_MAX, &depth))
        return;
    const al_cell_descriptor_t *d = host->active.code->d;
    uint32_t type;
    const void *ptr;
    al_path_error_t pe;
    if (!al_reflect_resolve(d->types, d->type_count, d->state_type, host->live.state, path, &type,
                            &ptr, &pe)) {
        path_error_reply(reply, path, &pe);
        return;
    }
    al_reflect_options_t opts = {.offset = offset, .limit = limit, .depth = depth};
    al_reflect_page_t page;
    al_json_t value = {0};
    if (!al_reflect_write(d->types, type, ptr, &opts, &value, &page) || !al_json_data(&value)) {
        al_json_destroy(&value);
        reply_error_text(reply, "E_INTERNAL", "the state value cannot be encoded");
        return;
    }
    const al_type_desc_t *t = &d->types[type];
    al_json_t *j = al_host_reply_result(reply);
    bool ok = kv_str(j, "type", t->name ? t->name : kind_name(t->kind)) &&
              kv_str(j, "type_hash", t->type_hash) && al_json_key(j, "value") &&
              al_json_raw(j, al_json_data(&value), al_json_size(&value)) &&
              kv_bool(j, "truncated", page.truncated);
    if (ok && page.has_total) kv_u64(j, "total", page.total);
    al_json_destroy(&value);
}

static bool read_grants(const al_host_req_t *req, al_host_reply_t *reply, const char ***out,
                        uint32_t *n)
{
    const al_json_value_t *g = param(req, "grant");
    *out = NULL;
    *n = 0;
    if (!g) return true;
    if (al_json_kind(g) != AL_JSON_ARRAY) return bad_param(reply, "grant", "an array of capability names");
    uint32_t count = 0;
    for (const al_json_value_t *v = al_json_first(g); v; v = al_json_next(g, v)) count++;
    const char **caps = calloc(count ? count : 1, sizeof(*caps));
    if (!caps) {
        reply_error_text(reply, "E_OOM", "cannot read the grant list");
        return false;
    }
    for (const al_json_value_t *v = al_json_first(g); v; v = al_json_next(g, v)) {
        const char *cap = al_json_get_string(req->doc, v, NULL);
        if (!cap) {
            free(caps);
            return bad_param(reply, "grant", "an array of capability names");
        }
        if (!known_cap(cap)) {
            free(caps);
            al_json_t *j = al_host_reply_error(reply, "E_BAD_REQUEST", "unknown capability in grant");
            (void)(kv_str(j, "param", "grant") && kv_str(j, "cap", cap));
            return false;
        }
        caps[(*n)++] = cap;
    }
    *out = caps;
    return true;
}

static void m_patch(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    patch_req_t p = {0};
    const char *snapshot;
    if (!al_host_param_string(req, reply, "so_path", NULL, &p.so_path) ||
        !al_host_param_string(req, reply, "ir_hash", NULL, &p.ir_hash) ||
        !al_host_param_string(req, reply, "base_ir_hash", NULL, &p.base_ir_hash) ||
        !param_u32(req, reply, "probation_ticks", 1, &p.probation) ||
        !param_u32(req, reply, "deadline_ms", 200, &p.deadline) ||
        !al_host_param_string(req, reply, "snapshot", "full", &snapshot) ||
        !al_host_param_string(req, reply, "note", "", &p.note))
        return;
    if (!p.so_path || !p.ir_hash || !p.base_ir_hash) {
        bad_param(reply, !p.so_path ? "so_path" : !p.ir_hash ? "ir_hash" : "base_ir_hash", "a string");
        return;
    }
    if (strcmp(snapshot, "full") != 0 && strcmp(snapshot, "none") != 0) {
        bad_param(reply, "snapshot", "\"full\" or \"none\"");
        return;
    }
    p.snapshot_full = strcmp(snapshot, "full") == 0;
    const al_json_value_t *base_gen = param(req, "base_generation");
    if (base_gen && !al_json_get_u64(base_gen, &p.base_generation)) {
        bad_param(reply, "base_generation", "a non-negative integer");
        return;
    }
    p.has_base_generation = base_gen != NULL;
    if (!read_grants(req, reply, &p.grant, &p.grant_n)) return;
    al_host_error_t err;
    al_host_error_init(&err);
    uint64_t old_gen = 0, new_gen = 0;
    bool migrated = false;
    bool ok = do_patch(host, &p, &err, &old_gen, &new_gen, &migrated);
    free(p.grant);
    if (!ok) {
        al_host_reply_host_error(reply, &err);
        return;
    }
    al_json_t *j = al_host_reply_result(reply);
    (void)(kv_u64(j, "old_gen", old_gen) && kv_u64(j, "new_gen", new_gen) &&
           kv_bool(j, "migrated", migrated) && kv_u64(j, "probation_ticks", p.probation));
}

static void m_rollback(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    uint64_t generation;
    const char *mode, *note;
    trial_t t = {0};
    if (!al_host_param_u64(req, reply, "generation", 0, &generation) ||
        !al_host_param_string(req, reply, "mode", "code", &mode) ||
        !param_u32(req, reply, "probation_ticks", 1, &t.probation) ||
        !param_u32(req, reply, "deadline_ms", 200, &t.deadline) ||
        !al_host_param_string(req, reply, "note", "", &note))
        return;
    bool snapshot = strcmp(mode, "snapshot") == 0;
    if (!snapshot && strcmp(mode, "code") != 0) {
        bad_param(reply, "mode", "\"code\" or \"snapshot\"");
        return;
    }
    if (!snapshot && host->live.invalid) {
        reply_error_text(reply, "E_STATE_INVALID", invalid_state_message);
        return;
    }
    t.note = note;
    al_host_error_t err;
    al_host_error_init(&err);
    /* Only omission selects the default (§7.6). Generations start at 1, so an explicit 0
     * names no retained generation and must not fall through to the default target. */
    bool named = param(req, "generation") != NULL;
    gen_rec_t *target = named ? ring_find(host, generation) : default_target(host);
    if (!target) {
        if (named)
            al_host_error_set(&err, "E_ROLLBACK_UNAVAILABLE", "generation %llu is not retained",
                              (unsigned long long)generation);
        else
            al_host_error_set(&err, "E_ROLLBACK_UNAVAILABLE",
                              "no retained superseded generation runs a different program");
        if (named) al_host_error_u64(&err, "generation", generation);
        al_host_reply_host_error(reply, &err);
        return;
    }
    uint64_t old_gen = 0, new_gen = 0;
    if (!start_rollback(host, &t, target, snapshot, &err)) {
        trial_free(host, &t);
        al_host_reply_host_error(reply, &err);
        return;
    }
    uint64_t target_gen = t.target_gen, discarded = t.discarded;
    uint32_t probation = t.probation;
    if (!run_trial(host, &t, &err, &old_gen, &new_gen)) {
        al_host_reply_host_error(reply, &err);
        return;
    }
    al_json_t *j = al_host_reply_result(reply);
    bool ok = kv_u64(j, "old_gen", old_gen) && kv_u64(j, "new_gen", new_gen) && kv_str(j, "mode", mode) &&
              kv_u64(j, "target_gen", target_gen) && kv_u64(j, "probation_ticks", probation);
    if (ok && snapshot) kv_u64(j, "discarded_ticks", discarded);
}

static void reply_status(al_host_t *host, al_host_reply_t *reply)
{
    al_json_t *j = al_host_reply_result(reply);
    (void)(kv_str(j, "status", status_name(host->status)) && kv_u64(j, "tick", host->live.tick));
}

static void reply_fault(al_host_reply_t *reply, const char *code, const char *message,
                        const al_host_fault_t *f, uint64_t ticks_run, bool with_ticks)
{
    al_json_t *j = al_host_reply_error(reply, code, message);
    bool ok = al_json_key(j, "fault") && al_host_fault_write(j, f);
    if (ok && with_ticks) kv_u64(j, "ticks_run", ticks_run);
}

static void m_resume(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    if (host->status == AL_HOST_RUNNING) {
        reply_error_text(reply, "E_NOT_PARKED", "the cell is running");
        return;
    }
    /* DESIGN.md §7.5: invariants are always checked on resume, from a parked or
     * a paused cell, regardless of --check-invariants. A failure changes
     * nothing: the cell keeps its status, tick and last fault. Only a check
     * that leaves the live state invalid (§7.4) records its fault and parks. */
    al_host_fault_t f;
    if (!al_host_check_invariants(host, NULL, NULL, host->live.state, host->live.domain,
                                  host->cfg.step_deadline_ms, &f)) {
        f.phase = "resume";
        if (host->live.invalid) {
            host->last_fault = f;
            park(host);
        }
        reply_fault(reply, "E_INVARIANT_VIOLATION",
                    host->status == AL_HOST_PARKED ? "invariants still fail; the cell stays parked"
                                                   : "invariants fail; the cell stays paused",
                    &f, 0, false);
        return;
    }
    set_status(host, AL_HOST_RUNNING);
    reply_status(host, reply);
}

static void m_pause(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    if (host->status == AL_HOST_RUNNING) set_status(host, AL_HOST_PAUSED);
    reply_status(host, reply);
}

static void m_tick(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    uint32_t count;
    if (!param_u32(req, reply, "count", 1, &count)) return;
    if (host->status != AL_HOST_PAUSED) {
        reply_error_text(reply, "E_NOT_PAUSED", "tick runs steps only while the cell is paused");
        return;
    }
    /* A step that reaches --max-ticks requests the exit: stop the batch at that boundary. */
    uint32_t ran = 0;
    al_host_error_t err;
    al_host_error_init(&err);
    for (; ran < count && !atomic_load(&host->exit_requested); ran++) {
        al_host_fault_t f;
        if (!do_step(host, true, &f, &err)) {
            const char *code = strcmp(f.kind, "invariant") == 0 ? "E_INVARIANT_VIOLATION"
                               : al_host_fault_is_timeout(&f) ? "E_STEP_TIMEOUT" : "E_STEP_TRAP";
            reply_fault(reply, code, "a step faulted; the cell is parked", &f, ran, true);
            return;
        }
        if (err.code) {
            al_host_error_u64(&err, "ticks_run", ran + 1);
            al_host_reply_host_error(reply, &err);
            return;
        }
    }
    al_json_t *j = al_host_reply_result(reply);
    (void)(kv_u64(j, "ticks_run", ran) && kv_u64(j, "tick", host->live.tick) &&
           kv_str(j, "status", status_name(host->status)));
}

static bool write_entry(al_json_t *j, const al_host_history_entry_t *e)
{
    bool ok = al_json_object_begin(j) && kv_u64(j, "seq", e->seq) && kv_opt_u64(j, "gen", e->has_gen, e->gen) &&
              kv_str(j, "ir_hash", e->ir_hash) &&
              kv_str(j, "state_type_hash", e->state_type_hash[0] ? e->state_type_hash : NULL) &&
              kv_str(j, "kind", e->kind) && kv_opt_u64(j, "parent_gen", e->has_parent, e->parent_gen) &&
              kv_str(j, "status", e->status) && al_json_key(j, "timestamp") &&
              al_json_i64(j, e->timestamp_ms) && kv_str(j, "note", e->note ? e->note : "");
    if (ok && e->mode) ok = kv_str(j, "mode", e->mode) && kv_u64(j, "target_gen", e->target_gen);
    if (ok && e->mode && strcmp(e->mode, "snapshot") == 0)
        ok = kv_u64(j, "discarded_ticks", e->discarded_ticks);
    if (ok && (strcmp(e->kind, "patch") == 0 || strcmp(e->kind, "rollback") == 0))
        ok = kv_u64(j, "probation_ticks", e->probation_ticks) && kv_bool(j, "migrated", e->migrated);
    if (ok && e->grant) {
        ok = al_json_key(j, "grant") && al_json_array_begin(j);
        for (const char *s = e->grant; ok && *s;) {
            size_t n = strcspn(s, ",");
            ok = al_json_string_n(j, s, n);
            s += n + (s[n] == ',');
        }
        ok = ok && al_json_array_end(j);
    }
    if (ok && e->source) ok = kv_str(j, "source", e->source);
    if (ok && e->error) ok = kv_str(j, "error", e->error);
    if (ok && e->fault.present) ok = al_json_key(j, "fault") && al_host_fault_write(j, &e->fault);
    return ok && al_json_object_end(j);
}

static void m_history(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    al_json_t *j = al_host_reply_result(reply);
    bool ok = al_json_key(j, "entries") && al_json_array_begin(j);
    for (size_t i = 0; ok && i < host->hist_len; i++) ok = write_entry(j, &host->hist[i]);
    (void)(ok && al_json_array_end(j));
}

static void m_shutdown(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    al_host_error_t err;
    al_host_error_init(&err);
    if (!al_host_finalize(host, &err)) {
        al_host_reply_host_error(reply, &err);
        return;
    }
    request_exit(host, 0);
    al_host_reply_result(reply);
}

static const struct {
    const char *name;
    al_host_method_fn fn;
} builtin_methods[] = {
    {"inspect", m_inspect}, {"source", m_source}, {"state", m_state},
    {"patch", m_patch}, {"rollback", m_rollback}, {"resume", m_resume},
    {"pause", m_pause}, {"tick", m_tick}, {"history", m_history},
    {"shutdown", m_shutdown},
};

bool al_host_register_method(al_host_t *host, const char *name, al_host_method_fn fn, void *user)
{
    for (size_t i = 0; i < host->method_count; i++) {
        if (strcmp(host->methods[i].name, name) == 0) {
            host->methods[i].fn = fn;
            host->methods[i].user = user;
            return true;
        }
    }
    if (host->method_count == host->method_cap) {
        size_t cap = host->method_cap ? 2 * host->method_cap : 16;
        method_t *m = realloc(host->methods, cap * sizeof(*m));
        if (!m) return false;
        host->methods = m;
        host->method_cap = cap;
    }
    char *copy = strdup(name);
    if (!copy) return false;
    host->methods[host->method_count++] = (method_t){copy, fn, user};
    return true;
}

void al_host_request(al_host_t *host, const al_json_doc_t *doc, const al_json_value_t *request,
                     al_json_t *out)
{
    al_host_request_ex(host, doc, request, 1, NULL, out);
}

/* The method a request names; on wire 3 a "wire3."-prefixed registration takes precedence. */
static size_t find_method(const al_host_t *host, const char *method, uint32_t wire)
{
    if (wire == 3) {
        for (size_t i = 0; i < host->method_count; i++) {
            const char *n = host->methods[i].name;
            if (strncmp(n, "wire3.", 6) == 0 && strcmp(n + 6, method) == 0) return i;
        }
    }
    size_t i = 0;
    while (i < host->method_count && strcmp(host->methods[i].name, method) != 0) i++;
    return i;
}

void al_host_request_ex(al_host_t *host, const al_json_doc_t *doc, const al_json_value_t *request,
                        uint32_t wire, void *ctx, al_json_t *out)
{
    al_host_reply_t r = {.doc = doc, .wire = wire};
    const char *method = NULL;
    const al_json_value_t *params = NULL;
    uint64_t v = 1;
    if (al_json_kind(request) == AL_JSON_OBJECT) {
        r.id = al_json_get(doc, request, "id");
        method = al_json_get_string(doc, al_json_get(doc, request, "method"), NULL);
        params = al_json_get(doc, request, "params");
        const al_json_value_t *version = al_json_get(doc, request, "v");
        if (version && !al_json_get_u64(version, &v)) v = 0;
    }
    if (!method || v != wire || (params && al_json_kind(params) != AL_JSON_OBJECT &&
                                 al_json_kind(params) != AL_JSON_NULL)) {
        reply_error_text(&r, "E_BAD_REQUEST", wire == 3 ? "expected {\"v\":3,\"id\",\"method\",\"params\":{...}}"
                                                        : "expected {\"v\":1,\"id\",\"method\",\"params\":{...}}");
    } else if (host->stopped || host->shutdown_done) {
        reply_error_text(&r, "E_SHUTTING_DOWN", "the host is shutting down");
    } else {
        size_t i = find_method(host, method, wire);
        if (i == host->method_count) {
            al_json_t *j = al_host_reply_error(&r, "E_UNKNOWN_METHOD", "unknown method");
            kv_str(j, "method", method);
        } else if (host->live.invalid && !same(method, "inspect") && !same(method, "source") &&
                   !same(method, "source_open") &&
                   !same(method, "history") && !same(method, "ping") && !same(method, "interrupt") &&
                   !same(method, "pause") && !same(method, "shutdown") && !same(method, "rollback")) {
            /* New extensions are state-dependent unless explicitly admitted here. */
            reply_error_text(&r, "E_STATE_INVALID", invalid_state_message);
        } else {
            al_host_req_t req = {doc, al_json_kind(params) == AL_JSON_OBJECT ? params : NULL, method, wire, ctx};
            host->methods[i].fn(host, &req, &r, host->methods[i].user);
        }
    }
    reply_finish(&r);
    al_json_destroy(out);
    *out = r.json;
}

/* ==== Building blocks ======================================================= */

const al_cell_descriptor_t *al_host_active_descriptor(const al_host_t *h) { return h->active.code->d; }
const al_fnptr_t *al_host_active_imports(const al_host_t *h) { return h->active.code->imports; }
void *al_host_live_state(const al_host_t *h) { return h->live.state; }
al_domain_t *al_host_live_domain(const al_host_t *h) { return h->live.domain; }
uint64_t al_host_generation(const al_host_t *h) { return h->active.gen; }
uint64_t al_host_tick_count(const al_host_t *h) { return h->live.tick; }
int al_host_status(const al_host_t *h) { return h->status; }
size_t al_host_images_loaded(const al_host_t *h) { return h->images_loaded; }
bool al_host_tainted(const al_host_t *h) { return h->tainted; }
void al_host_mark_dirty(al_host_t *h) { h->dirty = true; }
bool al_host_dirty_since_parent(const al_host_t *h) { return h->dirty; }

const char *const *al_host_grants(const al_host_t *h, uint32_t *count)
{
    *count = h->grant_count;
    return (const char *const *)h->grants;
}

bool al_host_add_observer(al_host_t *h, const al_host_observer_t *o)
{
    return al_host_config_add_observer(&h->cfg, o);
}

al_host_snapshot_t *al_host_snapshot_take(al_host_t *h, al_host_error_t *err)
{
    if (h->live.invalid) {
        al_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return NULL;
    }
    al_host_snapshot_t *s = calloc(1, sizeof(*s));
    if (!s || !inst_clone(h, h->active.code->d, &h->live, &s->inst)) {
        free(s);
        al_host_error_set(err, "E_OOM", "cannot clone the live state");
        return NULL;
    }
    return s;
}

void al_host_snapshot_restore(al_host_t *h, al_host_snapshot_t *s)
{
    inst_free(&h->live);
    h->live = s->inst;
    free(s);
}

void al_host_snapshot_discard(al_host_t *h, al_host_snapshot_t *s)
{
    (void)h;
    if (!s) return;
    inst_free(&s->inst);
    free(s);
}

al_resources_t *al_host_resources(al_host_t *h) { return &h->resources; }

bool al_host_replace_state(al_host_t *h, void *state, al_domain_t *domain, al_host_error_t *err)
{
    const al_cell_descriptor_t *d = h->active.code->d;
    const char *why;
    if (!state || !domain || !al_reflect_validate(d->types, d->state_type, state, &why)) {
        al_host_error_set(err, "E_BAD_REQUEST", "the replacement state is not valid");
        return false;
    }
    size_t previous_quota = al_domain_quota(domain);
    if (!al_domain_set_quota(domain, h->cfg.mem_limit)) {
        al_host_error_set(err, "E_OOM", "replacement state exceeds the memory limit");
        return false;
    }
    if (h->cfg.store.publish_fault_restore &&
        !h->cfg.store.publish_fault_restore(h->cfg.store.user, h, state, err)) {
        al_domain_set_quota(domain, previous_quota);
        return false;
    }
    uint64_t tick = h->live.tick;
    inst_free(&h->live);
    h->live = (inst_t){.state = state, .domain = domain, .tick = tick};
    h->dirty = true;
    return true;
}

/* ==== Life cycle ============================================================ */

void al_host_config_init(al_host_config_t *cfg)
{
    memset(cfg, 0, sizeof(*cfg));
    cfg->tick_ms = 16;
    cfg->snapshots = 1;
}

bool al_host_config_add_observer(al_host_config_t *cfg, const al_host_observer_t *o)
{
    if (cfg->observer_count == AL_HOST_MAX_OBSERVERS) return false;
    cfg->observers[cfg->observer_count++] = *o;
    return true;
}

static bool private_dir_ok(const char *dir)
{
    struct stat st;
    return dir && lstat(dir, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == geteuid() &&
           (st.st_mode & 077) == 0;
}

static bool copy_grants(al_host_t *host, const char *const *caps, uint32_t n, al_host_error_t *err)
{
    for (uint32_t i = 0; i < n; i++) {
        if (!caps[i] || !known_cap(caps[i])) {
            al_host_error_set(err, "E_BAD_REQUEST", "unknown capability in the grant set");
            al_host_error_str(err, "cap", caps[i]);
            return false;
        }
    }
    char **g;
    uint32_t count;
    if (!grants_union(NULL, 0, caps, n, &g, &count)) {
        al_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        return false;
    }
    grants_free(host->grants, host->grant_count);
    host->grants = g;
    host->grant_count = count;
    return true;
}

static void init_failed(al_host_error_t *err, const char *what)
{
    al_host_error_set(err, "E_INIT_FAILED", "%s: %s", what,
                      err->fault.invariant_index >= 0 ? err->fault.invariant : "trap");
}

static bool start_fresh(al_host_t *host, code_t *code, al_host_error_t *err)
{
    const al_cell_descriptor_t *d = code->d;
    inst_t live;
    if (!inst_new(host, d, &live)) {
        al_host_error_set(err, "E_OOM", "cannot allocate the initial state");
        return false;
    }
    call_t c = {.state = live.state};
    al_guard_result_t r;
    invoke(host, code, live.domain, call_init, &c, host->cfg.step_deadline_ms, &r);
    if (r.kind != AL_GUARD_OK) {
        al_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "init", &err->fault);
        al_host_error_set(err, "E_INIT_FAILED", "init %s",
                          al_host_fault_is_timeout(&err->fault) ? "exceeded its deadline" : "trapped");
        inst_free(&live);
        return false;
    }
    if (!al_host_check_invariants(host, d, code->imports, live.state, live.domain,
                                  host->cfg.step_deadline_ms, &err->fault)) {
        err->fault.phase = "init";
        init_failed(err, "invariant violated after init");
        inst_free(&live);
        return false;
    }
    hist_slot_t slot;
    al_host_history_entry_t want = {0};
    if (!history_reserve(host, &want, &slot)) {
        al_host_error_set(err, "E_OOM", "cannot reserve the history entry of the initial generation");
        inst_free(&live);
        return false;
    }
    uint64_t gen = host->next_gen++;
    if (!reserve(host, gen, err)) {
        history_release(host, &slot);
        inst_free(&live);
        return false;
    }
    uint64_t seq = host->next_seq++;
    trial_t t = {.tr = AL_HOST_TR_START, .kind = "start", .code = code,
                 .grants = host->grants, .grant_count = host->grant_count};
    gen_rec_t none = {0};
    al_host_commit_t commit;
    fill_commit(host, &t, gen, seq, &none, live.state, 0, 0, &commit);
    if (decide(host, &commit, err) != VOTE_COMMIT) {
        history_release(host, &slot);
        inst_free(&live);
        return false;
    }
    host->live = live;
    host->active = (gen_rec_t){.gen = gen, .seq = seq, .code = code};
    al_host_history_entry_t e;
    entry_init(host, &e, "start", "active");
    e.has_parent = false;
    e.seq = seq;
    e.has_gen = true;
    e.gen = gen;
    copy_text(e.ir_hash, sizeof(e.ir_hash), code->ir_hash);
    copy_text(e.state_type_hash, sizeof(e.state_type_hash), code->state_hash);
    host->active.entry = history_commit(host, &e, &slot, true);
    return true;
}

/* load_state replaces init: no live events, commits, probation or new numbers. */
static bool start_recovered(al_host_t *host, code_t *code, al_host_error_t *err)
{
    const al_cell_descriptor_t *d = code->d;
    al_host_recovery_t rec = {.desc = d, .mem_limit = host->cfg.mem_limit};
    if (!host->cfg.store.load_state(host->cfg.store.user, host, &rec, err)) {
        if (rec.domain) al_domain_destroy(rec.domain);
        if (!err->code) al_host_error_set(err, "E_INIT_FAILED", "load_state failed");
        return false;
    }
    inst_t live = {.state = rec.state, .domain = rec.domain, .tick = rec.tick};
    const char *why = NULL;
    hist_slot_t slot = {0};
    al_host_history_entry_t want = {.note = "recovered"};
    if (!rec.state || !rec.domain || !rec.gen) {
        al_host_error_set(err, "E_INIT_FAILED", "load_state returned no state or identity");
    } else if (!al_reflect_validate(d->types, d->state_type, rec.state, &why)) {
        al_host_error_set(err, "E_INIT_FAILED", "recovered state is invalid: %s", why);
    } else if (!al_domain_set_quota(rec.domain, host->cfg.mem_limit)) {
        al_host_error_set(err, "E_OOM", "recovered state exceeds the memory limit");
    } else if (rec.grants_set && !copy_grants(host, rec.grants, rec.grant_count, err)) {
        /* err is set */
    } else if (!resolve_imports(host, code, host->grants, host->grant_count, err)) {
        /* err is set */
    } else if (!al_host_check_invariants(host, d, code->imports, rec.state, rec.domain,
                                         host->cfg.step_deadline_ms, &err->fault)) {
        err->fault.phase = "init";
        init_failed(err, "invariant violated by the recovered state");
    } else if (!history_reserve(host, &want, &slot)) {
        al_host_error_set(err, "E_OOM", "cannot reserve the history entry of the recovered generation");
    } else {
        host->live = live;
        host->active = (gen_rec_t){.gen = rec.gen, .seq = rec.commit_seq, .code = code};
        host->next_gen = rec.next_gen > rec.gen ? rec.next_gen : rec.gen + 1;
        host->next_seq = rec.next_seq > rec.commit_seq ? rec.next_seq : rec.commit_seq + 1;
        host->dirty = rec.dirty;
        al_host_history_entry_t e;
        entry_init(host, &e, "start", "active");
        e.has_parent = false;
        e.seq = rec.commit_seq ? rec.commit_seq : host->next_seq;
        e.has_gen = true;
        e.gen = rec.gen;
        e.note = "recovered";
        copy_text(e.ir_hash, sizeof(e.ir_hash), code->ir_hash);
        copy_text(e.state_type_hash, sizeof(e.state_type_hash), code->state_hash);
        host->active.entry = history_commit(host, &e, &slot, false);
        return true;
    }
    inst_free(&live);
    return false;
}

static void host_free(al_host_t *host)
{
    al_resources_destroy(&host->resources);
    inst_free(&host->live);
    for (uint32_t i = 0; i < host->ring_len; i++) gen_release(host, &host->ring[i]);
    host->ring_len = 0;
    gen_release(host, &host->active);
    if (host->guard) al_guard_destroy(host->guard);
    for (size_t i = 0; i < host->hist_len; i++) {
        free(host->hist[i].note);
        free(host->hist[i].source);
        free(host->hist[i].grant);
    }
    free(host->hist);
    for (size_t i = 0; i < host->method_count; i++) free(host->methods[i].name);
    free(host->methods);
    grants_free(host->grants, host->grant_count);
    free(host->gen_dir);
    free(host->cell_name);
    free(host);
}

/* The exit status of a run-once program (DESIGN.md §10.6.5): its u8 state, which the main block
 * set to 0 or to the code of exit(code). A program built before A66 has a bool placeholder
 * state (false) and exits 0. */
static int run_once_status(const code_t *code, const void *state)
{
    const al_cell_descriptor_t *d = code->d;
    if (!state || d->state_type >= d->type_count || d->types[d->state_type].kind != AL_K_U8) return 0;
    return *(const uint8_t *)state;
}

static bool create_steps(al_host_t *h, const al_host_config_t *cfg, al_host_error_t *err)
{
    if (!private_dir_ok(cfg->gen_dir)) {
        al_host_error_set(err, "E_INIT_FAILED",
                          "the generation directory must be a private (0700) directory of this user");
        al_host_error_str(err, "gen_dir", cfg->gen_dir);
        return false;
    }
    for (size_t i = 0; i < sizeof(builtin_methods) / sizeof(builtin_methods[0]); i++)
        if (!al_host_register_method(h, builtin_methods[i].name, builtin_methods[i].fn, NULL)) {
            al_host_error_set(err, "E_OOM", "cannot register methods");
            return false;
        }
    if (!(h->gen_dir = strdup(cfg->gen_dir))) {
        al_host_error_set(err, "E_OOM", "cannot copy the configuration");
        return false;
    }
    if (!(h->guard = al_guard_create(&h->ctx, cfg->stack_bytes))) {
        al_host_error_set(err, "E_INIT_FAILED",
                          "cannot arm the guard: the cell thread needs a fixed stack mapping "
                          "(al_host_run_cell_thread) and unblocked fault signals");
        return false;
    }
    code_t *code = code_load(h, cfg->so_path, true, err);
    if (!code) return false;
    if (cfg->initial_loaded && !cfg->initial_loaded(cfg->initial_loaded_user, !code->d->step, err)) {
        code_unref(h, code);
        return false;
    }
    if (!code->d->step && (cfg->start_paused || cfg->store_dir || cfg->store.load_state || cfg->store.first_gen)) {
        /* A run-once program exits after init: nothing to pause, store or restore (§10.6.1). */
        al_host_error_set(err, "E_USAGE", "a run-once program cannot start paused or use a store");
        code_unref(h, code);
        return false;
    }
    h->active.code = code; /* owned here until start succeeds */
    if (!(h->cell_name = strdup(code->d->cell_name))) {
        al_host_error_set(err, "E_OOM", "cannot copy the cell name");
        return false;
    }
    const al_cell_descriptor_t *d = code->d;
    if (!cfg->grants_set && !cfg->store.load_state && granted(d->caps, d->cap_count, "process")) {
        al_host_error_set(err, "E_CAP_NOT_GRANTED", "native child execution requires an explicit grant");
        al_host_error_str(err, "cap", "process");
        return false;
    }
    if (!copy_grants(h, cfg->grants_set ? cfg->grants : d->caps,
                     cfg->grants_set ? cfg->grant_count : d->cap_count, err))
        return false;
    h->active.code = NULL;
    bool ok;
    if (cfg->store.load_state) {
        ok = start_recovered(h, code, err);
    } else {
        if (cfg->store.first_gen) {
            uint64_t first = cfg->store.first_gen(cfg->store.user, h);
            if (first > h->next_gen) h->next_gen = first;
        }
        /* Synchronous streams must not hold up a live update point or a configured deadline. */
        bool blocking_io = !d->step && !cfg->step_deadline_ms;
        ok = resolve_into(h, d, code->imports, (const char *const *)h->grants, h->grant_count, blocking_io, err) &&
             start_fresh(h, code, err);
    }
    if (!ok) {
        code_unref(h, code);
        return false;
    }
    h->status = cfg->start_paused ? AL_HOST_PAUSED : AL_HOST_RUNNING;
    if (!code->d->step) request_exit(h, run_once_status(code, h->live.state)); /* run once: no tick */
    return true;
}

al_host_t *al_host_create(const al_host_config_t *cfg, al_json_t *err_json)
{
    al_host_error_t err;
    al_host_error_init(&err);
    al_host_t *h = calloc(1, sizeof(*h));
    if (h) {
        h->cfg = *cfg;
        if (!h->cfg.tick_ms) h->cfg.tick_ms = 16;
        h->api = (al_host_api_t){
            .abi_version = AL_RT_ABI_VERSION, .api_size = sizeof(al_host_api_t),
            .trap = al_guard_trap, .safepoint = al_guard_safepoint,
            .arena_init = api_arena_init, .arena_destroy = api_arena_destroy,
            .arena_alloc = api_arena_alloc, .arena_free = api_arena_free,
            .arena_clone_shape = api_arena_clone_shape,
            .bytes_grow = api_bytes_grow, .bytes_destroy = api_bytes_destroy,
            .bytes_clone = api_bytes_clone,
            .seq_append = api_seq_append, .seq_remove = api_seq_remove,
        };
        h->ctx.api = &h->api;
        atomic_init(&h->ctx.poll, 0);
        h->ctx.host = &h->hctx;
        h->hctx.host = h;
        h->hctx.base.user = h;
        h->hctx.base.resources = &h->resources;
        h->resources.process_forbidden = cfg->controlled;
        h->next_gen = h->next_seq = 1;
        atomic_init(&h->step_started, 0);
        atomic_init(&h->exit_requested, false);
        atomic_init(&h->exit_status, 0);
        h->last_fault.invariant_index = -1;
        if (create_steps(h, cfg, &err)) return h;
        if (h->active.code) gen_release(h, &h->active);
        host_free(h);
    } else {
        al_host_error_set(&err, "E_OOM", "cannot allocate the host");
    }
    if (err_json) {
        al_json_destroy(err_json);
        (void)(al_json_object_begin(err_json) && kv_bool(err_json, "ok", false) &&
               al_json_key(err_json, "error") && al_host_error_write(err_json, &err) &&
               al_json_object_end(err_json));
    }
    return NULL;
}

void al_host_destroy(al_host_t *host)
{
    if (!host) return;
    al_host_error_t err;
    al_host_error_init(&err);
    if (!al_host_finalize(host, &err))
        fprintf(stderr, "agentlang-host: final checkpoint: %s: %s\n", err.code, err.message);
    host_free(host);
}

al_guard_t *al_host_guard(al_host_t *h) { return h->guard; }
uint64_t al_host_step_started_ns(const al_host_t *h) { return atomic_load(&h->step_started); }
const char *al_host_cell_name(const al_host_t *h) { return h->cell_name; }
bool al_host_run_once(const al_host_t *h) { return h->active.code && !h->active.code->d->step; }
uint32_t al_host_tick_ms(const al_host_t *h) { return h->cfg.tick_ms; }

bool al_host_should_exit(const al_host_t *h, int *status)
{
    if (!atomic_load(&h->exit_requested)) return false;
    if (status) *status = atomic_load(&h->exit_status);
    return true;
}

int al_host_run_cell_thread(size_t stack_bytes, void *(*fn)(void *), void *arg, void **result)
{
    long page = sysconf(_SC_PAGESIZE);
    if (page <= 0) return EINVAL;
    size_t p = (size_t)page;
    size_t size = stack_bytes ? stack_bytes : DEFAULT_CELL_STACK;
    size = (size + p - 1) / p * p;
    size_t guard = (AL_STACK_FRAME_MAX + p - 1) / p * p;
    size_t total = size + 2 * guard;
    unsigned char *map = mmap(NULL, total, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK, -1, 0);
    if (map == MAP_FAILED) return errno;
    int rc = mprotect(map + guard, size, PROT_READ | PROT_WRITE) ? errno : 0;
    pthread_attr_t attr;
    pthread_t thread;
    if (!rc) rc = pthread_attr_init(&attr);
    if (!rc) {
        rc = pthread_attr_setstack(&attr, map + guard, size);
        if (!rc) rc = pthread_create(&thread, &attr, fn, arg);
        pthread_attr_destroy(&attr);
        if (!rc) rc = pthread_join(thread, result);
    }
    munmap(map, total);
    return rc;
}
