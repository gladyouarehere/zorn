#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE /* MAP_ANONYMOUS and MAP_STACK for the cell-thread stack */
#include "zorn_host.h"
#include "zorn_host_base.h"
#include "zorn_host_trial.h"
#include "zorn_transfer.h"
#include "zorn_resource.h"
#include "zorn_store.h"
#include "zorn_native.h"
#include "zorn_platform.h"
#include "zorn_reflect.h"
#include "zorn_capture.h"

#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define NS_PER_MS UINT64_C(1000000)
#define NS_PER_SEC UINT64_C(1000000000)
#define DEFAULT_CELL_STACK ((size_t)16 * 1024 * 1024)
static const char invalid_state_message[] =
    "live state failed structural validation; restore a snapshot or restart from a checkpoint";

/* ==== Internal types ======================================================== */

struct zorn_host_image {
    void *dl;
    char *path;
    const void *desc;
};

/* A loaded cell image with its imports resolved; shared by the generations running it. */
typedef struct code {
    zorn_host_image_t *image;
    const zorn_cell_descriptor_t *d;
    zorn_fnptr_t *imports;
    char ir_hash[65], state_hash[65];
    _Atomic unsigned refs;
} code_t;

/* A state instance owns one allocation domain (DESIGN.md §7.7). */
typedef struct inst {
    void *state;
    zorn_domain_t *domain;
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

/* One private pass. The cell stack only appends to this preallocated buffer. */
typedef struct trial_output {
    uint32_t count, len, lengths[ZORN_HOST_TRIAL_BATCHES_MAX];
    bool overflow;
    unsigned char data[ZORN_HOST_TRIAL_BYTES_MAX];
} trial_output_t;

/* A verified, retained candidate (DESIGN.md §7.3 staging). It owns the loaded
 * code, the private migrated/cloned instance and the provisional grant set. */
typedef struct retained {
    bool used;
    char id[ZORN_HOST_CANDIDATE_ID_MAX];
    code_t *code;
    inst_t inst;
    char **grants, **base_grants;
    uint32_t grant_count, base_grant_count;
    char *grant_added;
    char note[128];
    uint64_t base_gen, base_commit, cursor, epoch, pin_tick;
    char base_ir[65];
    uint32_t ran_ticks;
    uint64_t trial_id, replay_bytes;
    uint32_t replay_count, catch_up_ticks;
    trial_output_t *output;
    bool migrated;
    char state_digest[65], output_digest[65];
} retained_t;

/* A published candidate receipt retained for an idempotent replay. */
typedef struct receipt_rec {
    bool used;
    char key[96], base_ir[65];
    zorn_host_receipt_t receipt;
} receipt_rec_t;

struct zorn_host_snapshot {
    inst_t inst;
};

typedef struct method {
    char *name;
    zorn_host_method_fn fn;
    void *user;
} method_t;

struct zorn_host_reply {
    zorn_json_t json;
    const zorn_json_doc_t *doc;
    const zorn_json_value_t *id;
    int open; /* 0: nothing written, 1: result or details open, 2: complete */
    bool error;
    uint32_t wire; /* envelope version: 1, or 3 on a negotiated managed stream */
};

typedef struct host_ctx {
    zorn_ctx_host_t base; /* ctx->host points here; base must stay first */
    zorn_host_t *host;
} host_ctx_t;

typedef struct callback_bridge callback_bridge_t;
typedef struct callback_token {
    callback_bridge_t *bridge;
    char *name, *sig;
    struct callback_token *next;
} callback_token_t;

struct callback_bridge {
    zorn_callback_host_t api;
    pthread_mutex_t lock;
    pthread_cond_t idle;
    zorn_host_t *host;
    code_t *published;
    callback_token_t *tokens;
    unsigned calls;
    bool binding;
};

/* The adapter can retain its wrapper and tokens forever; it cannot be rebound
 * to another host incarnation without silently changing their meaning. */
static _Atomic bool callback_adapter_claimed;

struct zorn_host {
    zorn_resources_t resources;
    zorn_capture_t *capture;
    int observation_guard_fd;
    uint64_t observation_guard_nonce;
    zorn_ctx_t ctx;
    host_ctx_t hctx;
    zorn_host_api_t api;
    zorn_guard_t *guard;
    zorn_host_config_t cfg;
    char *gen_dir, *cell_name;
    uint64_t image_counter;
    _Atomic size_t images_loaded;

    callback_bridge_t *callbacks;
    gen_rec_t active;
    inst_t live;
    gen_rec_t ring[ZORN_HOST_RING]; /* superseded generations, oldest first */
    uint32_t ring_len;

    int status;
    zorn_host_fault_t last_fault;
    bool tainted, dirty, shutdown_done, stopped;
    uint64_t next_gen, next_seq, since_check;
    char **grants;
    uint32_t grant_count;

    /* Retained staging (DESIGN.md §7.3): candidates beside the active generation. */
    retained_t cands[ZORN_HOST_CANDIDATES_MAX];
    uint64_t next_candidate, next_trial;
    receipt_rec_t receipts[ZORN_HOST_RECEIPTS_MAX];
    uint32_t receipt_next;
    /* Trial replay and output, valid only during a stage/publish cell call. */
    _Atomic bool trial_active;
    const char *const *trial_batch;
    const uint64_t *trial_batch_len;
    uint32_t trial_batch_count, trial_batch_next;
    uint64_t trial_epoch;
    trial_output_t *trial_out;

    zorn_host_history_entry_t *hist;
    size_t hist_len, hist_cap;
    size_t hist_reserved; /* slots promised to commits in flight (hist_len + reserved <= cap) */
    method_t *methods;
    size_t method_count, method_cap;
    void *unit_data;
    void (*unit_data_destroy)(zorn_host_t *, void *);

    bool scheduled_step_started;
    /* prev_step_start and last_step_end bracket the most recent step on CLOCK_MONOTONIC. */
    uint64_t prev_step_start, last_step_end, last_step_ns, max_step_ns, total_step_ns, timed_steps;

    _Atomic uint64_t step_started;
    _Atomic bool exit_requested;
    _Atomic int exit_status;
};

/* ==== Trial seam for bounded providers ====================================== */

static zorn_host_t *trial_host(const zorn_ctx_t *ctx)
{
    const zorn_ctx_host_t *h = ctx && ctx->host ? (const zorn_ctx_host_t *)ctx->host : NULL;
    return h ? h->trial : NULL;
}

bool zorn_host_trial_active(const zorn_ctx_t *ctx)
{
    const zorn_host_t *h = trial_host(ctx);
    return h && atomic_load_explicit(&h->trial_active, memory_order_acquire);
}

bool zorn_host_trial_batch(const zorn_ctx_t *ctx, const unsigned char **data, uint64_t *len,
                           uint64_t capacity)
{
    zorn_host_t *h = trial_host(ctx);
    if (!h || !atomic_load_explicit(&h->trial_active, memory_order_acquire) ||
        h->trial_batch_next >= h->trial_batch_count) return false;
    uint32_t i = h->trial_batch_next++;
    *data = (const unsigned char *)h->trial_batch[i];
    *len = h->trial_batch_len[i];
    if (*len > capacity) h->trial_out->overflow = true;
    return true;
}

bool zorn_host_trial_submit(const zorn_ctx_t *ctx, const void *data, uint64_t len, uint64_t capacity)
{
    zorn_host_t *h = trial_host(ctx);
    if (!h || !atomic_load_explicit(&h->trial_active, memory_order_acquire)) return false;
    trial_output_t *out = h->trial_out;
    if (!data || !len || len > capacity || out->count >= ZORN_HOST_TRIAL_BATCHES_MAX ||
        len > sizeof(out->data) - out->len) {
        out->overflow = true;
        return false;
    }
    memcpy(out->data + out->len, data, (size_t)len);
    out->lengths[out->count++] = (uint32_t)len;
    out->len += (uint32_t)len;
    return true;
}

uint64_t zorn_host_trial_epoch(const zorn_ctx_t *ctx)
{
    const zorn_host_t *h = trial_host(ctx);
    return h && atomic_load_explicit(&h->trial_active, memory_order_acquire) ? h->trial_epoch : 0;
}

static uint64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * NS_PER_SEC + (uint64_t)t.tv_nsec;
}

static int observation_guard_open(bool controlled)
{
    const char *text = getenv("ZORN_OBSERVATION_GUARD_FD");
    int fd = -1;
    if (text && *text) {
        char *end;
        errno = 0;
        long value = strtol(text, &end, 10);
        if (!errno && end != text && !*end && value >= 0 && value <= INT_MAX) {
            int candidate = (int)value, type = 0;
            socklen_t len = sizeof(type);
            struct sockaddr_un peer;
            socklen_t peer_len = sizeof(peer);
            if (!controlled && getsockopt(candidate, SOL_SOCKET, SO_TYPE, &type, &len) == 0 &&
                len == sizeof(type) && type == SOCK_SEQPACKET &&
                getpeername(candidate, (struct sockaddr *)&peer, &peer_len) == 0 &&
                peer.sun_family == AF_UNIX && fcntl(candidate, F_SETFD, FD_CLOEXEC) == 0)
                fd = candidate;
        }
    }
    (void)unsetenv("ZORN_OBSERVATION_GUARD_FD");
    return fd;
}

static void observation_guard_close(zorn_host_t *host)
{
    if (host->observation_guard_fd >= 0) close(host->observation_guard_fd);
    host->observation_guard_fd = -1;
}

static bool guard_ready(int fd, short events, uint64_t deadline)
{
    uint64_t now = now_ns();
    if (now >= deadline) return false;
    int ms = (int)((deadline - now + NS_PER_MS - 1) / NS_PER_MS);
    struct pollfd p = {fd, events, 0};
    return poll(&p, 1, ms) == 1 && (p.revents & events) &&
           !(p.revents & (POLLERR | POLLHUP | POLLNVAL));
}

bool zorn_host_frame_gate(zorn_host_t *host, uint64_t nonce, zorn_host_error_t *err)
{
    if (!nonce) return true;
    int fd = host->observation_guard_fd;
    uint64_t response[3], sequence;
    uint64_t deadline = now_ns() + NS_PER_SEC;
    if (fd < 0 || nonce <= host->observation_guard_nonce ||
        !guard_ready(fd, POLLOUT, deadline) ||
        send(fd, &nonce, sizeof(nonce), MSG_DONTWAIT | MSG_NOSIGNAL) != (ssize_t)sizeof(nonce) ||
        !guard_ready(fd, POLLIN, deadline) ||
        recv(fd, response, sizeof(response), MSG_DONTWAIT | MSG_TRUNC) != (ssize_t)sizeof(response) ||
        response[0] != nonce || response[1] > 1) {
        observation_guard_close(host);
        goto stale;
    }
    host->observation_guard_nonce = nonce;
    if (response[1] == 1 &&
        (!response[2] || (!host->tainted &&
                          zorn_window_observation_watermark(&host->resources, &sequence) &&
                          sequence == response[2]))) return true;
stale:
    zorn_host_error_set(err, "E_NAVIGATION_STALE_SELECTION", "the selected frame is no longer available");
    zorn_host_error_str(err, "reason", "frame");
    return false;
}

static bool phase_trace_enabled(void)
{
    const char *value = getenv("ZORN_PHASE_TRACE");
    return value && strcmp(value, "1") == 0;
}

static void phase_trace(const char *phase, uint64_t start, uint64_t end, bool ok,
                        const char *base, const char *candidate)
{
    fprintf(stderr, "ZORN_PHASE {\"phase\":\"%s\",\"start_ns\":%llu,\"end_ns\":%llu,"
                    "\"ok\":%s,\"base_ir_hash\":\"%s\",\"ir_hash\":\"%s\"}\n",
            phase, (unsigned long long)start, (unsigned long long)end,
            ok ? "true" : "false", base, candidate);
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

void zorn_host_error_init(zorn_host_error_t *e)
{
    memset(e, 0, sizeof(*e));
    e->rolled_back = -1;
    e->fault.invariant_index = -1;
}

void zorn_host_error_set(zorn_host_error_t *e, const char *code, const char *fmt, ...)
{
    va_list args;
    e->code = code;
    va_start(args, fmt);
    vsnprintf(e->message, sizeof(e->message), fmt, args);
    va_end(args);
}

static zorn_host_detail_t *add_detail(zorn_host_error_t *e, const char *key, zorn_host_detail_kind_t kind)
{
    if (e->detail_count == ZORN_HOST_MAX_DETAILS) return NULL;
    zorn_host_detail_t *d = &e->details[e->detail_count++];
    memset(d, 0, sizeof(*d));
    d->key = key;
    d->kind = kind;
    return d;
}

void zorn_host_error_str(zorn_host_error_t *e, const char *key, const char *value)
{
    zorn_host_detail_t *d = add_detail(e, key, value ? ZORN_DETAIL_STRING : ZORN_DETAIL_NULL);
    if (d && value) copy_text(d->str, sizeof(d->str), value);
}

void zorn_host_error_u64(zorn_host_error_t *e, const char *key, uint64_t value)
{
    zorn_host_detail_t *d = add_detail(e, key, ZORN_DETAIL_U64);
    if (d) d->u64 = value;
}

void zorn_host_error_bool(zorn_host_error_t *e, const char *key, bool value)
{
    zorn_host_detail_t *d = add_detail(e, key, ZORN_DETAIL_BOOL);
    if (d) d->u64 = value;
}

static bool kv_str(zorn_json_t *j, const char *k, const char *v)
{
    return zorn_json_key(j, k) && (v ? zorn_json_string(j, v) : zorn_json_null(j));
}

static bool kv_u64(zorn_json_t *j, const char *k, uint64_t v)
{
    return zorn_json_key(j, k) && zorn_json_u64(j, v);
}

static bool kv_bool(zorn_json_t *j, const char *k, bool v)
{
    return zorn_json_key(j, k) && zorn_json_bool(j, v);
}

static bool kv_opt_u64(zorn_json_t *j, const char *k, bool has, uint64_t v)
{
    return zorn_json_key(j, k) && (has ? zorn_json_u64(j, v) : zorn_json_null(j));
}

bool zorn_host_fault_is_timeout(const zorn_host_fault_t *f)
{
    return f->trapped && (f->forced || f->code == ZORN_TRAP_DEADLINE);
}

bool zorn_host_fault_write(zorn_json_t *j, const zorn_host_fault_t *f)
{
    if (!f->present) return zorn_json_null(j);
    bool ok = zorn_json_object_begin(j) && kv_str(j, "kind", f->kind) &&
              kv_str(j, "phase", f->phase);
    if (ok && f->trapped) {
        /* A forced landing stopped a deadline overrun that never reached a safepoint.
         * A signal has no site, nor has the guard's own stack check. */
        ok = kv_str(j, "trap", f->forced ? "TRAP_DEADLINE" : zorn_trap_name(f->code)) &&
             kv_u64(j, "code", f->code) &&
             kv_opt_u64(j, "site", !f->signo && f->site != ZORN_GUARD_DISPATCH_SITE, f->site) &&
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
        ok = zorn_json_key(j, "invariant_index") && zorn_json_null(j) && kv_str(j, "invariant", NULL);
    ok = ok && kv_u64(j, "tick", f->tick) && kv_u64(j, "gen", f->gen) &&
         kv_bool(j, "tainted", f->tainted);
    if (ok && f->validated)
        ok = zorn_json_key(j, "validation") && zorn_json_object_begin(j) &&
             kv_bool(j, "valid", f->valid) &&
             kv_str(j, "reason", f->valid ? NULL : f->validate_reason) && zorn_json_object_end(j);
    return ok && zorn_json_object_end(j);
}

static bool write_details(zorn_json_t *j, const zorn_host_error_t *e)
{
    bool ok = true;
    for (uint32_t i = 0; ok && i < e->detail_count; i++) {
        const zorn_host_detail_t *d = &e->details[i];
        ok = zorn_json_key(j, d->key);
        switch (d->kind) {
        case ZORN_DETAIL_STRING: ok = ok && zorn_json_string(j, d->str); break;
        case ZORN_DETAIL_U64: ok = ok && zorn_json_u64(j, d->u64); break;
        case ZORN_DETAIL_BOOL: ok = ok && zorn_json_bool(j, d->u64 != 0); break;
        case ZORN_DETAIL_NULL: ok = ok && zorn_json_null(j); break;
        }
    }
    if (ok && e->rolled_back >= 0) ok = kv_bool(j, "rolled_back", e->rolled_back != 0);
    if (ok && e->fault.present) ok = zorn_json_key(j, "fault") && zorn_host_fault_write(j, &e->fault);
    return ok;
}

bool zorn_host_error_write(zorn_json_t *j, const zorn_host_error_t *e)
{
    return zorn_json_object_begin(j) && kv_str(j, "code", e->code ? e->code : "E_INTERNAL") &&
           kv_str(j, "message", e->message) && zorn_json_key(j, "details") &&
           zorn_json_object_begin(j) && write_details(j, e) && zorn_json_object_end(j) &&
           zorn_json_object_end(j);
}

void zorn_host_fault_describe(zorn_host_t *host, const zorn_trap_site_t *sites, uint32_t count,
                            const zorn_guard_result_t *r, const char *phase, zorn_host_fault_t *f)
{
    memset(f, 0, sizeof(*f));
    f->present = true;
    f->invariant_index = -1;
    f->phase = phase;
    f->trapped = r->kind != ZORN_GUARD_OK;
    f->kind = r->kind == ZORN_GUARD_SIGNAL ? "signal" : "trap";
    f->code = r->code;
    f->site = r->site;
    f->signo = r->signo;
    f->forced = r->forced;
    f->tainted = r->tainted || r->kind == ZORN_GUARD_SIGNAL;
    /* Site ids index the trap-site table of the code that ran. */
    if (r->kind == ZORN_GUARD_TRAP && sites && r->site < count) {
        const zorn_trap_site_t *s = &sites[r->site];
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

typedef const zorn_cell_descriptor_t *(*cell_describe_fn)(void);
typedef const zorn_unit_descriptor_t *(*unit_describe_fn)(void);
_Static_assert(sizeof(cell_describe_fn) == sizeof(void *), "dlsym result must fit a function pointer");

zorn_host_image_t *zorn_host_image_load(zorn_host_t *host, const char *so_path, const char *symbol,
                                    zorn_host_error_t *err)
{
    bool cell = same(symbol, ZORN_CELL_DESCRIBE_SYMBOL);
    if (!cell && !same(symbol, ZORN_UNIT_DESCRIBE_SYMBOL)) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "unknown descriptor symbol");
        return NULL;
    }
    if (!so_path || !*so_path) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "no shared object path");
        return NULL;
    }
    zorn_host_image_t *img = calloc(1, sizeof(*img));
    size_t cap = strlen(host->gen_dir) + 48;
    char *path = malloc(cap);
    if (!img || !path) {
        free(img);
        free(path);
        zorn_host_error_set(err, "E_OOM", "cannot allocate an image record");
        return NULL;
    }
    int rc;
    do {
        snprintf(path, cap, "%s/gen-%llu.so", host->gen_dir,
                 (unsigned long long)++host->image_counter);
        rc = copy_file(so_path, path);
    } while (rc == EEXIST);
    if (rc) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "cannot copy %s into the generation directory: %s",
                          so_path, strerror(rc));
        zorn_host_error_str(err, "so_path", so_path);
        goto fail;
    }
    img->path = path;
    img->dl = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!img->dl) {
        const char *why = dlerror();
        zorn_host_error_set(err, "E_LOAD_FAILED", "dlopen failed: %s", why ? why : "unknown error");
        zorn_host_error_str(err, "so_path", so_path);
        unlink(path);
        goto fail;
    }
    void *sym = dlsym(img->dl, symbol);
    if (!sym) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "the image does not export %s", symbol);
        zorn_host_error_str(err, "symbol", symbol);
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
        zorn_host_error_set(err, "E_LOAD_FAILED", "%s returned no descriptor", symbol);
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

const void *zorn_host_image_descriptor(const zorn_host_image_t *img) { return img->desc; }
const char *zorn_host_image_path(const zorn_host_image_t *img) { return img->path; }

void zorn_host_image_unload(zorn_host_t *host, zorn_host_image_t *img)
{
    if (!img) return;
    dlclose(img->dl);
    unlink(img->path);
    free(img->path);
    free(img);
    host->images_loaded--;
}

static const zorn_callback_target_t *callback_find(const zorn_cell_descriptor_t *d,
                                                    const char *name, const char *sig)
{
    if (d->descriptor_size < sizeof(*d)) return NULL;
    for (uint32_t i = 0; i < d->callback_count; i++)
        if (!strcmp(d->callbacks[i].name, name) && !strcmp(d->callbacks[i].sig, sig))
            return &d->callbacks[i];
    return NULL;
}

static bool hash_ok(const char *h, bool optional)
{
    if (!h) return optional;
    size_t n = strlen(h);
    return n > 0 && n <= 64;
}

/* initial: the program the host starts with, which may be run-once (no step, DESIGN.md §10.6.1). */
static const char *descriptor_problem(const zorn_cell_descriptor_t *d, bool initial)
{
    if (!d->cell_name || !*d->cell_name) return "missing cell name";
    if (!hash_ok(d->ir_hash, false) || !hash_ok(d->state_type_hash, false) ||
        !hash_ok(d->base_ir_hash, true) || !hash_ok(d->migrate_from_hash, true))
        return "malformed hash";
    if (!d->types || d->state_type >= d->type_count) return "missing state type";
    const zorn_type_desc_t *st = &d->types[d->state_type];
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
    if (d->descriptor_size >= sizeof(*d)) {
        if (d->callback_count && !d->callbacks) return "missing callback table";
        for (uint32_t i = 0; i < d->callback_count; i++) {
            const zorn_callback_target_t *t = &d->callbacks[i];
            if (!t->name || !*t->name || !t->sig || !*t->sig || !t->invoke)
                return "malformed callback target";
            for (uint32_t j = 0; j < i; j++)
                if (!strcmp(t->name, d->callbacks[j].name)) return "duplicate callback target";
        }
    }
    return NULL;
}

static void code_unref(zorn_host_t *host, code_t *c)
{
    if (!c || atomic_fetch_sub(&c->refs, 1) != 1) return;
    zorn_host_image_unload(host, c->image);
    free(c->imports);
    free(c);
}

/* Gate 1 of DESIGN.md §7.3 up to the ABI check, plus descriptor sanity. */
/* Only abi_version and descriptor_size may be read before this check passes. */
static bool abi_gate(const zorn_cell_descriptor_t *d, bool initial, zorn_host_error_t *err)
{
    if (d->abi_version != ZORN_RT_ABI_VERSION ||
        (d->descriptor_size != offsetof(zorn_cell_descriptor_t, callbacks) &&
         d->descriptor_size != sizeof(*d))) {
        zorn_host_error_set(err, "E_ABI_MISMATCH", "descriptor ABI %u (size %u), host ABI %u (size %zu)",
                          d->abi_version, d->descriptor_size, ZORN_RT_ABI_VERSION, sizeof(*d));
        zorn_host_error_u64(err, "abi_version", d->abi_version);
        zorn_host_error_u64(err, "expected_abi_version", ZORN_RT_ABI_VERSION);
        zorn_host_error_u64(err, "descriptor_size", d->descriptor_size);
        zorn_host_error_u64(err, "expected_descriptor_size", sizeof(*d));
        return false;
    }
    const char *problem = descriptor_problem(d, initial);
    if (problem) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "malformed descriptor: %s", problem);
        return false;
    }
    uint32_t index;
    problem = zorn_reflect_types_problem(d->types, d->type_count, &index);
    if (problem) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "malformed descriptor: type %u: %s", index, problem);
        zorn_host_error_u64(err, "type_index", index);
    }
    return problem == NULL;
}

static code_t *code_load(zorn_host_t *host, const char *so_path, bool initial, zorn_host_error_t *err)
{
    zorn_host_image_t *img = zorn_host_image_load(host, so_path, ZORN_CELL_DESCRIBE_SYMBOL, err);
    if (!img) return NULL;
    const zorn_cell_descriptor_t *d = img->desc;
    if (!abi_gate(d, initial, err)) {
        zorn_host_image_unload(host, img);
        return NULL;
    }
    code_t *c = calloc(1, sizeof(*c));
    zorn_fnptr_t *slots = c ? calloc(d->import_count ? d->import_count : 1, sizeof(*slots)) : NULL;
    if (!slots) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the code record");
        free(c);
        zorn_host_image_unload(host, img);
        return NULL;
    }
    c->image = img;
    c->d = d;
    c->imports = slots;
    atomic_init(&c->refs, 1);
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
static bool resolve_into(zorn_host_t *host, const zorn_cell_descriptor_t *d, zorn_fnptr_t *slots,
                         const char *const *grants, uint32_t n, bool allow_run_once, zorn_host_error_t *err)
{
    if (host->cfg.controlled && granted(grants, n, "process")) {
        zorn_host_error_set(err, "E_CAP_NOT_GRANTED", "native child execution is unavailable on a controlled host");
        zorn_host_error_str(err, "cap", "process");
        return false;
    }
    if (host->cfg.controlled && granted(grants, n, "native")) {
        zorn_host_error_set(err, "E_CAP_NOT_GRANTED", "native adapters are unavailable on a controlled host");
        zorn_host_error_str(err, "cap", "native");
        return false;
    }
    zorn_platform_error_t pe = {0};
    if (!zorn_platform_resolve(d->imports, d->import_count, grants, n, allow_run_once, slots, &pe)) {
        zorn_host_error_set(err, pe.code, "import %s: %s", pe.name,
                          strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0
                              ? "its capability is not granted"
                              : "not provided for this execution mode, signature and capability");
        zorn_host_error_str(err, "import", pe.name);
        zorn_host_error_str(err, "sig", pe.actual_sig);
        if (strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0) {
            for (uint32_t i = 0; i < d->import_count; i++)
                if (same(d->imports[i].name, pe.name)) zorn_host_error_str(err, "cap", d->imports[i].cap);
        } else {
            zorn_host_error_str(err, "expected_sig", pe.expected_sig);
        }
        return false;
    }
    for (uint32_t i = 0; i < d->cap_count; i++) {
        if (!granted(grants, n, d->caps[i])) {
            zorn_host_error_set(err, "E_CAP_NOT_GRANTED", "declared capability %s is not granted",
                              d->caps[i]);
            zorn_host_error_str(err, "cap", d->caps[i]);
            return false;
        }
    }
    return true;
}

static bool resolve_imports(zorn_host_t *host, code_t *c, char *const *grants, uint32_t n, zorn_host_error_t *err)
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
    if (strcmp(cap, "native") == 0) return zorn_platform_has_native();
    size_t n;
    const char *const *caps = zorn_platform_caps(&n);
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

ZORN_SERVICE static zorn_domain_t *ctx_domain(zorn_ctx_t *ctx)
{
    return ((zorn_ctx_host_t *)ctx->host)->domain;
}

ZORN_SERVICE static void api_arena_init(zorn_ctx_t *ctx, zorn_arena_t *a, uint32_t size, uint32_t align)
{
    (void)ctx;
    zorn_arena_init_in(a, size, align);
}

ZORN_SERVICE static void api_arena_destroy(zorn_ctx_t *ctx, zorn_arena_t *a)
{
    zorn_arena_destroy_in(ctx_domain(ctx), a);
}

ZORN_SERVICE static zorn_handle_t api_arena_alloc(zorn_ctx_t *ctx, zorn_arena_t *a, const void *elem,
                                              uint32_t size, uint32_t site)
{
    zorn_handle_t h;
    if (!zorn_arena_alloc_in(ctx_domain(ctx), a, elem, size, &h)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
    return h;
}

ZORN_SERVICE static bool api_arena_free(zorn_ctx_t *ctx, zorn_arena_t *a, zorn_handle_t h)
{
    (void)ctx;
    return zorn_arena_free_in(a, h);
}

ZORN_SERVICE static void api_arena_clone_shape(zorn_ctx_t *ctx, const zorn_arena_t *src, zorn_arena_t *dst,
                                             uint32_t size, uint32_t align, uint32_t site)
{
    if (!zorn_arena_clone_shape_in(ctx_domain(ctx), src, dst, size, align))
        zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

ZORN_SERVICE static void api_bytes_grow(zorn_ctx_t *ctx, zorn_bytes_t *b, uint32_t site)
{
    if (!zorn_bytes_grow_in(ctx_domain(ctx), b)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

ZORN_SERVICE static void api_bytes_destroy(zorn_ctx_t *ctx, zorn_bytes_t *b)
{
    zorn_bytes_destroy_in(ctx_domain(ctx), b);
}

ZORN_SERVICE static void api_bytes_clone(zorn_ctx_t *ctx, const zorn_bytes_t *src, zorn_bytes_t *dst,
                                       uint32_t site)
{
    if (!zorn_bytes_clone_in(ctx_domain(ctx), src, dst)) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
}

ZORN_SERVICE static void *api_seq_append(zorn_ctx_t *ctx, zorn_seq_t *s, size_t size, uint32_t site)
{
    void *slot = zorn_seq_append_in(ctx_domain(ctx), s, size);
    if (!slot) zorn_guard_trap(ctx, ZORN_TRAP_OOM, site);
    return slot;
}

ZORN_SERVICE static void api_seq_remove(zorn_ctx_t *ctx, zorn_seq_t *s, size_t i, size_t size,
                                      void *out, uint32_t site)
{
    if (!zorn_seq_remove_in(s, i, size, out)) zorn_guard_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
}

typedef struct callback_call {
    const zorn_callback_target_t *target;
    const void *const *args;
    void *result;
    zorn_host_api_t api;
    size_t quota;
    uint32_t deadline;
    int status;
} callback_call_t;

ZORN_SERVICE static void callback_invoke(zorn_ctx_t *ctx, void *arg)
{
    callback_call_t *call = arg;
    void (*entry)(zorn_ctx_t *, const void *const *, void *) = call->target->invoke;
    entry(ctx, call->args, call->result);
}

static void *callback_thread(void *arg)
{
    callback_call_t *call = arg;
    zorn_ctx_host_t base = {0};
    zorn_ctx_t ctx = {.api = &call->api, .host = &base};
    atomic_init(&ctx.poll, 0);
    base.domain = zorn_domain_create(call->quota);
    if (!base.domain) return NULL;
    zorn_guard_t *guard = zorn_guard_create(&ctx, 0);
    if (guard) {
        zorn_guard_result_t result;
        zorn_guard_run(guard, callback_invoke, call, call->deadline, &result);
        call->status = result.kind == ZORN_GUARD_OK ? 0 : 1;
        zorn_guard_destroy(guard);
    }
    zorn_domain_destroy(base.domain);
    return NULL;
}

static int callback_bind(void *user, const char *name, const char *sig, void **out)
{
    callback_bridge_t *bridge = user;
    if (!name || !sig || !out) return 1;
    pthread_mutex_lock(&bridge->lock);
    if (!bridge->binding || !bridge->published ||
        !callback_find(bridge->published->d, name, sig)) {
        pthread_mutex_unlock(&bridge->lock);
        return 1;
    }
    callback_token_t *token = calloc(1, sizeof(*token));
    if (token) {
        token->name = strdup(name);
        token->sig = strdup(sig);
    }
    if (!token || !token->name || !token->sig) {
        if (token) { free(token->name); free(token->sig); free(token); }
        pthread_mutex_unlock(&bridge->lock);
        return 1;
    }
    token->bridge = bridge;
    token->next = bridge->tokens;
    bridge->tokens = token;
    *out = token;
    pthread_mutex_unlock(&bridge->lock);
    return 0;
}

static int callback_call(void *opaque, const void *const *args, void *result)
{
    if (!opaque) return 1;
    callback_token_t *token = opaque;
    callback_bridge_t *bridge = token->bridge;
    pthread_mutex_lock(&bridge->lock);
    zorn_host_t *host = bridge->host;
    code_t *code = bridge->published;
    const zorn_callback_target_t *target =
        code ? callback_find(code->d, token->name, token->sig) : NULL;
    if (!host || !target) {
        pthread_mutex_unlock(&bridge->lock);
        return 1;
    }
    atomic_fetch_add(&code->refs, 1);
    bridge->calls++;
    callback_call_t call = {.target = target, .args = args, .result = result,
                            .api = host->api, .quota = host->cfg.mem_limit,
                            .deadline = host->cfg.step_deadline_ms, .status = 1};
    pthread_mutex_unlock(&bridge->lock);
    if (zorn_host_run_cell_thread(0, callback_thread, &call, NULL)) call.status = 1;
    pthread_mutex_lock(&bridge->lock);
    code_unref(host, code);
    if (!--bridge->calls) pthread_cond_broadcast(&bridge->idle);
    pthread_mutex_unlock(&bridge->lock);
    return call.status;
}

static bool callback_compatible(zorn_host_t *host, const code_t *code, zorn_host_error_t *err)
{
    callback_bridge_t *bridge = host->callbacks;
    if (!bridge) return true;
    pthread_mutex_lock(&bridge->lock);
    for (callback_token_t *t = bridge->tokens; t; t = t->next) {
        if (!callback_find(code->d, t->name, t->sig)) {
            zorn_host_error_set(err, "E_CALLBACK_MISMATCH",
                                "bound callback %s is missing or has a different signature", t->name);
            zorn_host_error_str(err, "callback", t->name);
            zorn_host_error_str(err, "signature", t->sig);
            pthread_mutex_unlock(&bridge->lock);
            return false;
        }
    }
    pthread_mutex_unlock(&bridge->lock);
    return true;
}

static void callback_publish(zorn_host_t *host, code_t *code)
{
    callback_bridge_t *bridge = host->callbacks;
    if (!bridge) return;
    pthread_mutex_lock(&bridge->lock);
    if (!bridge->host) {
        pthread_mutex_unlock(&bridge->lock);
        return;
    }
    atomic_fetch_add(&code->refs, 1);
    code_t *old = bridge->published;
    bridge->published = code;
    code_unref(host, old);
    pthread_mutex_unlock(&bridge->lock);
}

static void callback_shutdown(zorn_host_t *host)
{
    callback_bridge_t *bridge = host->callbacks;
    if (!bridge) return;
    pthread_mutex_lock(&bridge->lock);
    bridge->host = NULL;
    bridge->binding = false;
    code_t *old = bridge->published;
    bridge->published = NULL;
    code_unref(host, old);
    while (bridge->calls) pthread_cond_wait(&bridge->idle, &bridge->lock);
    pthread_mutex_unlock(&bridge->lock);
}

static bool callback_start(zorn_host_t *host, zorn_host_error_t *err)
{
    bool present = false;
    zorn_platform_init_callbacks(NULL, &present);
    if (!present || host->cfg.controlled) return true;
    if (atomic_exchange(&callback_adapter_claimed, true)) {
        zorn_host_error_set(err, "E_CALLBACK_BIND", "native callback adapter already belongs to a host");
        return false;
    }
    callback_bridge_t *bridge = calloc(1, sizeof(*bridge));
    if (!bridge) {
        atomic_store(&callback_adapter_claimed, false);
        zorn_host_error_set(err, "E_OOM", "cannot allocate callback dispatch");
        return false;
    }
    if (pthread_mutex_init(&bridge->lock, NULL)) {
        atomic_store(&callback_adapter_claimed, false);
        free(bridge);
        zorn_host_error_set(err, "E_OOM", "cannot initialize callback dispatch");
        return false;
    }
    if (pthread_cond_init(&bridge->idle, NULL)) {
        atomic_store(&callback_adapter_claimed, false);
        pthread_mutex_destroy(&bridge->lock);
        free(bridge);
        zorn_host_error_set(err, "E_OOM", "cannot initialize callback dispatch");
        return false;
    }
    bridge->host = host;
    bridge->binding = true;
    bridge->api = (zorn_callback_host_t){ZORN_CALLBACK_ABI_VERSION, sizeof(bridge->api),
                                         bridge, callback_bind, callback_call};
    host->callbacks = bridge;
    callback_publish(host, host->active.code);
    int status = zorn_platform_init_callbacks(&bridge->api, &present);
    pthread_mutex_lock(&bridge->lock);
    bridge->binding = false;
    pthread_mutex_unlock(&bridge->lock);
    if (status) {
        zorn_host_error_set(err, "E_CALLBACK_BIND", "native adapter could not bind its callbacks");
        return false;
    }
    return true;
}

void zorn_host_run_guarded(zorn_host_t *host, zorn_domain_t *domain, const zorn_fnptr_t *imports,
                         zorn_guard_fn fn, void *arg, uint32_t deadline_ms, zorn_guard_result_t *out)
{
    host->hctx.base.domain = domain;
    host->ctx.imports = imports;
    atomic_store(&host->step_started, now_ns());
    zorn_guard_run(host->guard, fn, arg, deadline_ms, out);
    /* Every outcome delivers the activation's log lines before the caller acts on it (§8.5). */
    zorn_platform_log_flush();
    atomic_store(&host->step_started, 0);
    host->hctx.base.domain = NULL;
    host->ctx.imports = NULL;
    if (out->kind == ZORN_GUARD_SIGNAL || out->tainted) host->tainted = true;
}

typedef struct call {
    const zorn_cell_descriptor_t *d;
    void *state;
    const void *input; /* invariants and migration read this state */
    double dt;
    int32_t violated;
} call_t;

/* One dispatch entry per descriptor function, with no switch: the qualified
 * native closure (runtime/qualification/check.py) bounds each entry's frame up
 * to its indirect call into the cell, and a jump table would hide that edge. */
ZORN_SERVICE static void call_init(zorn_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->init(ctx, c->state);
}

ZORN_SERVICE static void call_step(zorn_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->step(ctx, c->state, c->dt);
}

ZORN_SERVICE static void call_inv(zorn_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->violated = c->d->check_invariants(ctx, c->input);
}

ZORN_SERVICE static void call_migrate(zorn_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->migrate(ctx, c->input, c->state);
}

ZORN_SERVICE static void call_destroy(zorn_ctx_t *ctx, void *arg)
{
    call_t *c = arg;
    c->d->destroy(ctx, c->state);
}

static void invoke(zorn_host_t *host, const code_t *code, zorn_domain_t *domain, zorn_guard_fn entry,
                   call_t *c, uint32_t deadline_ms, zorn_guard_result_t *r)
{
    c->d = code->d;
    zorn_host_run_guarded(host, domain, code->imports, entry, c, deadline_ms, r);
}

/* ==== State instances ======================================================= */

static void inst_free(inst_t *i)
{
    if (i->domain) zorn_domain_destroy(i->domain);
    *i = (inst_t){0};
}

static bool inst_new(zorn_host_t *host, const zorn_cell_descriptor_t *d, inst_t *out)
{
    const zorn_type_desc_t *t = &d->types[d->state_type];
    *out = (inst_t){0};
    out->domain = zorn_domain_create(host->cfg.mem_limit);
    if (!out->domain) return false;
    out->state = zorn_domain_alloc(out->domain, t->size, t->align);
    if (!out->state) {
        inst_free(out);
        return false;
    }
    return true;
}

static bool inst_clone(zorn_host_t *host, const zorn_cell_descriptor_t *d, const inst_t *src, inst_t *dst)
{
    if (!inst_new(host, d, dst)) return false;
    if (!zorn_reflect_clone(d->types, d->state_type, src->state, dst->state, dst->domain)) {
        inst_free(dst);
        return false;
    }
    dst->tick = src->tick;
    return true;
}

typedef struct keep {
    zorn_domain_t *domain;
    bool check_owner;
} keep_t;

static bool keep_arena(const zorn_arena_t *a, uint32_t elem, void *user)
{
    (void)elem;
    const keep_t *k = user;
    zorn_domain_keep_block(k->domain, a->slots, k->check_owner);
    zorn_domain_keep_block(k->domain, a->gens, k->check_owner);
    return true;
}

static bool keep_bytes(const zorn_bytes_t *b, void *user)
{
    const keep_t *k = user;
    zorn_domain_keep_block(k->domain, b->data, k->check_owner);
    return true;
}

/* After a trapped invocation on a kept state: free the blocks that only the
 * abandoned call's locals referenced (DESIGN.md §7.7). */
static void reclaim(const zorn_cell_descriptor_t *d, const void *state, zorn_domain_t *domain,
                    bool check_owner)
{
    keep_t k = {domain, check_owner};
    zorn_domain_keep_block(domain, state, false);
    zorn_reflect_walk_owned(d->types, d->state_type, state, keep_arena, keep_bytes, &k);
    zorn_domain_release_unkept(domain);
}

/* Validation after a tier-2 event, then reclamation when the structure is sound. */
static void after_trap(zorn_host_t *host, const zorn_cell_descriptor_t *d, const void *state,
                       zorn_domain_t *domain, const zorn_guard_result_t *r, zorn_host_fault_t *f)
{
    bool sound = true;
    if (r->kind == ZORN_GUARD_SIGNAL) {
        const char *why = NULL;
        host->tainted = true;
        f->validated = true;
        f->valid = sound = zorn_reflect_validate(d->types, d->state_type, state, &why);
        if (!sound && state == host->live.state) host->live.invalid = true;
        copy_text(f->validate_reason, sizeof(f->validate_reason), why);
    }
    if (sound && domain) reclaim(d, state, domain, host->tainted);
}

bool zorn_host_check_invariants(zorn_host_t *host, const zorn_cell_descriptor_t *d,
                              const zorn_fnptr_t *imports, const void *state, zorn_domain_t *domain,
                              uint32_t deadline_ms, zorn_host_fault_t *f)
{
    if (!d) {
        d = host->active.code->d;
        imports = host->active.code->imports;
    }
    call_t c = {.d = d, .input = state};
    zorn_guard_result_t r;
    zorn_host_run_guarded(host, domain, imports, call_inv, &c, deadline_ms, &r);
    uint32_t active_invariant = host->ctx.reserved;
    host->ctx.reserved = 0;
    if (r.kind == ZORN_GUARD_OK && c.violated < 0) return true;
    int32_t index;
    if (r.kind != ZORN_GUARD_OK) {
        zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "invariant", f);
        after_trap(host, d, state, domain, &r, f);
        index = -1;
        if (active_invariant && active_invariant <= d->invariant_count &&
            active_invariant - 1 <= INT32_MAX)
            index = (int32_t)(active_invariant - 1);
        else if (!active_invariant && r.kind == ZORN_GUARD_TRAP && d->invariant_count == 1)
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

static void emit(zorn_host_t *host, const zorn_host_event_t *ev)
{
    for (uint32_t i = 0; i < host->cfg.observer_count; i++)
        if (host->cfg.observers[i].on_event)
            host->cfg.observers[i].on_event(host->cfg.observers[i].user, host, ev);
}

static void set_status(zorn_host_t *host, int status)
{
    if (host->status == status) return;
    host->status = status;
    zorn_host_event_t ev = {.kind = ZORN_HOST_EV_STATUS, .status = status, .gen = host->active.gen,
                          .fault = status == ZORN_HOST_PARKED ? &host->last_fault : NULL};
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

static bool history_reserve(zorn_host_t *host, const zorn_host_history_entry_t *e, hist_slot_t *s)
{
    *s = (hist_slot_t){.note = dup_or_null(e->note), .source = dup_or_null(e->source),
                       .grant = dup_or_null(e->grant)};
    if ((e->note && !s->note) || (e->source && !s->source) || (e->grant && !s->grant))
        goto fail;
    if (host->hist_len + host->hist_reserved == host->hist_cap) {
        size_t cap = host->hist_cap ? 2 * host->hist_cap : 32;
        zorn_host_history_entry_t *h = realloc(host->hist, cap * sizeof(*h));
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

static void history_release(zorn_host_t *host, hist_slot_t *s)
{
    if (!s->held) return;
    free(s->note);
    free(s->source);
    free(s->grant);
    host->hist_reserved--;
    *s = (hist_slot_t){0};
}

/* Appends e into a reserved slot; allocates nothing and cannot fail. */
static size_t history_commit(zorn_host_t *host, const zorn_host_history_entry_t *e, hist_slot_t *s,
                             bool notify)
{
    zorn_host_history_entry_t n = *e;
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
        zorn_host_event_t ev = {.kind = ZORN_HOST_EV_HISTORY, .entry = &host->hist[index], .gen = n.gen};
        emit(host, &ev);
    }
    return index;
}

static size_t history_push(zorn_host_t *host, const zorn_host_history_entry_t *e, bool notify)
{
    hist_slot_t s;
    if (!history_reserve(host, e, &s)) return SIZE_MAX;
    return history_commit(host, e, &s, notify);
}

uint64_t zorn_host_history_append(zorn_host_t *host, const zorn_host_history_entry_t *e)
{
    size_t i = history_push(host, e, true);
    return i == SIZE_MAX ? 0 : host->hist[i].seq;
}


void zorn_host_stop_service(zorn_host_t *host)
{
    callback_shutdown(host);
    host->stopped = true;
    atomic_store(&host->exit_status, ZORN_HOST_EXIT_FAULT);
    atomic_store(&host->exit_requested, true);
}

bool zorn_host_history_prepare_exec(zorn_host_t *host, zorn_host_history_entry_t *e,
                                  zorn_json_t *record, zorn_host_error_t *err)
{
    const zorn_host_store_t *s = &host->cfg.store;
    if (!s->prepare_exec) return true;
    e->timestamp_ms = wall_ms();
    return s->prepare_exec(s->user, host, e, record, err);
}

zorn_host_store_outcome_t zorn_host_history_publish(zorn_host_t *host, const zorn_host_history_entry_t *e,
                                                const zorn_json_t *record, zorn_host_error_t *err)
{
    uint64_t next_seq = host->next_seq;
    size_t i = history_push(host, e, false);
    if (i == SIZE_MAX) {
        zorn_host_error_set(err, "E_OOM", "cannot record the entry in history");
        return ZORN_HOST_STORE_VETO;
    }
    zorn_host_event_t ev = {.kind = ZORN_HOST_EV_HISTORY, .entry = &host->hist[i], .gen = host->hist[i].gen,
                          .publish = err, .journal_record = zorn_json_data(record) ? record : NULL};
    for (uint32_t k = 0; k < host->cfg.observer_count && !err->code && !host->stopped; k++)
        if (host->cfg.observers[k].on_event)
            host->cfg.observers[k].on_event(host->cfg.observers[k].user, host, &ev);
    if (host->stopped) {
        if (!err->code)
            zorn_host_error_set(err, "E_STORE_WRITE", "whether the record is durable is unknown; service stopped");
        zorn_host_error_bool(err, "indeterminate", true);
        return ZORN_HOST_STORE_INDETERMINATE;
    }
    if (!err->code) return ZORN_HOST_STORE_COMMITTED;
    /* Not published: the entry never happened (it is the last one; observers do not append). */
    zorn_host_history_entry_t *n = &host->hist[i];
    free(n->note);
    free(n->source);
    free(n->grant);
    host->hist_len = i;
    host->next_seq = next_seq;
    return ZORN_HOST_STORE_VETO;
}

const zorn_host_history_entry_t *zorn_host_history(const zorn_host_t *host, size_t *count)
{
    *count = host->hist_len;
    return host->hist;
}

static void entry_init(zorn_host_t *host, zorn_host_history_entry_t *e, const char *kind,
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

const char *zorn_host_transition_name(zorn_host_transition_t t)
{
    switch (t) {
    case ZORN_HOST_TR_START: return "start";
    case ZORN_HOST_TR_PATCH: return "patch";
    case ZORN_HOST_TR_ROLLBACK_CODE: return "rollback-code";
    case ZORN_HOST_TR_ROLLBACK_SNAPSHOT: return "rollback-snapshot";
    }
    return "unknown";
}

static void gen_release(zorn_host_t *host, gen_rec_t *g)
{
    inst_free(&g->snap);
    code_unref(host, g->code);
    *g = (gen_rec_t){0};
}

static void ring_push(zorn_host_t *host, gen_rec_t rec, bool notify)
{
    if (host->ring_len == ZORN_HOST_RING) {
        gen_release(host, &host->ring[0]);
        memmove(host->ring, host->ring + 1, (ZORN_HOST_RING - 1) * sizeof(host->ring[0]));
        host->ring_len--;
    }
    host->ring[host->ring_len++] = rec;
    if (rec.entry < host->hist_len) {
        zorn_host_history_entry_t *e = &host->hist[rec.entry];
        e->status = "superseded";
        if (!notify) return;
        zorn_host_event_t ev = {.kind = ZORN_HOST_EV_HISTORY, .entry = e, .gen = rec.gen};
        emit(host, &ev);
    }
}

/* --snapshots N counts retained snapshots, newest first; a generation without one is a gap that
 * evicts nothing (DESIGN.md §7.6, A41). */
static void apply_snapshot_budget(zorn_host_t *host)
{
    uint32_t kept = 0;
    for (uint32_t i = host->ring_len; i-- > 0;) {
        if (!host->ring[i].snap.state) continue;
        if (kept < host->cfg.snapshots) kept++;
        else inst_free(&host->ring[i].snap);
    }
}

static void request_exit(zorn_host_t *host, int status)
{
    bool expected = false;
    if (atomic_load(&host->exit_requested)) return;
    atomic_store(&host->exit_status, status);
    atomic_compare_exchange_strong(&host->exit_requested, &expected, true);
}

typedef struct trial {
    zorn_host_transition_t tr;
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

static void trial_free(zorn_host_t *host, trial_t *t)
{
    inst_free(&t->cand);
    inst_free(&t->snap);
    code_unref(host, t->code);
    grants_free(t->grants, t->grant_count);
    free(t->grant_added);
    memset(t, 0, sizeof(*t));
}

static void record_attempt(zorn_host_t *host, const trial_t *t, const char *status, uint64_t gen,
                           uint64_t seq, const zorn_host_error_t *err, const char *ir_hash)
{
    zorn_host_history_entry_t e;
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
static bool reject(zorn_host_t *host, trial_t *t, zorn_host_error_t *err, const char *ir_hash)
{
    err->rolled_back = 0;
    record_attempt(host, t, "rejected", 0, 0, err, ir_hash);
    trial_free(host, t);
    return false;
}

static void step_timing(zorn_host_t *host, uint64_t elapsed)
{
    host->last_step_ns = elapsed;
    host->total_step_ns += elapsed;
    host->timed_steps++;
    if (elapsed > host->max_step_ns) host->max_step_ns = elapsed;
}

static void run_step(zorn_host_t *host, const code_t *code, inst_t *inst, double dt,
                     uint32_t deadline_ms, zorn_guard_result_t *r)
{
    call_t c = {.state = inst->state, .dt = dt};
    host->prev_step_start = now_ns();
    invoke(host, code, inst->domain, call_step, &c, deadline_ms, r);
    host->last_step_end = now_ns();
    step_timing(host, r->elapsed_ns);
    if (r->kind == ZORN_GUARD_OK) inst->tick++;
}

static double nominal_dt(const zorn_host_t *host)
{
    return (double)host->cfg.tick_ms / 1000.0;
}

typedef enum { VOTE_COMMIT, VOTE_VETO, VOTE_UNCERTAIN } vote_t;

/* All vetoes first, then the single terminal participant (DESIGN.md §7.3 step 6). */
static vote_t decide(zorn_host_t *host, const zorn_host_commit_t *c, zorn_host_error_t *err,
                     uint64_t *publication_start)
{
    for (uint32_t i = 0; i < host->cfg.observer_count; i++) {
        const zorn_host_observer_t *o = &host->cfg.observers[i];
        if (!o->on_commit) continue;
        zorn_host_error_t veto;
        zorn_host_error_init(&veto);
        if (publication_start) *publication_start = now_ns();
        if (!o->on_commit(o->user, host, c, &veto)) {
            zorn_host_error_set(err, veto.code ? veto.code : "E_STORE_WRITE", "%s",
                              veto.message[0] ? veto.message : "commit vetoed by an observer");
            zorn_host_error_bool(err, "vetoed", true);
            return VOTE_VETO;
        }
    }
    if (!host->cfg.store.commit) return VOTE_COMMIT;
    zorn_host_error_t serr;
    zorn_host_error_init(&serr);
    switch (host->cfg.store.commit(host->cfg.store.user, host, c, &serr)) {
    case ZORN_HOST_STORE_COMMITTED: return VOTE_COMMIT;
    case ZORN_HOST_STORE_VETO:
        zorn_host_error_set(err, serr.code ? serr.code : "E_STORE_WRITE", "%s",
                          serr.message[0] ? serr.message : "the store refused the commit");
        return VOTE_VETO;
    case ZORN_HOST_STORE_INDETERMINATE: break;
    }
    zorn_host_error_set(err, "E_STORE_WRITE",
                      "the store could not determine whether the commit is durable; service stopped");
    zorn_host_error_bool(err, "indeterminate", true);
    zorn_host_stop_service(host);
    return VOTE_UNCERTAIN;
}

static bool reserve(zorn_host_t *host, uint64_t gen, zorn_host_error_t *err)
{
    if (!host->cfg.store.reserve_gen) return true;
    if (host->cfg.store.reserve_gen(host->cfg.store.user, host, gen, err)) return true;
    if (!err->code) zorn_host_error_set(err, "E_STORE_WRITE", "the store could not reserve generation %llu",
                                      (unsigned long long)gen);
    return false;
}

static void fill_commit(zorn_host_t *host, const trial_t *t, uint64_t gen, uint64_t seq,
                        const gen_rec_t *parent, const void *state, uint64_t tick, uint32_t ran,
                        zorn_host_commit_t *c)
{
    *c = (zorn_host_commit_t){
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
static bool run_trial(zorn_host_t *host, trial_t *t, zorn_host_error_t *err, uint64_t *old_gen,
                      uint64_t *new_gen)
{
    if (!callback_compatible(host, t->code, err)) return reject(host, t, err, NULL);
    inst_t *run = t->in_place ? &host->live : &t->cand;
    if (!zorn_host_check_invariants(host, t->code->d, t->code->imports, run->state, run->domain,
                                  t->deadline, &err->fault)) {
        err->fault.tick = run->tick; /* the candidate's tick, not the parent's */
        zorn_host_error_set(err, "E_INVARIANT_VIOLATION", "invariant violated by the candidate: %s",
                          err->fault.invariant);
        if (t->in_place && host->live.invalid) {
            if (t->snap.state) {
                inst_free(&host->live);
                host->live = t->snap;
                t->snap = (inst_t){0};
            } else {
                host->last_fault = err->fault;
                set_status(host, ZORN_HOST_PARKED);
            }
        }
        return reject(host, t, err, NULL);
    }
    /* Its history entry is reserved before anything is published or offered to the store. */
    hist_slot_t slot;
    zorn_host_history_entry_t want = {.note = (char *)t->note, .grant = t->grant_added};
    if (!history_reserve(host, &want, &slot)) {
        zorn_host_error_set(err, "E_OOM", "cannot reserve the history entry of the candidate");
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
    zorn_host_event_t ev = {.kind = ZORN_HOST_EV_ACTIVATE, .gen = gen};
    emit(host, &ev);

    zorn_resources_begin(&host->resources);
    uint32_t ran = 0;
    double dt = nominal_dt(host);
    bool trace = t->tr == ZORN_HOST_TR_PATCH && phase_trace_enabled();
    uint64_t initial_tick = trace ? run->tick : 0;
    for (; ran < t->probation; ran++) {
        zorn_guard_result_t r;
        run_step(host, t->code, run, dt, t->deadline, &r);
        if (r.kind != ZORN_GUARD_OK) {
            zorn_host_fault_describe(host, t->code->d->trap_sites, t->code->d->trap_site_count, &r,
                                   "probation", &err->fault);
            /* A distinct candidate (migration or snapshot) has its own tick (§7.5). */
            err->fault.tick = run->tick;
            if (r.kind == ZORN_GUARD_SIGNAL) after_trap(host, t->code->d, run->state, NULL, &r, &err->fault);
            bool timeout = zorn_host_fault_is_timeout(&err->fault);
            zorn_host_error_set(err, timeout ? "E_PROBATION_TIMEOUT" : "E_PROBATION_TRAP",
                              "probation step %u %s", ran + 1, timeout ? "exceeded its deadline" : "trapped");
            ran++;
            goto rollback;
        }
        if (!zorn_host_check_invariants(host, t->code->d, t->code->imports, run->state, run->domain,
                                      t->deadline, &err->fault)) {
            err->fault.phase = "probation";
            err->fault.tick = run->tick;
            zorn_host_error_set(err, "E_INVARIANT_VIOLATION", "invariant violated during probation: %s",
                              err->fault.invariant);
            ran++;
            goto rollback;
        }
    }
    if (trace)
        fprintf(stderr, "ZORN_PHASE {\"phase\":\"probation_complete\",\"time_ns\":%llu,"
                        "\"initial_tick\":%llu,\"completed_tick\":%llu}\n",
                (unsigned long long)now_ns(), (unsigned long long)initial_tick,
                (unsigned long long)run->tick);

    zorn_host_commit_t c;
    fill_commit(host, t, gen, seq, &prev, run->state, run->tick, ran, &c);
    uint64_t publication_start = trace ? now_ns() : 0;
    vote_t vote = decide(host, &c, err, trace ? &publication_start : NULL);
    if (vote == VOTE_VETO) {
        if (trace) phase_trace("publication", publication_start, now_ns(), false,
                               prev.code->ir_hash, t->code->ir_hash);
        goto rollback;
    }
    zorn_resources_finish(&host->resources, true);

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
    if (vote == VOTE_COMMIT) callback_publish(host, t->code);

    zorn_host_history_entry_t e;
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
    if (trace) phase_trace("publication", publication_start, now_ns(), vote == VOTE_COMMIT,
                           prev.code->ir_hash, t->code->ir_hash);
    apply_snapshot_budget(host);
    host->dirty = false;
    t->code = NULL; /* the reference now belongs to the active generation */
    *old_gen = prev.gen;
    *new_gen = gen;
    trial_free(host, t);
    if (vote == VOTE_UNCERTAIN) return false;
    if (host->status == ZORN_HOST_PARKED) set_status(host, ZORN_HOST_RUNNING);
    return true;

rollback:
    zorn_resources_finish(&host->resources, false);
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
    uint64_t base_generation, frame_guard_nonce;
    uint32_t probation, deadline;
    const char **grant;
    uint32_t grant_n;
} patch_req_t;

/* The old state is read-only; the new one is built in a fresh domain (DESIGN.md §4.9). */
static bool run_migrate(zorn_host_t *host, const zorn_cell_descriptor_t *d, const zorn_fnptr_t *imports,
                        const void *old_state, uint32_t deadline_ms, inst_t *out, zorn_host_error_t *err)
{
    if (!inst_new(host, d, out)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the candidate state");
        return false;
    }
    call_t c = {.d = d, .state = out->state, .input = old_state};
    zorn_guard_result_t r;
    zorn_host_run_guarded(host, out->domain, imports, call_migrate, &c, deadline_ms, &r);
    if (r.kind == ZORN_GUARD_OK) return true;
    zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "migrate", &err->fault);
    after_trap(host, d, out->state, NULL, &r, &err->fault);
    bool timeout = zorn_host_fault_is_timeout(&err->fault);
    zorn_host_error_set(err, timeout ? "E_MIGRATION_TIMEOUT" : "E_MIGRATION_TRAP",
                      "migration %s", timeout ? "exceeded its deadline" : "trapped");
    inst_free(out);
    return false;
}

static bool migrate_candidate(zorn_host_t *host, trial_t *t, zorn_host_error_t *err)
{
    if (!run_migrate(host, t->code->d, t->code->imports, host->live.state, t->deadline, &t->cand, err))
        return false;
    t->cand.tick = host->live.tick;
    t->migrated = true;
    return true;
}

static bool lineage_check(zorn_host_t *host, const zorn_cell_descriptor_t *d, const char *want_ir,
                          const char *request_base, const char *active_ir, const char *active_state,
                          zorn_host_error_t *err);

bool zorn_host_cell_gates(zorn_host_t *host, const zorn_host_image_t *image, const zorn_host_lineage_t *lineage,
                        zorn_fnptr_t *slots, zorn_host_error_t *err)
{
    const zorn_cell_descriptor_t *d = image->desc;
    return abi_gate(d, false, err) &&
           lineage_check(host, d, lineage->ir_hash, lineage->base_ir_hash, lineage->base_ir_hash,
                         lineage->state_type_hash, err) &&
           resolve_into(host, d, slots, lineage->grants, lineage->grant_count, false, err);
}

bool zorn_host_migrate(zorn_host_t *host, const zorn_cell_descriptor_t *desc, const zorn_fnptr_t *imports,
                     const void *old_state, uint32_t deadline_ms, void **state_out,
                     zorn_domain_t **domain_out, zorn_host_error_t *err)
{
    inst_t out;
    if (!desc->migrate) {
        zorn_host_error_set(err, "E_STATE_HASH_MISMATCH", "the artifact has no migration");
        return false;
    }
    if (!run_migrate(host, desc, imports, old_state, deadline_ms, &out, err)) return false;
    *state_out = out.state;
    *domain_out = out.domain;
    return true;
}

/* Gates 1-2 of DESIGN.md §7.3 after the ABI check. active_ir NULL: a root artifact. */
static bool lineage_check(zorn_host_t *host, const zorn_cell_descriptor_t *d, const char *want_ir,
                          const char *request_base, const char *active_ir, const char *active_state,
                          zorn_host_error_t *err)
{
    if (strcmp(d->cell_name, host->cell_name) != 0) {
        zorn_host_error_set(err, "E_CELL_MISMATCH", "bundle is for cell %s, this host runs %s",
                          d->cell_name, host->cell_name);
        zorn_host_error_str(err, "expected", host->cell_name);
        zorn_host_error_str(err, "actual", d->cell_name);
        return false;
    }
    if (!same(d->ir_hash, want_ir)) {
        zorn_host_error_set(err, "E_BUNDLE_MISMATCH", "the loaded image is not the submitted program");
        zorn_host_error_str(err, "expected", want_ir);
        zorn_host_error_str(err, "loaded", d->ir_hash);
        return false;
    }
    if (!active_ir) return true;
    if (!same(request_base, active_ir) || !same(d->base_ir_hash, active_ir)) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the patch was not built against the running program");
        zorn_host_error_str(err, "active_ir_hash", active_ir);
        zorn_host_error_str(err, "request_base_ir_hash", request_base);
        zorn_host_error_str(err, "bundle_base_ir_hash", d->base_ir_hash);
        return false;
    }
    const char *why = NULL;
    if (!d->migrate && d->migrate_from_hash) why = "migration source hash without a migration hook";
    else if (d->migrate && !same(d->migrate_from_hash, active_state))
        why = "the migration does not start from the running state type";
    else if (!d->migrate && !same(d->state_type_hash, active_state))
        why = "the state type changed without a migration";
    if (why) {
        zorn_host_error_set(err, "E_STATE_HASH_MISMATCH", "%s", why);
        zorn_host_error_str(err, "active_state_type_hash", active_state);
        zorn_host_error_str(err, "state_type_hash", d->state_type_hash);
        zorn_host_error_str(err, "migrate_from_hash", d->migrate_from_hash);
        return false;
    }
    return true;
}

static bool do_patch(zorn_host_t *host, const patch_req_t *p, zorn_host_error_t *err,
                     uint64_t *old_gen, uint64_t *new_gen, bool *migrated)
{
    trial_t t = {.tr = ZORN_HOST_TR_PATCH, .kind = "patch", .note = p->note,
                 .probation = p->probation, .deadline = p->deadline};
    if (!grants_union(host->grants, host->grant_count, p->grant, p->grant_n, &t.grants, &t.grant_count)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the grant set");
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
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the running generation differs from the request's base");
        zorn_host_error_u64(err, "active_generation", host->active.gen);
        zorn_host_error_u64(err, "request_generation", p->base_generation);
        return reject(host, &t, err, p->ir_hash);
    }
    t.code = code_load(host, p->so_path, false, err);
    if (!t.code) return reject(host, &t, err, p->ir_hash);
    if (!lineage_check(host, t.code->d, p->ir_hash, p->base_ir_hash, host->active.code->ir_hash,
                       host->active.code->state_hash, err) ||
        !resolve_imports(host, t.code, t.grants, t.grant_count, err) ||
        !callback_compatible(host, t.code, err))
        return reject(host, &t, err, p->ir_hash);
    if (!t.code->d->migrate && !p->snapshot_full && p->probation > 0) {
        zorn_host_error_set(err, "E_BAD_REQUEST",
                            "a code-only patch with snapshot none requires probation_ticks 0");
        return reject(host, &t, err, NULL);
    }
    if (!zorn_host_frame_gate(host, p->frame_guard_nonce, err))
        return reject(host, &t, err, NULL);
    if (t.code->d->migrate) {
        t.in_place = false;
        bool trace = phase_trace_enabled();
        uint64_t start = trace ? now_ns() : 0;
        bool ok = migrate_candidate(host, &t, err);
        if (trace) phase_trace("migration", start, now_ns(), ok,
                               host->active.code->ir_hash, t.code->ir_hash);
        if (!ok) return reject(host, &t, err, NULL);
    } else {
        t.in_place = true;
        if (p->snapshot_full) {
            bool trace = phase_trace_enabled();
            uint64_t start = trace ? now_ns() : 0;
            bool ok = inst_clone(host, host->active.code->d, &host->live, &t.snap);
            if (trace) phase_trace("snapshot_clone", start, now_ns(), ok,
                                   host->active.code->ir_hash, t.code->ir_hash);
            if (!ok) {
                zorn_host_error_set(err, "E_OOM", "cannot clone the live state");
                return reject(host, &t, err, NULL);
            }
        }
    }
    *migrated = t.migrated;
    return run_trial(host, &t, err, old_gen, new_gen);
}

bool zorn_host_patch(zorn_host_t *host, const zorn_host_patch_args_t *a, zorn_host_error_t *err,
                   uint64_t *old_gen, uint64_t *new_gen, bool *migrated)
{
    if (host->stopped || host->shutdown_done) {
        zorn_host_error_set(err, "E_SHUTTING_DOWN", "the host is shutting down");
        return false;
    }
    if (host->live.invalid) {
        zorn_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return false;
    }
    for (uint32_t i = 0; i < a->grant_count; i++) {
        if (!known_cap(a->grant[i])) {
            zorn_host_error_set(err, "E_BAD_REQUEST", "unknown capability in grant");
            zorn_host_error_str(err, "cap", a->grant[i]);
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

/* ==== Retained staging (DESIGN.md §7.3) ===================================== */

static bool grants_copy(char *const *src, uint32_t n, char ***out, uint32_t *nout)
{
    char **g = calloc(n ? n : 1, sizeof(*g));
    if (!g) return false;
    for (uint32_t i = 0; i < n; i++) {
        if (!(g[i] = strdup(src[i]))) {
            grants_free(g, n);
            return false;
        }
    }
    *out = g;
    *nout = n;
    return true;
}

static bool grants_equal(char *const *a, uint32_t na, char *const *b, uint32_t nb)
{
    if (na != nb) return false;
    for (uint32_t i = 0; i < na; i++)
        if (strcmp(a[i], b[i]) != 0) return false;
    return true;
}

static void digest_hex(const void *data, size_t len, char out[65])
{
    zorn_sha256_t s;
    unsigned char d[32];
    zorn_sha256_init(&s);
    zorn_sha256_update(&s, data, len);
    zorn_sha256_final(&s, d);
    zorn_sha256_hex(d, out);
}

static void state_digest_hex(const zorn_cell_descriptor_t *d, const void *state, char out[65])
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page = {0};
    zorn_reflect_options_t opts = ZORN_REFLECT_UNPAGED;
    out[0] = '\0';
    if (zorn_reflect_write(d->types, d->state_type, state, &opts, &j, &page) &&
        !page.truncated && zorn_json_data(&j))
        digest_hex(zorn_json_data(&j), zorn_json_size(&j), out);
    zorn_json_destroy(&j);
}

static retained_t *candidate_find(zorn_host_t *host, const char *id)
{
    if (!id) return NULL;
    for (uint32_t i = 0; i < ZORN_HOST_CANDIDATES_MAX; i++)
        if (host->cands[i].used && strcmp(host->cands[i].id, id) == 0) return &host->cands[i];
    return NULL;
}

static void candidate_release(zorn_host_t *host, retained_t *c)
{
    free(c->output);
    inst_free(&c->inst);
    code_unref(host, c->code);
    grants_free(c->grants, c->grant_count);
    grants_free(c->base_grants, c->base_grant_count);
    free(c->grant_added);
    memset(c, 0, sizeof(*c));
}

static bool candidate_id_valid(const char *id)
{
    size_t n = 0;
    for (const char *p = id; *p; p++, n++) {
        char ch = *p;
        if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') ||
              ch == '_' || ch == '-'))
            return false;
    }
    return n > 0 && n < ZORN_HOST_CANDIDATE_ID_MAX;
}

static void trial_begin(zorn_host_t *host, uint64_t epoch, const char *const *batch,
                        const uint64_t *lens, uint32_t count, trial_output_t *output)
{
    host->trial_batch = batch;
    host->trial_batch_len = lens;
    host->trial_batch_count = count;
    host->trial_batch_next = 0;
    host->trial_epoch = epoch;
    host->trial_out = output;
    atomic_store_explicit(&host->trial_active, true, memory_order_release);
}

static void trial_end(zorn_host_t *host)
{
    atomic_store_explicit(&host->trial_active, false, memory_order_release);
    host->trial_batch = NULL;
    host->trial_out = NULL;
    host->trial_batch_len = NULL;
    host->trial_batch_count = host->trial_batch_next = 0;
    host->trial_epoch = 0;
}

static void trial_output_digest(const trial_output_t *output, bool binary, char out[65])
{
    zorn_sha256_t s;
    unsigned char d[32];
    zorn_sha256_init(&s);
    if (binary) {
        /* Commit to boundaries as well as payloads, independent of host byte order. */
        size_t off = 0;
        for (uint32_t i = 0; i < output->count; i++) {
            uint32_t len = output->lengths[i];
            unsigned char le[4];
            for (unsigned k = 0; k < 4; k++) le[k] = (unsigned char)(len >> (8 * k));
            zorn_sha256_update(&s, le, sizeof le);
            zorn_sha256_update(&s, output->data + off, len);
            off += len;
        }
    } else {
        uint64_t n = output->len;
        zorn_sha256_update(&s, &n, sizeof n);
        zorn_sha256_update(&s, output->data, output->len);
    }
    zorn_sha256_final(&s, d);
    zorn_sha256_hex(d, out);
}

/* Runs bounded replay steps on a private instance. Returns false with err set
 * and the host's active generation untouched. */
static bool replay(zorn_host_t *host, code_t *code, inst_t *inst, uint32_t ticks, uint64_t epoch,
                   const char *const *batch, const uint64_t *lens, uint32_t count,
                   zorn_host_error_t *err, trial_output_t **captured)
{
    uint32_t ran = 0;
    double dt = nominal_dt(host);
    trial_output_t *output = calloc(1, sizeof(*output));
    if (!output) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate trial capture");
        return false;
    }
    trial_begin(host, epoch, batch, lens, count, output);
    while (ran < ticks) {
        zorn_guard_result_t r;
        /* Keep trial work out of the active generation's timing statistics. */
        call_t call = {.state = inst->state, .dt = dt};
        invoke(host, code, inst->domain, call_step, &call, host->cfg.step_deadline_ms, &r);
        if (r.kind != ZORN_GUARD_OK) {
            zorn_host_fault_describe(host, code->d->trap_sites, code->d->trap_site_count, &r,
                                     "trial", &err->fault);
            err->fault.tick = inst->tick;
            if (r.kind == ZORN_GUARD_SIGNAL) {
                /* A candidate's signal is not evidence against the live generation. */
                bool tainted = host->tainted;
                after_trap(host, code->d, inst->state, inst->domain, &r, &err->fault);
                host->tainted = tainted;
            }
            bool timeout = zorn_host_fault_is_timeout(&err->fault);
            zorn_host_error_set(err, timeout ? "E_TRIAL_TIMEOUT" : "E_TRIAL_TRAP",
                                "trial step %u %s", ran + 1,
                                timeout ? "exceeded its deadline" : "trapped");
            goto failed;
        }
        inst->tick++;
        ran++;
        if (!zorn_host_check_invariants(host, code->d, code->imports, inst->state, inst->domain,
                                        host->cfg.step_deadline_ms, &err->fault)) {
            err->fault.phase = "trial";
            err->fault.tick = inst->tick;
            zorn_host_error_set(err, "E_INVARIANT_VIOLATION",
                                "invariant violated by the candidate during its trial: %s",
                                err->fault.invariant);
            goto failed;
        }
        if (output->overflow) {
            zorn_host_error_set(err, "E_CATCH_UP_EXCEEDED", "trial packet or capture exceeds the byte or count budget");
            goto failed;
        }
    }
    if (host->trial_batch_next < host->trial_batch_count) {
        zorn_host_error_set(err, "E_CATCH_UP_EXCEEDED",
                            "the replay batches exceed the bounded step budget");
        zorn_host_error_u64(err, "batches_read", host->trial_batch_next);
        zorn_host_error_u64(err, "steps_run", ran);
        goto failed;
    }
    trial_end(host);
    *captured = output;
    return true;
failed:
    trial_end(host);
    free(output);
    return false;
}

static bool batch_budget(const char *const *batch, const uint64_t *lens, uint32_t count,
                         uint64_t *bytes, zorn_host_error_t *err)
{
    uint64_t total = 0;
    if (!count) return true;
    if (!batch || !lens) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "replay batches need one length per payload");
        return false;
    }
    if (count > ZORN_HOST_TRIAL_BATCHES_MAX) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "too many replay batches");
        zorn_host_error_u64(err, "limit", ZORN_HOST_TRIAL_BATCHES_MAX);
        return false;
    }
    for (uint32_t i = 0; i < count; i++) {
        if (lens[i] > ZORN_HOST_TRIAL_BYTES_MAX || total > ZORN_HOST_TRIAL_BYTES_MAX - lens[i]) {
            zorn_host_error_set(err, "E_CATCH_UP_EXCEEDED", "replay payloads exceed the bounded byte budget");
            zorn_host_error_u64(err, "limit", ZORN_HOST_TRIAL_BYTES_MAX);
            return false;
        }
        total += lens[i];
    }
    *bytes = total;
    return true;
}

static void trial_result(const retained_t *c, zorn_host_trial_result_t *result)
{
    if (result) {
        memset(result, 0, sizeof(*result));
        copy_text(result->candidate_id, sizeof(result->candidate_id), c->id);
        result->trial_id = c->trial_id;
        result->ran_ticks = c->ran_ticks;
        result->tick = c->inst.tick;
        result->cursor = c->cursor;
        result->epoch = c->epoch;
        result->submissions = c->output->count;
        result->invariants = true;
        copy_text(result->state_type_hash, sizeof(result->state_type_hash), c->code->state_hash);
        copy_text(result->state_digest, sizeof(result->state_digest), c->state_digest);
        copy_text(result->output_digest, sizeof(result->output_digest), c->output_digest);
    }
}

bool zorn_host_stage(zorn_host_t *host, const zorn_host_stage_args_t *a,
                     zorn_host_trial_result_t *result, zorn_host_error_t *err)
{
    if (host->stopped || host->shutdown_done) {
        zorn_host_error_set(err, "E_SHUTTING_DOWN", "the host is shutting down");
        return false;
    }
    if (host->live.invalid) {
        zorn_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return false;
    }
    if (!a->so_path || !a->ir_hash || !a->base_ir_hash) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "stage needs so_path, ir_hash and base_ir_hash");
        return false;
    }
    uint64_t bytes = 0;
    if (!batch_budget(a->trial_batch, a->trial_batch_len, a->trial_batch_count, &bytes, err)) return false;
    uint32_t ticks = a->trial_ticks;
    if (ticks > ZORN_HOST_TRIAL_TICKS_MAX) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "trial_ticks exceeds the bounded replay");
        zorn_host_error_u64(err, "limit", ZORN_HOST_TRIAL_TICKS_MAX);
        return false;
    }
    for (uint32_t i = 0; i < a->grant_count; i++) {
        if (!known_cap(a->grant[i])) {
            zorn_host_error_set(err, "E_BAD_REQUEST", "unknown capability in grant");
            zorn_host_error_str(err, "cap", a->grant[i]);
            return false;
        }
    }
    if (a->base_generation != host->active.gen) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the running generation differs from the request's base");
        zorn_host_error_u64(err, "active_generation", host->active.gen);
        zorn_host_error_u64(err, "request_generation", a->base_generation);
        return false;
    }
    retained_t *c = NULL;
    for (uint32_t i = 0; i < ZORN_HOST_CANDIDATES_MAX && !c; i++)
        if (!host->cands[i].used) c = &host->cands[i];
    if (!c) {
        zorn_host_error_set(err, "E_CANDIDATE_LIMIT", "no free candidate slot; abort a retained candidate");
        zorn_host_error_u64(err, "limit", ZORN_HOST_CANDIDATES_MAX);
        return false;
    }
    if (a->candidate_id && *a->candidate_id) {
        if (!candidate_id_valid(a->candidate_id)) {
            zorn_host_error_set(err, "E_BAD_REQUEST", "candidate_id must be 1-39 [A-Za-z0-9_-] characters");
            return false;
        }
        if (candidate_find(host, a->candidate_id)) {
            zorn_host_error_set(err, "E_IDEMPOTENCY_CONFLICT", "a candidate with this ID is already retained");
            zorn_host_error_str(err, "candidate_id", a->candidate_id);
            return false;
        }
    }
    memset(c, 0, sizeof(*c));
    snprintf(c->id, sizeof(c->id), "%s", a->candidate_id && *a->candidate_id ? a->candidate_id : "");
    if (!c->id[0]) {
        snprintf(c->id, sizeof(c->id), "cand_%llu", (unsigned long long)host->next_candidate++);
        while (candidate_find(host, c->id))
            snprintf(c->id, sizeof(c->id), "cand_%llu", (unsigned long long)host->next_candidate++);
    }
    snprintf(c->note, sizeof(c->note), "%s", a->note ? a->note : "");
    c->base_gen = host->active.gen;
    c->base_commit = a->base_commit;
    c->cursor = a->cursor;
    c->epoch = a->epoch;
    c->pin_tick = host->live.tick;
    copy_text(c->base_ir, sizeof(c->base_ir), host->active.code->ir_hash);
    if (!grants_union(host->grants, host->grant_count, (const char **)a->grant, a->grant_count,
                      &c->grants, &c->grant_count) ||
        !grants_copy(host->grants, host->grant_count, &c->base_grants, &c->base_grant_count)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        candidate_release(host, c);
        return false;
    }
    if (c->grant_count > host->grant_count) {
        size_t len = 1;
        for (uint32_t i = host->grant_count; i < c->grant_count; i++) len += strlen(c->grants[i]) + 1;
        if ((c->grant_added = calloc(1, len)))
            for (uint32_t i = host->grant_count; i < c->grant_count; i++) {
                if (i > host->grant_count) strcat(c->grant_added, ",");
                strcat(c->grant_added, c->grants[i]);
            }
    }
    c->code = code_load(host, a->so_path, false, err);
    if (!c->code) {
        candidate_release(host, c);
        return false;
    }
    if (!lineage_check(host, c->code->d, a->ir_hash, a->base_ir_hash, host->active.code->ir_hash,
                       host->active.code->state_hash, err) ||
        !resolve_imports(host, c->code, c->grants, c->grant_count, err) ||
        !callback_compatible(host, c->code, err)) {
        candidate_release(host, c);
        return false;
    }
    /* Only the desktop provider has a private replay seam. A log, child
     * process or native call would otherwise escape even a rejected pass. */
    if (a->binary) {
        for (uint32_t i = 0; i < c->code->d->import_count; i++) {
            const char *cap = c->code->d->imports[i].cap;
            if (cap && *cap && !same(cap, "desktop")) {
                zorn_host_error_set(err, "E_BAD_REQUEST", "the import has no private replay provider");
                zorn_host_error_str(err, "cap", cap);
                candidate_release(host, c);
                return false;
            }
        }
    }
    if (c->code->d->migrate) {
        if (!run_migrate(host, c->code->d, c->code->imports, host->live.state, a->deadline_ms,
                         &c->inst, err)) {
            candidate_release(host, c);
            return false;
        }
        c->inst.tick = host->live.tick;
        c->migrated = true;
    } else if (!inst_clone(host, host->active.code->d, &host->live, &c->inst)) {
        zorn_host_error_set(err, "E_OOM", "cannot clone the live state");
        candidate_release(host, c);
        return false;
    }
    if (!zorn_host_check_invariants(host, c->code->d, c->code->imports, c->inst.state, c->inst.domain,
                                    a->deadline_ms, &err->fault)) {
        zorn_host_error_set(err, "E_INVARIANT_VIOLATION",
                            "invariant violated by the migrated candidate: %s", err->fault.invariant);
        candidate_release(host, c);
        return false;
    }
    if (!replay(host, c->code, &c->inst, ticks, a->epoch, a->trial_batch, a->trial_batch_len,
                a->trial_batch_count, err, &c->output)) {
        candidate_release(host, c);
        return false;
    }
    c->ran_ticks = ticks;
    c->replay_count = a->trial_batch_count;
    c->replay_bytes = bytes;
    if (a->binary) c->trial_id = ++host->next_trial;
    trial_output_digest(c->output, a->binary, c->output_digest);
    state_digest_hex(c->code->d, c->inst.state, c->state_digest);
    c->used = true;
    trial_result(c, result);
    return true;
}

/* Commits a retained candidate: the reserve/activation/veto/publication tail of
 * run_trial without a new probation pass. Ownership of code, instance and grants
 * passes to the host on success. */
static bool commit_retained(zorn_host_t *host, trial_t *t, bool binary, zorn_host_error_t *err,
                            uint64_t *old_gen, uint64_t *new_gen)
{
    inst_t *run = &t->cand;
    if (!callback_compatible(host, t->code, err)) return false;
    if (!zorn_host_check_invariants(host, t->code->d, t->code->imports, run->state, run->domain,
                                    t->deadline, &err->fault)) {
        zorn_host_error_set(err, "E_INVARIANT_VIOLATION", "invariant violated by the candidate: %s",
                            err->fault.invariant);
        return false;
    }
    hist_slot_t slot;
    zorn_host_history_entry_t want = {.note = (char *)t->note, .grant = t->grant_added};
    if (!history_reserve(host, &want, &slot)) {
        zorn_host_error_set(err, "E_OOM", "cannot reserve the history entry of the candidate");
        return false;
    }
    uint64_t gen = host->next_gen++;
    if (!reserve(host, gen, err)) {
        history_release(host, &slot);
        return false;
    }
    uint64_t seq = host->next_seq++;
    gen_rec_t prev = host->active;
    host->active = (gen_rec_t){.gen = gen, .seq = seq, .code = t->code};
    zorn_host_event_t ev = {.kind = ZORN_HOST_EV_ACTIVATE, .gen = gen};
    emit(host, &ev);
    zorn_resources_begin(&host->resources);
    zorn_host_commit_t c;
    fill_commit(host, t, gen, seq, &prev, run->state, run->tick, t->probation, &c);
    vote_t vote = decide(host, &c, err, NULL);
    if (vote == VOTE_VETO) {
        zorn_resources_finish(&host->resources, false);
        history_release(host, &slot);
        host->active = prev;
        err->rolled_back = 0;
        return false;
    }
    zorn_resources_finish(&host->resources, true);
    grants_free(host->grants, host->grant_count);
    host->grants = t->grants;
    host->grant_count = t->grant_count;
    t->grants = NULL;
    t->grant_count = 0;
    prev.snap = host->live;
    host->live = t->cand;
    t->cand = (inst_t){0};
    if (prev.snap.invalid) inst_free(&prev.snap);
    if (vote == VOTE_COMMIT) callback_publish(host, t->code);
    zorn_host_history_entry_t e;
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
    e.probation_ticks = t->probation;
    e.migrated = t->migrated;
    bool notify = vote == VOTE_COMMIT;
    ring_push(host, prev, notify);
    host->active.entry = history_commit(host, &e, &slot, notify);
    apply_snapshot_budget(host);
    host->dirty = false;
    *old_gen = prev.gen;
    *new_gen = gen;
    if (vote == VOTE_UNCERTAIN) return false;
    /* A binary operator must confirm its external scene before live dispatch. */
    if (host->status == ZORN_HOST_PARKED)
        set_status(host, binary ? ZORN_HOST_PAUSED : ZORN_HOST_RUNNING);
    return true;
}

static receipt_rec_t *receipt_find(zorn_host_t *host, const char *key)
{
    if (!key || !*key) return NULL;
    for (uint32_t i = 0; i < ZORN_HOST_RECEIPTS_MAX; i++)
        if (host->receipts[i].used && strcmp(host->receipts[i].key, key) == 0) return &host->receipts[i];
    return NULL;
}

static void receipt_store(zorn_host_t *host, const char *key, const char *base_ir, const zorn_host_receipt_t *r)
{
    receipt_rec_t *rec = &host->receipts[host->receipt_next % ZORN_HOST_RECEIPTS_MAX];
    host->receipt_next++;
    memset(rec, 0, sizeof(*rec));
    rec->used = true;
    snprintf(rec->key, sizeof(rec->key), "%s", key);
    copy_text(rec->base_ir, sizeof(rec->base_ir), base_ir);
    rec->receipt = *r;
}

static retained_t *checked_candidate(zorn_host_t *host, const zorn_host_publish_args_t *a,
                                      zorn_host_error_t *err)
{
    retained_t *c = candidate_find(host, a->candidate_id);
    if (!c) {
        zorn_host_error_set(err, "E_CANDIDATE_UNKNOWN", "no retained candidate with this ID");
        zorn_host_error_str(err, "candidate_id", a->candidate_id);
        return NULL;
    }
    if (a->base_commit != c->base_commit) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the requested base commit differs from the staged candidate");
        zorn_host_error_u64(err, "base_commit", a->base_commit);
        zorn_host_error_u64(err, "staged_base_commit", c->base_commit);
        return NULL;
    }
    if (!same(a->base_ir_hash, c->base_ir)) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the requested base IR differs from the staged candidate");
        zorn_host_error_str(err, "base_ir_hash", a->base_ir_hash);
        zorn_host_error_str(err, "staged_base_ir_hash", c->base_ir);
        return NULL;
    }
    if (host->active.gen != c->base_gen || !same(host->active.code->ir_hash, c->base_ir)) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the active generation changed after the candidate was staged");
        zorn_host_error_u64(err, "active_generation", host->active.gen);
        zorn_host_error_u64(err, "staged_generation", c->base_gen);
        zorn_host_error_str(err, "active_ir_hash", host->active.code->ir_hash);
        return NULL;
    }
    if (!grants_equal(host->grants, host->grant_count, c->base_grants, c->base_grant_count)) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the grant set changed after the candidate was staged");
        return NULL;
    }
    if (a->cursor != c->cursor) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the requested cursor differs from the pinned candidate");
        zorn_host_error_u64(err, "cursor", a->cursor);
        zorn_host_error_u64(err, "pinned_cursor", c->cursor);
        return NULL;
    }
    if (a->epoch != c->epoch) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the requested epoch differs from the pinned candidate");
        zorn_host_error_u64(err, "epoch", a->epoch);
        zorn_host_error_u64(err, "pinned_epoch", c->epoch);
        return NULL;
    }
    if (a->trial_id != c->trial_id) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the private trial has changed");
        return NULL;
    }
    return c;
}

/* Replay on another clone. A short read, failed invariant or trap must
 * leave the previous private state and its matching capture together. */
static bool catch_up(zorn_host_t *host, retained_t *c, const zorn_host_publish_args_t *a,
                     uint64_t to_cursor, zorn_host_error_t *err)
{
    uint64_t bytes = 0;
    if (!batch_budget(a->catch_up_batch, a->catch_up_batch_len, a->catch_up_batch_count, &bytes, err))
        return false;
    if (to_cursor < c->cursor || (to_cursor != c->cursor && !a->catch_up_batch_count)) {
        zorn_host_error_set(err, "E_PATCH_STALE_BASE", "the cursor must be monotonic and an advance requires replay");
        return false;
    }
    uint32_t ticks = a->catch_up_ticks;
    uint64_t behind = host->live.tick > c->inst.tick ? host->live.tick - c->inst.tick : 0;
    if (c->trial_id) {
        if (!ticks || ticks < behind || ticks > ZORN_HOST_CATCHUP_TICKS_MAX - c->catch_up_ticks ||
            bytes > ZORN_HOST_TRIAL_BYTES_MAX - c->replay_bytes ||
            a->catch_up_batch_count > ZORN_HOST_TRIAL_BATCHES_MAX - c->replay_count) {
            zorn_host_error_set(err, "E_CATCH_UP_EXCEEDED", "catch-up exceeds the candidate budget or leaves ticks behind");
            zorn_host_error_u64(err, "behind_ticks", behind);
            return false;
        }
    } else {
        /* Legacy publish uses catch_up_ticks as a ceiling on tick lag. */
        if (!behind && !a->catch_up_batch_count) return true;
        if (behind > ZORN_HOST_CATCHUP_TICKS_MAX || (ticks && behind > ticks)) {
            zorn_host_error_set(err, "E_CATCH_UP_EXCEEDED", "the active generation exceeded the catch-up budget");
            zorn_host_error_u64(err, "behind_ticks", behind);
            return false;
        }
        ticks = (uint32_t)behind;
    }
    inst_t next = {0};
    if (!inst_clone(host, c->code->d, &c->inst, &next)) {
        zorn_host_error_set(err, "E_OOM", "cannot clone the retained state");
        return false;
    }
    trial_output_t *output = NULL;
    if (!replay(host, c->code, &next, ticks, c->epoch, a->catch_up_batch, a->catch_up_batch_len,
                a->catch_up_batch_count, err, &output)) {
        inst_free(&next);
        return false;
    }
    inst_free(&c->inst);
    c->inst = next;
    if (c->trial_id) {
        free(c->output);
        c->output = output;
        c->ran_ticks += ticks;
        c->catch_up_ticks += ticks;
        c->replay_count += a->catch_up_batch_count;
        c->replay_bytes += bytes;
        c->cursor = to_cursor;
        c->pin_tick = host->live.tick;
        c->trial_id = ++host->next_trial;
        trial_output_digest(output, true, c->output_digest);
    } else {
        free(output);
    }
    state_digest_hex(c->code->d, c->inst.state, c->state_digest);
    return true;
}

bool zorn_host_publish(zorn_host_t *host, const zorn_host_publish_args_t *a,
                       zorn_host_receipt_t *receipt, zorn_host_error_t *err)
{
    if (host->stopped || host->shutdown_done) {
        zorn_host_error_set(err, "E_SHUTTING_DOWN", "the host is shutting down");
        return false;
    }
    if (!a->candidate_id) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "publish needs candidate_id");
        return false;
    }
    if (host->live.invalid) {
        zorn_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return false;
    }
    if (a->idempotency_key && strlen(a->idempotency_key) >= sizeof(host->receipts[0].key)) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "idempotency_key is too long");
        zorn_host_error_u64(err, "limit", sizeof(host->receipts[0].key) - 1);
        return false;
    }
    const char *key = a->idempotency_key && *a->idempotency_key ? a->idempotency_key : a->candidate_id;
    receipt_rec_t *done = receipt_find(host, key);
    if (!done && a->idempotency_key && *a->idempotency_key) {
        /* A different key for an already published candidate replays its receipt only when the
         * candidate ID is the key's owner; otherwise the caller named another candidate. */
        done = receipt_find(host, a->candidate_id);
    }
    if (done) {
        if (!same(done->receipt.candidate_id, a->candidate_id) || done->receipt.trial_id != a->trial_id ||
            (a->trial_id && (!same(done->base_ir, a->base_ir_hash) ||
                             done->receipt.cursor != a->cursor || done->receipt.epoch != a->epoch ||
                             done->receipt.base_commit != a->base_commit))) {
            zorn_host_error_set(err, "E_IDEMPOTENCY_CONFLICT", "the idempotency key belongs to another candidate");
            zorn_host_error_str(err, "candidate_id", a->candidate_id);
            zorn_host_error_str(err, "stored_candidate", done->receipt.candidate_id);
            return false;
        }
        if (receipt) {
            *receipt = done->receipt;
            receipt->replayed = true;
        }
        return true;
    }
    retained_t *c = checked_candidate(host, a, err);
    if (!c) return false;
    if (c->trial_id) {
        if (a->catch_up_batch_count || a->catch_up_ticks) {
            zorn_host_error_set(err, "E_BAD_REQUEST", "use catch_up before publishing a binary trial");
            return false;
        }
        if (host->live.tick != c->pin_tick) {
            zorn_host_error_set(err, "E_PATCH_STALE_BASE", "live tick advanced since the last private replay");
            return false;
        }
    } else if (!catch_up(host, c, a, c->cursor, err)) {
        return false;
    }
    trial_t t = {.tr = ZORN_HOST_TR_PATCH, .kind = "patch", .note = c->note, .code = c->code,
                 .cand = c->inst, .probation = c->ran_ticks, .deadline = a->deadline_ms,
                 .grants = c->grants, .grant_count = c->grant_count, .grant_added = c->grant_added,
                 .migrated = c->migrated};
    /* Ownership moved into t; the slot no longer owns it. */
    c->code = NULL;
    c->inst = (inst_t){0};
    c->grants = NULL;
    c->grant_count = 0;
    c->grant_added = NULL;
    char id[ZORN_HOST_CANDIDATE_ID_MAX];
    snprintf(id, sizeof(id), "%s", c->id);
    char ir[65], state_hash[65], output[65], state_digest[65];
    copy_text(ir, sizeof(ir), t.code->ir_hash);
    copy_text(state_hash, sizeof(state_hash), t.code->state_hash);
    copy_text(output, sizeof(output), c->output_digest);
    copy_text(state_digest, sizeof(state_digest), c->state_digest);
    uint64_t base_commit = c->base_commit, cursor = c->cursor, epoch = c->epoch, ran_ticks = c->ran_ticks;
    uint64_t trial_id = c->trial_id;
    uint64_t old_gen = 0, new_gen = 0;
    bool ok = commit_retained(host, &t, trial_id != 0, err, &old_gen, &new_gen);
    candidate_release(host, c);
    free(t.grant_added);
    if (!ok) {
        /* The candidate is consumed: its state/code/grants either became active or were freed. */
        inst_free(&t.cand);
        if (t.code && host->active.code != t.code) code_unref(host, t.code);
        grants_free(t.grants, t.grant_count);
        memset(&t, 0, sizeof(t));
        return false;
    }
    zorn_host_receipt_t r;
    memset(&r, 0, sizeof(r));
    snprintf(r.candidate_id, sizeof(r.candidate_id), "%s", id);
    copy_text(r.ir_hash, sizeof(r.ir_hash), ir);
    copy_text(r.state_type_hash, sizeof(r.state_type_hash), state_hash);
    copy_text(r.trial_digest, sizeof(r.trial_digest), output[0] ? output : state_digest);
    r.old_gen = old_gen;
    r.new_gen = new_gen;
    r.commit_id = new_gen ? host->active.seq : 0;
    r.generation = new_gen;
    r.base_commit = base_commit;
    r.cursor = cursor;
    r.epoch = epoch;
    r.ran_ticks = ran_ticks;
    r.trial_id = trial_id;
    r.replayed = false;
    receipt_store(host, key, a->base_ir_hash, &r);
    if (receipt) *receipt = r;
    return true;
}

bool zorn_host_abort(zorn_host_t *host, const char *candidate_id, zorn_host_error_t *err)
{
    retained_t *c = candidate_find(host, candidate_id);
    if (!c) {
        zorn_host_error_set(err, "E_CANDIDATE_UNKNOWN", "no retained candidate with this ID");
        zorn_host_error_str(err, "candidate_id", candidate_id);
        return false;
    }
    zorn_host_error_t why;
    zorn_host_error_init(&why);
    zorn_host_error_set(&why, "E_ABORTED", "the operator aborted the retained candidate");
    trial_t t = {.tr = ZORN_HOST_TR_PATCH, .kind = "patch", .note = c->note, .code = c->code,
                 .grant_added = c->grant_added, .probation = c->ran_ticks, .migrated = c->migrated};
    record_attempt(host, &t, "rejected", 0, 0, &why, c->code ? c->code->ir_hash : NULL);
    candidate_release(host, c);
    return true;
}

static gen_rec_t *ring_find(zorn_host_t *host, uint64_t gen)
{
    for (uint32_t i = 0; i < host->ring_len; i++)
        if (host->ring[i].gen == gen) return &host->ring[i];
    return NULL;
}

static gen_rec_t *default_target(zorn_host_t *host)
{
    for (uint32_t i = host->ring_len; i-- > 0;)
        if (strcmp(host->ring[i].code->ir_hash, host->active.code->ir_hash) != 0) return &host->ring[i];
    return NULL;
}

static bool start_rollback(zorn_host_t *host, trial_t *t, gen_rec_t *target, bool snapshot,
                           zorn_host_error_t *err)
{
    t->tr = snapshot ? ZORN_HOST_TR_ROLLBACK_SNAPSHOT : ZORN_HOST_TR_ROLLBACK_CODE;
    t->kind = "rollback";
    t->mode = snapshot ? "snapshot" : "code";
    t->target_gen = target->gen;
    t->target_seq = target->seq;
    if (!snapshot && strcmp(target->code->state_hash, host->active.code->state_hash) != 0) {
        zorn_host_error_set(err, "E_ROLLBACK_NEEDS_MIGRATION",
                          "generation %llu has a different state type; write a forward patch with a "
                          "migration or use snapshot mode", (unsigned long long)target->gen);
        zorn_host_error_u64(err, "generation", target->gen);
        return false;
    }
    if (snapshot && !target->snap.state) {
        zorn_host_error_set(err, "E_ROLLBACK_UNAVAILABLE", "the snapshot of generation %llu is not retained",
                          (unsigned long long)target->gen);
        zorn_host_error_u64(err, "generation", target->gen);
        return false;
    }
    if (!grants_union(host->grants, host->grant_count, NULL, 0, &t->grants, &t->grant_count)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        return false;
    }
    t->code = target->code;
    atomic_fetch_add(&t->code->refs, 1);
    if (snapshot) {
        if (!inst_clone(host, t->code->d, &target->snap, &t->cand)) {
            zorn_host_error_set(err, "E_OOM", "cannot restore the snapshot");
            trial_free(host, t);
            return false;
        }
        t->has_discarded = true;
        t->discarded = host->live.tick > target->snap.tick ? host->live.tick - target->snap.tick : 0;
    } else {
        t->in_place = true;
        if (!inst_clone(host, host->active.code->d, &host->live, &t->snap)) {
            zorn_host_error_set(err, "E_OOM", "cannot clone the live state");
            trial_free(host, t);
            return false;
        }
    }
    return true;
}

/* On-fault policy restore: snapshot rollback to the newest retained snapshot. */
static bool restore_on_fault(zorn_host_t *host)
{
    gen_rec_t *target = NULL;
    for (uint32_t i = host->ring_len; i-- > 0 && !target;)
        if (host->ring[i].snap.state) target = &host->ring[i];
    if (target) {
        trial_t t = {.note = "on-fault restore", .deadline = host->cfg.step_deadline_ms,
                     .drop_parent_state = true};
        zorn_host_error_t err;
        zorn_host_error_init(&err);
        uint64_t old_gen, new_gen;
        if (start_rollback(host, &t, target, true, &err) &&
            run_trial(host, &t, &err, &old_gen, &new_gen))
            return true;
        if (host->stopped) return false;
    }
    return host->cfg.store.fault_restore && host->cfg.store.fault_restore(host->cfg.store.user, host);
}

/* ==== Ticking and faults (DESIGN.md §7.2, §7.5) ============================== */

static void park(zorn_host_t *host)
{
    set_status(host, ZORN_HOST_PARKED);
}

/* A fault outside probation; the tick method always parks. */
static void steady_fault(zorn_host_t *host, const zorn_host_fault_t *f, bool debug)
{
    host->last_fault = *f;
    if (debug || host->cfg.on_fault == ZORN_ON_FAULT_PARK) {
        park(host);
    } else if (host->cfg.on_fault == ZORN_ON_FAULT_EXIT) {
        park(host);
        request_exit(host, ZORN_HOST_EXIT_FAULT);
    } else if (!restore_on_fault(host) && !host->stopped) {
        park(host);
    }
}

void zorn_host_after_unit_trap(zorn_host_t *host, const zorn_guard_result_t *r,
                             bool restores_state, zorn_host_fault_t *f)
{
    after_trap(host, host->active.code->d, host->live.state, NULL, r, f);
    if (!restores_state && host->live.invalid) {
        host->last_fault = *f;
        park(host);
    }
}

static double scheduled_dt(zorn_host_t *host)
{
    double nominal = nominal_dt(host);
    if (host->cfg.dt_mode != ZORN_DT_MEASURED) return nominal;
    if (!host->scheduled_step_started) {
        host->scheduled_step_started = true;
        return nominal;
    }
    double dt = (double)(now_ns() - host->prev_step_start) / (double)NS_PER_SEC;
    return dt < 0 ? 0 : dt > 10 * nominal ? 10 * nominal : dt;
}

static bool do_step(zorn_host_t *host, bool debug, zorn_host_fault_t *f, zorn_host_error_t *checkpoint_error)
{
    const code_t *code = host->active.code;
    if (!code->d->step) return false; /* a run-once program never ticks */
    double dt = debug ? nominal_dt(host) : scheduled_dt(host);
    zorn_guard_result_t r;
    zorn_capture_begin(code->d, host->live.state, &host->resources, &host->capture);
    run_step(host, code, &host->live, dt, host->cfg.step_deadline_ms, &r);
    host->dirty = true;
    if (r.kind != ZORN_GUARD_OK) {
        zorn_capture_end(false, 0, NULL);
        zorn_host_fault_describe(host, code->d->trap_sites, code->d->trap_site_count, &r, "step", f);
        after_trap(host, code->d, host->live.state, host->live.domain, &r, f);
        steady_fault(host, f, debug);
        return false;
    }
    uint32_t every = host->cfg.check_invariants;
    if (every && ++host->since_check >= every) {
        host->since_check = 0;
        if (!zorn_host_check_invariants(host, NULL, NULL, host->live.state, host->live.domain,
                                      host->cfg.step_deadline_ms, f)) {
            zorn_capture_end(false, 0, NULL);
            f->phase = "step";
            steady_fault(host, f, debug);
            return false;
        }
    }
    zorn_capture_end(true, host->active.gen, code->ir_hash);
    if (host->cfg.max_ticks && host->live.tick >= host->cfg.max_ticks) request_exit(host, 0);
    if (host->cfg.store.after_step)
        host->cfg.store.after_step(host->cfg.store.user, host, checkpoint_error);
    return true;
}

void zorn_host_tick(zorn_host_t *host)
{
    if (host->stopped || host->shutdown_done || atomic_load(&host->exit_requested)) return;
    if (host->status != ZORN_HOST_RUNNING || host->live.invalid) return;
    zorn_host_fault_t f;
    do_step(host, false, &f, NULL);
}

bool zorn_host_finalize(zorn_host_t *host, zorn_host_error_t *err)
{
    if (host->stopped || host->shutdown_done) return true;
    if (host->live.state && !host->live.invalid && host->cfg.store.before_destroy &&
        !host->cfg.store.before_destroy(host->cfg.store.user, host, err)) {
        if (!host->stopped && host->status == ZORN_HOST_RUNNING) set_status(host, ZORN_HOST_PAUSED);
        return false;
    }
    host->shutdown_done = true;
    if (!host->live.state || host->live.invalid) {
        callback_shutdown(host);
        return true;
    }
    const zorn_cell_descriptor_t *d = host->active.code->d;
    if (host->status == ZORN_HOST_PARKED || !d->destroy) {
        callback_shutdown(host);
        return true;
    }
    call_t c = {.state = host->live.state};
    zorn_guard_result_t r;
    invoke(host, host->active.code, host->live.domain, call_destroy, &c, host->cfg.step_deadline_ms, &r);
    if (r.kind != ZORN_GUARD_OK)
        zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "destroy", &host->last_fault);
    callback_shutdown(host);
    return true;
}

/* ==== Replies and parameters ================================================ */

static bool write_id(zorn_host_reply_t *r)
{
    zorn_json_t *j = &r->json;
    int64_t i;
    uint64_t u;
    size_t len;
    const char *s;
    if ((s = zorn_json_get_string(r->doc, r->id, &len))) return zorn_json_string_n(j, s, len);
    if (zorn_json_get_i64(r->id, &i)) return zorn_json_i64(j, i);
    if (zorn_json_get_u64(r->id, &u)) return zorn_json_u64(j, u);
    return zorn_json_null(j);
}

static void reply_reset(zorn_host_reply_t *r)
{
    zorn_json_destroy(&r->json);
    r->open = 0;
}

static bool envelope(zorn_host_reply_t *r, bool ok)
{
    zorn_json_t *j = &r->json;
    return zorn_json_object_begin(j) && kv_u64(j, "v", r->wire ? r->wire : 1) && zorn_json_key(j, "id") && write_id(r) &&
           kv_bool(j, "ok", ok);
}

zorn_json_t *zorn_host_reply_result(zorn_host_reply_t *r)
{
    if (r->open) reply_reset(r);
    (void)(envelope(r, true) && zorn_json_key(&r->json, "result") && zorn_json_object_begin(&r->json));
    r->open = 1;
    r->error = false;
    return &r->json;
}

zorn_json_t *zorn_host_reply_error(zorn_host_reply_t *r, const char *code, const char *message)
{
    if (r->open) reply_reset(r);
    zorn_json_t *j = &r->json;
    (void)(envelope(r, false) && zorn_json_key(j, "error") && zorn_json_object_begin(j) &&
           kv_str(j, "code", code) && kv_str(j, "message", message ? message : "") &&
           zorn_json_key(j, "details") && zorn_json_object_begin(j));
    r->open = 1;
    r->error = true;
    return j;
}

void zorn_host_reply_host_error(zorn_host_reply_t *r, const zorn_host_error_t *e)
{
    zorn_json_t *j = zorn_host_reply_error(r, e->code ? e->code : "E_INTERNAL", e->message);
    write_details(j, e);
}

static void reply_finish(zorn_host_reply_t *r)
{
    if (r->open == 0) zorn_host_reply_error(r, "E_INTERNAL", "the method produced no reply");
    if (r->open == 1) {
        zorn_json_t *j = &r->json;
        (void)(zorn_json_object_end(j) && zorn_json_object_end(j) && (!r->error || zorn_json_object_end(j)));
        r->open = 2;
    }
    if (!zorn_json_data(&r->json)) {
        reply_reset(r);
        zorn_host_reply_error(r, "E_OOM", "cannot build the reply");
        (void)(zorn_json_object_end(&r->json) && zorn_json_object_end(&r->json) &&
               zorn_json_object_end(&r->json));
        r->open = 2;
    }
}

static const zorn_json_value_t *param(const zorn_host_req_t *req, const char *key)
{
    const zorn_json_value_t *v = req->params ? zorn_json_get(req->doc, req->params, key) : NULL;
    return zorn_json_kind(v) == ZORN_JSON_NULL ? NULL : v;
}

static bool bad_param(zorn_host_reply_t *reply, const char *key, const char *expected)
{
    char msg[160];
    snprintf(msg, sizeof(msg), "parameter %s must be %s", key, expected);
    zorn_json_t *j = zorn_host_reply_error(reply, "E_BAD_REQUEST", msg);
    (void)(kv_str(j, "param", key) && kv_str(j, "expected", expected));
    return false;
}

bool zorn_host_param_u64(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                       uint64_t fallback, uint64_t *out)
{
    const zorn_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    return zorn_json_get_u64(v, out) || bad_param(reply, key, "a non-negative integer");
}

bool zorn_host_check_base_generation(const zorn_host_t *host, const zorn_host_req_t *req,
                                   zorn_host_reply_t *reply, const char *code)
{
    const zorn_json_value_t *v = param(req, "base_generation");
    if (!v) return true;
    uint64_t want;
    if (!zorn_json_get_u64(v, &want)) return bad_param(reply, "base_generation", "a non-negative integer");
    if (want == host->active.gen) return true;
    zorn_json_t *j = zorn_host_reply_error(reply, code, "the running generation differs from the request's base");
    (void)(kv_u64(j, "active_generation", host->active.gen) && kv_u64(j, "request_generation", want));
    return false;
}

bool zorn_host_guard_nonce(const zorn_host_req_t *req, zorn_host_reply_t *reply, bool allowed, uint64_t *nonce)
{
    *nonce = 0;
    const zorn_json_value_t *found = NULL;
    for (const zorn_json_value_t *v = zorn_json_first(req->params); v; v = zorn_json_next(req->params, v)) {
        size_t len;
        const char *key = zorn_json_get_key(req->doc, v, &len);
        if (len == sizeof("frame_guard_nonce") - 1 && !memcmp(key, "frame_guard_nonce", len)) {
            if (found) return bad_param(reply, "frame_guard_nonce", "a single positive integer");
            found = v;
        }
    }
    if (!found) return true;
    if (!allowed || req->wire != 1 || !zorn_json_is_integer_literal(found) ||
        !zorn_json_get_u64(found, nonce) || !*nonce)
        return bad_param(reply, "frame_guard_nonce", "a positive integer on standalone exec or patch");
    return true;
}

static void m_observation_watermark(zorn_host_t *host, const zorn_host_req_t *req,
                                    zorn_host_reply_t *reply, void *user)
{
    (void)user;
    if (req->wire != 1 || host->cfg.controlled) {
        zorn_host_reply_error(reply, "E_UNKNOWN_METHOD", "unknown method");
        return;
    }
    size_t len;
    const char *base = zorn_json_get_string(req->doc, zorn_json_get(req->doc, req->params, "base_ir_hash"), &len);
    uint64_t generation, sequence;
    if (!base || !len || memchr(base, 0, len)) {
        bad_param(reply, "base_ir_hash", "a nonempty string without NULs");
        return;
    }
    if (!zorn_json_get_u64(zorn_json_get(req->doc, req->params, "base_generation"), &generation)) {
        bad_param(reply, "base_generation", "a non-negative integer");
        return;
    }
    if (generation != host->active.gen || strcmp(base, host->active.code->ir_hash)) {
        zorn_host_reply_error(reply, "E_UNIT_STALE_BASE", "the running base differs from the request");
        return;
    }
    if (host->tainted || !zorn_window_observation_watermark(&host->resources, &sequence)) {
        zorn_json_t *j = zorn_host_reply_error(reply, "E_NAVIGATION_STALE_SELECTION",
                                              "the observed window is unavailable");
        (void)kv_str(j, "reason", "frame");
        return;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)kv_u64(j, "sequence", sequence);
}

bool zorn_host_param_bool(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                        bool fallback, bool *out)
{
    const zorn_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    return zorn_json_get_bool(v, out) || bad_param(reply, key, "a boolean");
}

bool zorn_host_param_string(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                          const char *fallback, const char **out)
{
    const zorn_json_value_t *v = param(req, key);
    if (!v) {
        *out = fallback;
        return true;
    }
    size_t len = 0;
    *out = zorn_json_get_string(req->doc, v, &len);
    return (*out && !memchr(*out, 0, len)) || bad_param(reply, key, "a string without embedded NUL");
}

static bool param_u32(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                      uint32_t fallback, uint32_t *out)
{
    uint64_t v;
    if (!zorn_host_param_u64(req, reply, key, fallback, &v)) return false;
    if (v > UINT32_MAX) return bad_param(reply, key, "an integer below 2^32");
    *out = (uint32_t)v;
    return true;
}

static void reply_error_text(zorn_host_reply_t *reply, const char *code, const char *message)
{
    zorn_host_reply_error(reply, code, message);
}

/* ==== Methods (DESIGN.md §8.2) ============================================== */

static const char *status_name(int status)
{
    switch (status) {
    case ZORN_HOST_RUNNING: return "running";
    case ZORN_HOST_PAUSED: return "paused";
    default: return "parked";
    }
}

static bool write_strings(zorn_json_t *j, const char *const *s, uint32_t n)
{
    bool ok = zorn_json_array_begin(j);
    for (uint32_t i = 0; ok && i < n; i++) ok = zorn_json_string(j, s[i]);
    return ok && zorn_json_array_end(j);
}

static bool write_domain(zorn_json_t *j, const zorn_domain_t *d)
{
    return zorn_json_object_begin(j) && kv_u64(j, "bytes", zorn_domain_bytes(d)) &&
           kv_u64(j, "blocks", zorn_domain_count(d)) && zorn_json_object_end(j);
}

/* The embedded manifest is an artifact, not a request: the 1 MiB request-line
 * limit does not apply to it (DESIGN.md §6, §8.2). */
static bool write_manifest(zorn_json_t *j, const char *manifest)
{
    zorn_json_doc_t doc = {0};
    size_t len = manifest ? strlen(manifest) : 0;
    bool valid = len && zorn_json_parse_artifact(&doc, manifest, len, NULL) &&
                 zorn_json_kind(zorn_json_root(&doc)) == ZORN_JSON_OBJECT;
    zorn_json_doc_destroy(&doc);
    return valid ? zorn_json_raw(j, manifest, len) : zorn_json_null(j);
}

static void m_inspect(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    bool brief;
    if (!zorn_host_param_bool(req, reply, "brief", false, &brief)) return;
    const code_t *c = host->active.code;
    const zorn_cell_descriptor_t *d = c->d;
    zorn_json_t *j = zorn_host_reply_result(reply);
    static const char *const policies[] = {"park", "exit", "restore"};
    bool ok = kv_str(j, "cell_name", host->cell_name) && kv_str(j, "status", status_name(host->status)) &&
              kv_u64(j, "generation", host->active.gen) && kv_str(j, "ir_hash", c->ir_hash) &&
              kv_str(j, "base_ir_hash", d->base_ir_hash) &&
              kv_str(j, "state_type", d->types[d->state_type].name) &&
              kv_str(j, "state_type_hash", c->state_hash) && kv_u64(j, "tick", host->live.tick);
    ok = ok && zorn_json_key(j, "timing") && zorn_json_object_begin(j) &&
         kv_u64(j, "tick_ms", host->cfg.tick_ms) &&
         kv_str(j, "dt", host->cfg.dt_mode == ZORN_DT_MEASURED ? "measured" : "nominal") &&
         kv_u64(j, "steps", host->timed_steps) && kv_u64(j, "last_step_ns", host->last_step_ns) &&
         kv_u64(j, "avg_step_ns", host->timed_steps ? host->total_step_ns / host->timed_steps : 0) &&
         kv_u64(j, "max_step_ns", host->max_step_ns) &&
         kv_u64(j, "last_step_start_ns", host->timed_steps ? host->prev_step_start : 0) &&
         kv_u64(j, "last_step_end_ns", host->timed_steps ? host->last_step_end : 0) &&
         kv_u64(j, "step_deadline_ms", host->cfg.step_deadline_ms) && zorn_json_object_end(j);
    size_t total = zorn_domain_bytes(host->live.domain);
    ok = ok && zorn_json_key(j, "memory") && zorn_json_object_begin(j) &&
         kv_u64(j, "limit", host->cfg.mem_limit) && zorn_json_key(j, "live") &&
         write_domain(j, host->live.domain) && zorn_json_key(j, "snapshots") && zorn_json_array_begin(j);
    for (uint32_t i = 0; ok && i < host->ring_len; i++) {
        const gen_rec_t *g = &host->ring[i];
        if (!g->snap.state) continue;
        total += zorn_domain_bytes(g->snap.domain);
        ok = zorn_json_object_begin(j) && kv_u64(j, "gen", g->gen) && kv_u64(j, "tick", g->snap.tick) &&
             kv_u64(j, "bytes", zorn_domain_bytes(g->snap.domain)) &&
             kv_u64(j, "blocks", zorn_domain_count(g->snap.domain)) && zorn_json_object_end(j);
    }
    ok = ok && zorn_json_array_end(j) && kv_u64(j, "total_bytes", total) && zorn_json_object_end(j);
    ok = ok && zorn_json_key(j, "caps") && zorn_json_object_begin(j) && zorn_json_key(j, "declared") &&
         write_strings(j, d->caps, d->cap_count) && zorn_json_key(j, "granted") &&
         write_strings(j, (const char *const *)host->grants, host->grant_count) && zorn_json_object_end(j);
    ok = ok && zorn_json_key(j, "invariants") && write_strings(j, d->invariants, d->invariant_count) &&
         zorn_json_key(j, "last_fault") && zorn_host_fault_write(j, &host->last_fault) &&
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
    ok = ok && zorn_json_key(j, "history") && zorn_json_object_begin(j) &&
         kv_u64(j, "entries", entries) && kv_u64(j, "last_seq", last_seq) &&
         zorn_json_key(j, "ring") && zorn_json_array_begin(j);
    for (uint32_t i = 0; ok && i < host->ring_len; i++)
        ok = zorn_json_object_begin(j) && kv_u64(j, "gen", host->ring[i].gen) &&
             kv_str(j, "ir_hash", host->ring[i].code->ir_hash) &&
             kv_bool(j, "snapshot", host->ring[i].snap.state != NULL) && zorn_json_object_end(j);
    ok = ok && zorn_json_array_end(j) && zorn_json_object_end(j);
    if (ok && !brief) (void)(zorn_json_key(j, "manifest") && write_manifest(j, d->manifest_json));
}

static void m_source(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    const char *format;
    if (!zorn_host_param_string(req, reply, "format", "zorn", &format)) return;
    const zorn_cell_descriptor_t *d = host->active.code->d;
    const char *text;
    if (strcmp(format, "zorn") == 0) text = d->source_zorn;
    else if (strcmp(format, "ir") == 0) text = d->ir_json;
    else {
        bad_param(reply, "format", "\"zorn\" or \"ir\"");
        return;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_str(j, "format", format) && kv_str(j, "text", text ? text : "") &&
           kv_str(j, "ir_hash", host->active.code->ir_hash));
}

static const char *kind_name(uint32_t kind)
{
    static const char *const names[] = {
        [ZORN_K_BOOL] = "bool", [ZORN_K_I8] = "i8", [ZORN_K_I16] = "i16", [ZORN_K_I32] = "i32",
        [ZORN_K_I64] = "i64", [ZORN_K_U8] = "u8", [ZORN_K_U16] = "u16", [ZORN_K_U32] = "u32",
        [ZORN_K_U64] = "u64", [ZORN_K_USIZE] = "usize", [ZORN_K_F32] = "f32", [ZORN_K_F64] = "f64",
    };
    return kind < sizeof(names) / sizeof(names[0]) ? names[kind] : NULL;
}

static void path_error_reply(zorn_host_reply_t *reply, const char *path, const zorn_path_error_t *e)
{
    char msg[200];
    snprintf(msg, sizeof(msg), "invalid state path: %s", e->reason ? e->reason : "unknown error");
    zorn_json_t *j = zorn_host_reply_error(reply, e->code ? e->code : "E_PATH_INVALID", msg);
    bool ok = kv_str(j, "path", path) && kv_str(j, "reason", e->reason) && zorn_json_key(j, "segment") &&
              (e->segment ? zorn_json_string_n(j, e->segment, e->segment_len) : zorn_json_null(j));
    if (ok && e->bound) ok = kv_u64(j, "bound", e->bound);
    if (ok && e->fields) {
        ok = zorn_json_key(j, "fields") && zorn_json_array_begin(j);
        for (uint32_t i = 0; ok && i < e->field_count; i++) ok = zorn_json_string(j, e->fields[i].name);
        ok = ok && zorn_json_array_end(j);
    }
}

static void m_state(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    const char *path;
    uint64_t offset, limit, depth;
    if (!zorn_host_param_string(req, reply, "path", "", &path) ||
        !zorn_host_param_u64(req, reply, "offset", 0, &offset) ||
        !zorn_host_param_u64(req, reply, "limit", 64, &limit) ||
        !zorn_host_param_u64(req, reply, "depth", SIZE_MAX, &depth))
        return;
    const zorn_cell_descriptor_t *d = host->active.code->d;
    uint32_t type;
    const void *ptr;
    zorn_path_error_t pe;
    if (!zorn_reflect_resolve(d->types, d->type_count, d->state_type, host->live.state, path, &type,
                            &ptr, &pe)) {
        path_error_reply(reply, path, &pe);
        return;
    }
    zorn_reflect_options_t opts = {.offset = offset, .limit = limit, .depth = depth};
    zorn_reflect_page_t page;
    zorn_json_t value = {0};
    if (!zorn_reflect_write(d->types, type, ptr, &opts, &value, &page) || !zorn_json_data(&value)) {
        zorn_json_destroy(&value);
        reply_error_text(reply, "E_INTERNAL", "the state value cannot be encoded");
        return;
    }
    const zorn_type_desc_t *t = &d->types[type];
    zorn_json_t *j = zorn_host_reply_result(reply);
    bool ok = kv_str(j, "type", t->name ? t->name : kind_name(t->kind)) &&
              kv_str(j, "type_hash", t->type_hash) && zorn_json_key(j, "value") &&
              zorn_json_raw(j, zorn_json_data(&value), zorn_json_size(&value)) &&
              kv_bool(j, "truncated", page.truncated);
    if (ok && page.has_total) kv_u64(j, "total", page.total);
    zorn_json_destroy(&value);
}

static bool read_grants(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char ***out,
                        uint32_t *n)
{
    const zorn_json_value_t *g = param(req, "grant");
    *out = NULL;
    *n = 0;
    if (!g) return true;
    if (zorn_json_kind(g) != ZORN_JSON_ARRAY) return bad_param(reply, "grant", "an array of capability names");
    uint32_t count = 0;
    for (const zorn_json_value_t *v = zorn_json_first(g); v; v = zorn_json_next(g, v)) count++;
    const char **caps = calloc(count ? count : 1, sizeof(*caps));
    if (!caps) {
        reply_error_text(reply, "E_OOM", "cannot read the grant list");
        return false;
    }
    for (const zorn_json_value_t *v = zorn_json_first(g); v; v = zorn_json_next(g, v)) {
        const char *cap = zorn_json_get_string(req->doc, v, NULL);
        if (!cap) {
            free(caps);
            return bad_param(reply, "grant", "an array of capability names");
        }
        if (!known_cap(cap)) {
            free(caps);
            zorn_json_t *j = zorn_host_reply_error(reply, "E_BAD_REQUEST", "unknown capability in grant");
            (void)(kv_str(j, "param", "grant") && kv_str(j, "cap", cap));
            return false;
        }
        caps[(*n)++] = cap;
    }
    *out = caps;
    return true;
}

static void m_patch(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    patch_req_t p = {0};
    const char *snapshot;
    if (!zorn_host_param_string(req, reply, "so_path", NULL, &p.so_path) ||
        !zorn_host_param_string(req, reply, "ir_hash", NULL, &p.ir_hash) ||
        !zorn_host_param_string(req, reply, "base_ir_hash", NULL, &p.base_ir_hash) ||
        !param_u32(req, reply, "probation_ticks", 1, &p.probation) ||
        !param_u32(req, reply, "deadline_ms", 200, &p.deadline) ||
        !zorn_host_param_string(req, reply, "snapshot", "full", &snapshot) ||
        !zorn_host_param_string(req, reply, "note", "", &p.note))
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
    const zorn_json_value_t *base_gen = param(req, "base_generation");
    if (base_gen && !zorn_json_get_u64(base_gen, &p.base_generation)) {
        bad_param(reply, "base_generation", "a non-negative integer");
        return;
    }
    p.has_base_generation = base_gen != NULL;
    if (!zorn_host_guard_nonce(req, reply, !host->cfg.controlled, &p.frame_guard_nonce)) return;
    if (!read_grants(req, reply, &p.grant, &p.grant_n)) return;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    uint64_t old_gen = 0, new_gen = 0;
    bool migrated = false;
    bool ok = do_patch(host, &p, &err, &old_gen, &new_gen, &migrated);
    free(p.grant);
    if (!ok) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_u64(j, "old_gen", old_gen) && kv_u64(j, "new_gen", new_gen) &&
           kv_bool(j, "migrated", migrated) && kv_u64(j, "probation_ticks", p.probation));
}

typedef struct replay_batches {
    const char *data[ZORN_HOST_TRIAL_BATCHES_MAX];
    uint64_t lengths[ZORN_HOST_TRIAL_BATCHES_MAX];
    uint32_t count;
    unsigned char *decoded; /* NULL for the legacy text array */
} replay_batches_t;

static void m_trial_protocol(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)host; (void)req; (void)user;
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_str(j, "protocol", ZORN_HOST_TRIAL_PROTOCOL) &&
           kv_bool(j, "parked_publish_paused", true) &&
           kv_u64(j, "max_packets", ZORN_HOST_TRIAL_BATCHES_MAX) &&
           kv_u64(j, "max_bytes", ZORN_HOST_TRIAL_BYTES_MAX) &&
           kv_u64(j, "max_trial_ticks", ZORN_HOST_TRIAL_TICKS_MAX) &&
           kv_u64(j, "max_catch_up_ticks", ZORN_HOST_CATCHUP_TICKS_MAX));
}

/* The object shape forces legacy hosts to refuse even an empty binary trial.
 * Packet lengths come from the canonical decoder, never from strlen. */
static bool read_batches(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                         replay_batches_t *b)
{
    const zorn_json_value_t *array = param(req, key);
    if (!array) return true;
    if (zorn_json_kind(array) == ZORN_JSON_OBJECT) {
        size_t len = 0;
        const char *version = zorn_json_get_string(req->doc, zorn_json_get(req->doc, array, "protocol"), &len);
        const zorn_json_value_t *packets = zorn_json_get(req->doc, array, "packets");
        unsigned fields = 0;
        for (const zorn_json_value_t *v = zorn_json_first(array); v; v = zorn_json_next(array, v)) fields++;
        if (fields != 2 || !version || len != sizeof(ZORN_HOST_TRIAL_PROTOCOL) - 1 ||
            !same(version, ZORN_HOST_TRIAL_PROTOCOL) || zorn_json_kind(packets) != ZORN_JSON_ARRAY)
            return bad_param(reply, key, "a " ZORN_HOST_TRIAL_PROTOCOL " packet object");
        array = packets;
        b->decoded = malloc(ZORN_HOST_TRIAL_BYTES_MAX);
        if (!b->decoded) {
            reply_error_text(reply, "E_OOM", "cannot allocate the replay buffer");
            return false;
        }
    }
    if (zorn_json_kind(array) != ZORN_JSON_ARRAY)
        return bad_param(reply, key, "a replay packet object or legacy text array");
    size_t off = 0;
    for (const zorn_json_value_t *v = zorn_json_first(array); v; v = zorn_json_next(array, v)) {
        if (b->count == ZORN_HOST_TRIAL_BATCHES_MAX) {
            reply_error_text(reply, "E_CATCH_UP_EXCEEDED", "too many replay packets");
            return false;
        }
        size_t len = 0;
        const char *text = zorn_json_get_string(req->doc, v, &len);
        if (!text) return bad_param(reply, key, "string packets");
        if (b->decoded) {
            long n = zorn_b64_decode(text, len, b->decoded + off, ZORN_HOST_TRIAL_BYTES_MAX - off);
            if (n == -2) {
                reply_error_text(reply, "E_CATCH_UP_EXCEEDED", "decoded replay exceeds the byte limit");
                return false;
            }
            if (n < 0) return bad_param(reply, key, "nonempty canonical base64 packets");
            text = (const char *)b->decoded + off;
            len = (size_t)n;
            off += len;
        }
        b->data[b->count] = text;
        b->lengths[b->count++] = len;
    }
    return true;
}

static void write_trial(zorn_json_t *j, const zorn_host_trial_result_t *r, const char *ir)
{
    if (r->trial_id)
        (void)(kv_str(j, "protocol", ZORN_HOST_TRIAL_PROTOCOL) && kv_u64(j, "trial_id", r->trial_id) &&
               kv_str(j, "ir_hash", ir));
    (void)(kv_str(j, "candidate_id", r->candidate_id) && kv_u64(j, "ran_ticks", r->ran_ticks) &&
           kv_u64(j, "tick", r->tick) && kv_u64(j, "cursor", r->cursor) &&
           kv_u64(j, "epoch", r->epoch) && kv_u64(j, "submissions", r->submissions) &&
           kv_bool(j, "invariants", r->invariants) && kv_str(j, "state_type_hash", r->state_type_hash) &&
           kv_str(j, "state_digest", r->state_digest[0] ? r->state_digest : NULL) &&
           kv_str(j, "output_digest", r->output_digest));
}

static void write_packets(zorn_host_reply_t *reply, const retained_t *c)
{
    const trial_output_t *out = c->output;
    char *buf = malloc(4 * ((out->len + 2) / 3) + 1);
    if (!buf) {
        reply_error_text(reply, "E_OOM", "cannot encode the trial output");
        return;
    }
    zorn_host_trial_result_t result;
    trial_result(c, &result);
    zorn_json_t *j = zorn_host_reply_result(reply);
    write_trial(j, &result, c->code->ir_hash);
    (void)(zorn_json_key(j, "packets") && zorn_json_array_begin(j));
    size_t offset = 0;
    for (uint32_t i = 0; i < out->count; i++) {
        size_t len = zorn_b64_encode(out->data + offset, out->lengths[i], buf);
        (void)zorn_json_string_n(j, buf, len);
        offset += out->lengths[i];
    }
    (void)zorn_json_array_end(j);
    free(buf);
}

static void m_stage(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    zorn_host_stage_args_t a = {.trial_ticks = 1, .deadline_ms = 200};
    const char *candidate_id = NULL, *note = NULL;
    uint64_t base_generation = 0, base_commit = 0, cursor = 0, epoch = 0, ticks = 1, deadline = 200;
    replay_batches_t batches = {0};
    if (!zorn_host_param_string(req, reply, "candidate_id", NULL, &candidate_id) ||
        !zorn_host_param_string(req, reply, "so_path", NULL, &a.so_path) ||
        !zorn_host_param_string(req, reply, "ir_hash", NULL, &a.ir_hash) ||
        !zorn_host_param_string(req, reply, "base_ir_hash", NULL, &a.base_ir_hash) ||
        !zorn_host_param_string(req, reply, "note", "", &note) ||
        !zorn_host_param_u64(req, reply, "base_generation", 0, &base_generation) ||
        !zorn_host_param_u64(req, reply, "base_commit", 0, &base_commit) ||
        !zorn_host_param_u64(req, reply, "cursor", 0, &cursor) ||
        !zorn_host_param_u64(req, reply, "epoch", 0, &epoch) ||
        !zorn_host_param_u64(req, reply, "trial_ticks", 1, &ticks) ||
        !zorn_host_param_u64(req, reply, "deadline_ms", 200, &deadline) ||
        !read_batches(req, reply, "trial_batches", &batches) ||
        !read_grants(req, reply, &a.grant, &a.grant_count))
        goto done;
    if (!a.so_path || !a.ir_hash || !a.base_ir_hash) {
        bad_param(reply, !a.so_path ? "so_path" : !a.ir_hash ? "ir_hash" : "base_ir_hash", "a string");
        goto done;
    }
    if (ticks > UINT32_MAX || deadline > UINT32_MAX) {
        bad_param(reply, ticks > UINT32_MAX ? "trial_ticks" : "deadline_ms", "an integer below 2^32");
        goto done;
    }
    a.candidate_id = candidate_id && *candidate_id ? candidate_id : NULL;
    a.note = note;
    a.base_generation = base_generation;
    a.base_commit = base_commit;
    a.cursor = cursor;
    a.epoch = epoch;
    a.trial_ticks = (uint32_t)ticks;
    a.deadline_ms = (uint32_t)deadline;
    a.binary = batches.decoded != NULL;
    a.trial_batch = batches.data;
    a.trial_batch_len = batches.lengths;
    a.trial_batch_count = batches.count;
    zorn_host_trial_result_t result;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    if (!zorn_host_stage(host, &a, &result, &err)) {
        zorn_host_reply_host_error(reply, &err);
        goto done;
    }
    write_trial(zorn_host_reply_result(reply), &result, a.ir_hash);
done:
    free(a.grant);
    free(batches.decoded);
}

/* Read and recheck the same pin for proposal retrieval, catch-up and publish. */
static void m_retained(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    bool publish = same(req->method, "publish");
    bool advance = same(req->method, "catch_up");
    zorn_host_publish_args_t a = {0};
    replay_batches_t batches = {0};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    if (!zorn_host_param_string(req, reply, "candidate_id", NULL, &a.candidate_id) ||
        !zorn_host_param_string(req, reply, "base_ir_hash", NULL, &a.base_ir_hash) ||
        !zorn_host_param_string(req, reply, "idempotency_key", NULL, &a.idempotency_key) ||
        !zorn_host_param_u64(req, reply, "base_commit", 0, &a.base_commit) ||
        !zorn_host_param_u64(req, reply, "cursor", 0, &a.cursor) ||
        !zorn_host_param_u64(req, reply, "epoch", 0, &a.epoch) ||
        !zorn_host_param_u64(req, reply, "trial_id", 0, &a.trial_id) ||
        !param_u32(req, reply, "deadline_ms", 200, &a.deadline_ms) ||
        !param_u32(req, reply, "catch_up_ticks", advance ? 1 : 0, &a.catch_up_ticks) ||
        !read_batches(req, reply, "catch_up_batches", &batches))
        goto done;
    if (!a.candidate_id || !*a.candidate_id || !a.base_ir_hash) {
        bad_param(reply, !a.candidate_id || !*a.candidate_id ? "candidate_id" : "base_ir_hash", "a nonempty string");
        goto done;
    }
    if ((!publish || a.trial_id) && (!a.trial_id || !param(req, "cursor") ||
                                     !param(req, "epoch") || !param(req, "base_commit"))) {
        bad_param(reply, "trial_id", "a nonzero trial ID with explicit cursor, epoch and base_commit");
        goto done;
    }
    if ((advance && !batches.decoded) || (!advance && batches.decoded) ||
        (!advance && a.trial_id && param(req, "catch_up_batches"))) {
        bad_param(reply, "catch_up_batches", advance ? "a binary replay packet object" : "absent for binary trials");
        goto done;
    }
    a.catch_up_batch = batches.data;
    a.catch_up_batch_len = batches.lengths;
    a.catch_up_batch_count = batches.count;
    if (!publish) {
        retained_t *c = checked_candidate(host, &a, &err);
        if (!c) {
            zorn_host_reply_host_error(reply, &err);
            goto done;
        }
        if (advance) {
            uint64_t to_cursor;
            if (!zorn_json_get_u64(param(req, "to_cursor"), &to_cursor)) {
                bad_param(reply, "to_cursor", "a non-negative integer");
                goto done;
            }
            if (!catch_up(host, c, &a, to_cursor, &err)) {
                zorn_host_reply_host_error(reply, &err);
                goto done;
            }
            zorn_host_trial_result_t result;
            trial_result(c, &result);
            write_trial(zorn_host_reply_result(reply), &result, c->code->ir_hash);
        } else {
            write_packets(reply, c);
        }
        goto done;
    }
    zorn_host_receipt_t receipt;
    if (!zorn_host_publish(host, &a, &receipt, &err)) {
        zorn_host_reply_host_error(reply, &err);
        goto done;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    if (receipt.trial_id) (void)kv_u64(j, "trial_id", receipt.trial_id);
    (void)(kv_str(j, "candidate_id", receipt.candidate_id) && kv_str(j, "ir_hash", receipt.ir_hash) &&
           kv_str(j, "state_type_hash", receipt.state_type_hash) &&
           kv_str(j, "trial_digest", receipt.trial_digest) &&
           kv_u64(j, "old_gen", receipt.old_gen) && kv_u64(j, "new_gen", receipt.new_gen) &&
           kv_u64(j, "commit_id", receipt.commit_id) && kv_u64(j, "generation", receipt.generation) &&
           kv_u64(j, "base_commit", receipt.base_commit) && kv_u64(j, "cursor", receipt.cursor) &&
           kv_u64(j, "epoch", receipt.epoch) && kv_u64(j, "ran_ticks", receipt.ran_ticks) &&
           kv_bool(j, "replayed", receipt.replayed));
done:
    free(batches.decoded);
}

static void m_abort(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    const char *candidate_id = NULL;
    uint64_t trial_id;
    if (!zorn_host_param_string(req, reply, "candidate_id", NULL, &candidate_id) ||
        !zorn_host_param_u64(req, reply, "trial_id", 0, &trial_id)) return;
    if (!candidate_id || !*candidate_id) {
        bad_param(reply, "candidate_id", "a nonempty string");
        return;
    }
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    const retained_t *c = candidate_find(host, candidate_id);
    if (c && param(req, "trial_id") && c->trial_id != trial_id) {
        reply_error_text(reply, "E_PATCH_STALE_BASE", "the private trial has changed");
        return;
    }
    if (!zorn_host_abort(host, candidate_id, &err)) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_str(j, "candidate_id", candidate_id) && kv_bool(j, "released", true));
}

static void m_rollback(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    uint64_t generation;
    const char *mode, *note;
    trial_t t = {0};
    if (!zorn_host_param_u64(req, reply, "generation", 0, &generation) ||
        !zorn_host_param_string(req, reply, "mode", "code", &mode) ||
        !param_u32(req, reply, "probation_ticks", 1, &t.probation) ||
        !param_u32(req, reply, "deadline_ms", 200, &t.deadline) ||
        !zorn_host_param_string(req, reply, "note", "", &note))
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
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    /* Only omission selects the default (§7.6). Generations start at 1, so an explicit 0
     * names no retained generation and must not fall through to the default target. */
    bool named = param(req, "generation") != NULL;
    gen_rec_t *target = named ? ring_find(host, generation) : default_target(host);
    if (!target) {
        if (named)
            zorn_host_error_set(&err, "E_ROLLBACK_UNAVAILABLE", "generation %llu is not retained",
                              (unsigned long long)generation);
        else
            zorn_host_error_set(&err, "E_ROLLBACK_UNAVAILABLE",
                              "no retained superseded generation runs a different program");
        if (named) zorn_host_error_u64(&err, "generation", generation);
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    uint64_t old_gen = 0, new_gen = 0;
    if (!start_rollback(host, &t, target, snapshot, &err)) {
        trial_free(host, &t);
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    uint64_t target_gen = t.target_gen, discarded = t.discarded;
    uint32_t probation = t.probation;
    if (!run_trial(host, &t, &err, &old_gen, &new_gen)) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    bool ok = kv_u64(j, "old_gen", old_gen) && kv_u64(j, "new_gen", new_gen) && kv_str(j, "mode", mode) &&
              kv_u64(j, "target_gen", target_gen) && kv_u64(j, "probation_ticks", probation);
    if (ok && snapshot) kv_u64(j, "discarded_ticks", discarded);
}

static void reply_status(zorn_host_t *host, zorn_host_reply_t *reply)
{
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_str(j, "status", status_name(host->status)) && kv_u64(j, "tick", host->live.tick));
}

static void reply_fault(zorn_host_reply_t *reply, const char *code, const char *message,
                        const zorn_host_fault_t *f, uint64_t ticks_run, bool with_ticks)
{
    zorn_json_t *j = zorn_host_reply_error(reply, code, message);
    bool ok = zorn_json_key(j, "fault") && zorn_host_fault_write(j, f);
    if (ok && with_ticks) kv_u64(j, "ticks_run", ticks_run);
}

static void m_resume(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    if (host->status == ZORN_HOST_RUNNING) {
        reply_error_text(reply, "E_NOT_PARKED", "the cell is running");
        return;
    }
    /* DESIGN.md §7.5: invariants are always checked on resume, from a parked or
     * a paused cell, regardless of --check-invariants. A failure changes
     * nothing: the cell keeps its status, tick and last fault. Only a check
     * that leaves the live state invalid (§7.4) records its fault and parks. */
    zorn_host_fault_t f;
    if (!zorn_host_check_invariants(host, NULL, NULL, host->live.state, host->live.domain,
                                  host->cfg.step_deadline_ms, &f)) {
        f.phase = "resume";
        if (host->live.invalid) {
            host->last_fault = f;
            park(host);
        }
        reply_fault(reply, "E_INVARIANT_VIOLATION",
                    host->status == ZORN_HOST_PARKED ? "invariants still fail; the cell stays parked"
                                                   : "invariants fail; the cell stays paused",
                    &f, 0, false);
        return;
    }
    set_status(host, ZORN_HOST_RUNNING);
    reply_status(host, reply);
}

static void m_pause(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    if (host->status == ZORN_HOST_RUNNING) set_status(host, ZORN_HOST_PAUSED);
    reply_status(host, reply);
}

static void m_tick(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    uint32_t count;
    if (!param_u32(req, reply, "count", 1, &count)) return;
    if (host->status != ZORN_HOST_PAUSED) {
        reply_error_text(reply, "E_NOT_PAUSED", "tick runs steps only while the cell is paused");
        return;
    }
    /* A step that reaches --max-ticks requests the exit: stop the batch at that boundary. */
    uint32_t ran = 0;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    for (; ran < count && !atomic_load(&host->exit_requested); ran++) {
        zorn_host_fault_t f;
        if (!do_step(host, true, &f, &err)) {
            const char *code = strcmp(f.kind, "invariant") == 0 ? "E_INVARIANT_VIOLATION"
                               : zorn_host_fault_is_timeout(&f) ? "E_STEP_TIMEOUT" : "E_STEP_TRAP";
            reply_fault(reply, code, "a step faulted; the cell is parked", &f, ran, true);
            return;
        }
        if (err.code) {
            zorn_host_error_u64(&err, "ticks_run", ran + 1);
            zorn_host_reply_host_error(reply, &err);
            return;
        }
    }
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_u64(j, "ticks_run", ran) && kv_u64(j, "tick", host->live.tick) &&
           kv_str(j, "status", status_name(host->status)));
}

static bool write_entry(zorn_json_t *j, const zorn_host_history_entry_t *e)
{
    bool ok = zorn_json_object_begin(j) && kv_u64(j, "seq", e->seq) && kv_opt_u64(j, "gen", e->has_gen, e->gen) &&
              kv_str(j, "ir_hash", e->ir_hash) &&
              kv_str(j, "state_type_hash", e->state_type_hash[0] ? e->state_type_hash : NULL) &&
              kv_str(j, "kind", e->kind) && kv_opt_u64(j, "parent_gen", e->has_parent, e->parent_gen) &&
              kv_str(j, "status", e->status) && zorn_json_key(j, "timestamp") &&
              zorn_json_i64(j, e->timestamp_ms) && kv_str(j, "note", e->note ? e->note : "");
    if (ok && e->mode) ok = kv_str(j, "mode", e->mode) && kv_u64(j, "target_gen", e->target_gen);
    if (ok && e->mode && strcmp(e->mode, "snapshot") == 0)
        ok = kv_u64(j, "discarded_ticks", e->discarded_ticks);
    if (ok && (strcmp(e->kind, "patch") == 0 || strcmp(e->kind, "rollback") == 0))
        ok = kv_u64(j, "probation_ticks", e->probation_ticks) && kv_bool(j, "migrated", e->migrated);
    if (ok && e->grant) {
        ok = zorn_json_key(j, "grant") && zorn_json_array_begin(j);
        for (const char *s = e->grant; ok && *s;) {
            size_t n = strcspn(s, ",");
            ok = zorn_json_string_n(j, s, n);
            s += n + (s[n] == ',');
        }
        ok = ok && zorn_json_array_end(j);
    }
    if (ok && e->source) ok = kv_str(j, "source", e->source);
    if (ok && e->error) ok = kv_str(j, "error", e->error);
    if (ok && e->fault.present) ok = zorn_json_key(j, "fault") && zorn_host_fault_write(j, &e->fault);
    return ok && zorn_json_object_end(j);
}

static void m_history(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    zorn_json_t *j = zorn_host_reply_result(reply);
    bool ok = zorn_json_key(j, "entries") && zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < host->hist_len; i++) ok = write_entry(j, &host->hist[i]);
    (void)(ok && zorn_json_array_end(j));
}

static void m_shutdown(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)req;
    (void)user;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    if (!zorn_host_finalize(host, &err)) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    request_exit(host, 0);
    zorn_host_reply_result(reply);
}

static const struct {
    const char *name;
    zorn_host_method_fn fn;
} builtin_methods[] = {
    {"inspect", m_inspect}, {"source", m_source}, {"state", m_state},
    {"patch", m_patch}, {"stage", m_stage}, {"publish", m_retained}, {"abort", m_abort},
    {"trial_protocol", m_trial_protocol}, {"catch_up", m_retained}, {"trial_output", m_retained},
    {"rollback", m_rollback}, {"resume", m_resume},
    {"observation_watermark", m_observation_watermark},
    {"pause", m_pause}, {"tick", m_tick}, {"history", m_history},
    {"shutdown", m_shutdown},
};

bool zorn_host_register_method(zorn_host_t *host, const char *name, zorn_host_method_fn fn, void *user)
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
bool zorn_host_set_unit_data(zorn_host_t *host, void *data, void (*destroy)(zorn_host_t *, void *))
{
    if (host->unit_data) return false;
    host->unit_data = data;
    host->unit_data_destroy = destroy;
    return true;
}

static bool unique_members(const zorn_json_doc_t *doc, const zorn_json_value_t *obj)
{
    for (const zorn_json_value_t *a = zorn_json_first(obj); a; a = zorn_json_next(obj, a)) {
        size_t an;
        const char *ak = zorn_json_get_key(doc, a, &an);
        for (const zorn_json_value_t *b = zorn_json_next(obj, a); b; b = zorn_json_next(obj, b)) {
            size_t bn;
            const char *bk = zorn_json_get_key(doc, b, &bn);
            if (an == bn && !memcmp(ak, bk, an)) return false;
        }
    }
    return true;
}

void zorn_host_request(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                     zorn_json_t *out)
{
    zorn_host_request_ex(host, doc, request, 1, NULL, out);
}

/* The method a request names; on wire 3 a "wire3."-prefixed registration takes precedence. */
static size_t find_method(const zorn_host_t *host, const char *method, uint32_t wire)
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

void zorn_host_request_ex(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                        uint32_t wire, void *ctx, zorn_json_t *out)
{
    zorn_host_reply_t r = {.doc = doc, .wire = wire};
    const char *method = NULL;
    size_t method_len = 0;
    const zorn_json_value_t *params = NULL;
    uint64_t v = 1;
    if (zorn_json_kind(request) == ZORN_JSON_OBJECT) {
        r.id = zorn_json_get(doc, request, "id");
        method = zorn_json_get_string(doc, zorn_json_get(doc, request, "method"), &method_len);
        params = zorn_json_get(doc, request, "params");
        const zorn_json_value_t *version = zorn_json_get(doc, request, "v");
        if (version && !zorn_json_get_u64(version, &v)) v = 0;
    }
    if (!method || memchr(method, '\0', method_len) || v != wire ||
        !unique_members(doc, request) ||
        (params && zorn_json_kind(params) != ZORN_JSON_OBJECT && zorn_json_kind(params) != ZORN_JSON_NULL)) {
        reply_error_text(&r, "E_BAD_REQUEST", wire == 3 ? "expected {\"v\":3,\"id\",\"method\",\"params\":{...}}"
                                                        : "expected {\"v\":1,\"id\",\"method\",\"params\":{...}}");
    } else if (host->stopped || host->shutdown_done) {
        reply_error_text(&r, "E_SHUTTING_DOWN", "the host is shutting down");
    } else {
        size_t i = find_method(host, method, wire);
        if (i == host->method_count) {
            zorn_json_t *j = zorn_host_reply_error(&r, "E_UNKNOWN_METHOD", "unknown method");
            kv_str(j, "method", method);
        } else if (host->live.invalid && !same(method, "inspect") && !same(method, "source") &&
                   !same(method, "source_open") &&
                   !same(method, "history") && !same(method, "ping") && !same(method, "interrupt") &&
                   !same(method, "pause") && !same(method, "shutdown") && !same(method, "rollback")) {
            /* New extensions are state-dependent unless explicitly admitted here. */
            reply_error_text(&r, "E_STATE_INVALID", invalid_state_message);
        } else {
            zorn_host_req_t req = {doc, zorn_json_kind(params) == ZORN_JSON_OBJECT ? params : NULL, method, wire, ctx};
            host->methods[i].fn(host, &req, &r, host->methods[i].user);
        }
    }
    reply_finish(&r);
    zorn_json_destroy(out);
    *out = r.json;
}

/* ==== Building blocks ======================================================= */

const zorn_cell_descriptor_t *zorn_host_active_descriptor(const zorn_host_t *h) { return h->active.code->d; }
const zorn_fnptr_t *zorn_host_active_imports(const zorn_host_t *h) { return h->active.code->imports; }
void *zorn_host_live_state(const zorn_host_t *h) { return h->live.state; }
zorn_domain_t *zorn_host_live_domain(const zorn_host_t *h) { return h->live.domain; }
uint64_t zorn_host_generation(const zorn_host_t *h) { return h->active.gen; }
uint64_t zorn_host_tick_count(const zorn_host_t *h) { return h->live.tick; }
int zorn_host_status(const zorn_host_t *h) { return h->status; }
size_t zorn_host_images_loaded(const zorn_host_t *h) { return h->images_loaded; }
bool zorn_host_tainted(const zorn_host_t *h) { return h->tainted; }
void zorn_host_mark_dirty(zorn_host_t *h) { h->dirty = true; }
bool zorn_host_dirty_since_parent(const zorn_host_t *h) { return h->dirty; }

const char *const *zorn_host_grants(const zorn_host_t *h, uint32_t *count)
{
    *count = h->grant_count;
    return (const char *const *)h->grants;
}

bool zorn_host_add_observer(zorn_host_t *h, const zorn_host_observer_t *o)
{
    return zorn_host_config_add_observer(&h->cfg, o);
}

zorn_host_snapshot_t *zorn_host_snapshot_take(zorn_host_t *h, zorn_host_error_t *err)
{
    if (h->live.invalid) {
        zorn_host_error_set(err, "E_STATE_INVALID", "%s", invalid_state_message);
        return NULL;
    }
    zorn_host_snapshot_t *s = calloc(1, sizeof(*s));
    if (!s || !inst_clone(h, h->active.code->d, &h->live, &s->inst)) {
        free(s);
        zorn_host_error_set(err, "E_OOM", "cannot clone the live state");
        return NULL;
    }
    return s;
}

void zorn_host_snapshot_restore(zorn_host_t *h, zorn_host_snapshot_t *s)
{
    inst_free(&h->live);
    h->live = s->inst;
    free(s);
}

void zorn_host_snapshot_discard(zorn_host_t *h, zorn_host_snapshot_t *s)
{
    (void)h;
    if (!s) return;
    inst_free(&s->inst);
    free(s);
}

zorn_resources_t *zorn_host_resources(zorn_host_t *h) { return &h->resources; }

bool zorn_host_replace_state(zorn_host_t *h, void *state, zorn_domain_t *domain, zorn_host_error_t *err)
{
    const zorn_cell_descriptor_t *d = h->active.code->d;
    const char *why;
    if (!state || !domain || !zorn_reflect_validate(d->types, d->state_type, state, &why)) {
        zorn_host_error_set(err, "E_BAD_REQUEST", "the replacement state is not valid");
        return false;
    }
    size_t previous_quota = zorn_domain_quota(domain);
    if (!zorn_domain_set_quota(domain, h->cfg.mem_limit)) {
        zorn_host_error_set(err, "E_OOM", "replacement state exceeds the memory limit");
        return false;
    }
    if (h->cfg.store.publish_fault_restore &&
        !h->cfg.store.publish_fault_restore(h->cfg.store.user, h, state, err)) {
        zorn_domain_set_quota(domain, previous_quota);
        return false;
    }
    uint64_t tick = h->live.tick;
    inst_free(&h->live);
    h->live = (inst_t){.state = state, .domain = domain, .tick = tick};
    h->dirty = true;
    return true;
}

/* ==== Life cycle ============================================================ */

void zorn_host_config_init(zorn_host_config_t *cfg)
{
    memset(cfg, 0, sizeof(*cfg));
    cfg->tick_ms = 16;
    cfg->snapshots = 1;
}

bool zorn_host_config_add_observer(zorn_host_config_t *cfg, const zorn_host_observer_t *o)
{
    if (cfg->observer_count == ZORN_HOST_MAX_OBSERVERS) return false;
    cfg->observers[cfg->observer_count++] = *o;
    return true;
}

static bool private_dir_ok(const char *dir)
{
    struct stat st;
    return dir && lstat(dir, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == geteuid() &&
           (st.st_mode & 077) == 0;
}

static bool copy_grants(zorn_host_t *host, const char *const *caps, uint32_t n, zorn_host_error_t *err)
{
    for (uint32_t i = 0; i < n; i++) {
        if (!caps[i] || !known_cap(caps[i])) {
            zorn_host_error_set(err, "E_BAD_REQUEST", "unknown capability in the grant set");
            zorn_host_error_str(err, "cap", caps[i]);
            return false;
        }
    }
    char **g;
    uint32_t count;
    if (!grants_union(NULL, 0, caps, n, &g, &count)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the grant set");
        return false;
    }
    grants_free(host->grants, host->grant_count);
    host->grants = g;
    host->grant_count = count;
    return true;
}

static void init_failed(zorn_host_error_t *err, const char *what)
{
    zorn_host_error_set(err, "E_INIT_FAILED", "%s: %s", what,
                      err->fault.invariant_index >= 0 ? err->fault.invariant : "trap");
}

static bool start_fresh(zorn_host_t *host, code_t *code, zorn_host_error_t *err)
{
    const zorn_cell_descriptor_t *d = code->d;
    inst_t live;
    if (!inst_new(host, d, &live)) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the initial state");
        return false;
    }
    call_t c = {.state = live.state};
    zorn_guard_result_t r;
    invoke(host, code, live.domain, call_init, &c, host->cfg.step_deadline_ms, &r);
    if (r.kind != ZORN_GUARD_OK) {
        zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "init", &err->fault);
        zorn_host_error_set(err, "E_INIT_FAILED", "init %s",
                          zorn_host_fault_is_timeout(&err->fault) ? "exceeded its deadline" : "trapped");
        inst_free(&live);
        return false;
    }
    if (!zorn_host_check_invariants(host, d, code->imports, live.state, live.domain,
                                  host->cfg.step_deadline_ms, &err->fault)) {
        err->fault.phase = "init";
        init_failed(err, "invariant violated after init");
        inst_free(&live);
        return false;
    }
    hist_slot_t slot;
    zorn_host_history_entry_t want = {0};
    if (!history_reserve(host, &want, &slot)) {
        zorn_host_error_set(err, "E_OOM", "cannot reserve the history entry of the initial generation");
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
    trial_t t = {.tr = ZORN_HOST_TR_START, .kind = "start", .code = code,
                 .grants = host->grants, .grant_count = host->grant_count};
    gen_rec_t none = {0};
    zorn_host_commit_t commit;
    fill_commit(host, &t, gen, seq, &none, live.state, 0, 0, &commit);
    if (decide(host, &commit, err, NULL) != VOTE_COMMIT) {
        history_release(host, &slot);
        inst_free(&live);
        return false;
    }
    host->live = live;
    host->active = (gen_rec_t){.gen = gen, .seq = seq, .code = code};
    zorn_host_history_entry_t e;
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
static bool start_recovered(zorn_host_t *host, code_t *code, zorn_host_error_t *err)
{
    const zorn_cell_descriptor_t *d = code->d;
    zorn_host_recovery_t rec = {.desc = d, .mem_limit = host->cfg.mem_limit};
    if (!host->cfg.store.load_state(host->cfg.store.user, host, &rec, err)) {
        if (rec.domain) zorn_domain_destroy(rec.domain);
        if (!err->code) zorn_host_error_set(err, "E_INIT_FAILED", "load_state failed");
        return false;
    }
    inst_t live = {.state = rec.state, .domain = rec.domain, .tick = rec.tick};
    const char *why = NULL;
    hist_slot_t slot = {0};
    zorn_host_history_entry_t want = {.note = "recovered"};
    if (!rec.state || !rec.domain || !rec.gen) {
        zorn_host_error_set(err, "E_INIT_FAILED", "load_state returned no state or identity");
    } else if (!zorn_reflect_validate(d->types, d->state_type, rec.state, &why)) {
        zorn_host_error_set(err, "E_INIT_FAILED", "recovered state is invalid: %s", why);
    } else if (!zorn_domain_set_quota(rec.domain, host->cfg.mem_limit)) {
        zorn_host_error_set(err, "E_OOM", "recovered state exceeds the memory limit");
    } else if (rec.grants_set && !copy_grants(host, rec.grants, rec.grant_count, err)) {
        /* err is set */
    } else if (!resolve_imports(host, code, host->grants, host->grant_count, err)) {
        /* err is set */
    } else if (!zorn_host_check_invariants(host, d, code->imports, rec.state, rec.domain,
                                         host->cfg.step_deadline_ms, &err->fault)) {
        err->fault.phase = "init";
        init_failed(err, "invariant violated by the recovered state");
    } else if (!history_reserve(host, &want, &slot)) {
        zorn_host_error_set(err, "E_OOM", "cannot reserve the history entry of the recovered generation");
    } else {
        host->live = live;
        host->active = (gen_rec_t){.gen = rec.gen, .seq = rec.commit_seq, .code = code};
        host->next_gen = rec.next_gen > rec.gen ? rec.next_gen : rec.gen + 1;
        host->next_seq = rec.next_seq > rec.commit_seq ? rec.next_seq : rec.commit_seq + 1;
        host->dirty = rec.dirty;
        zorn_host_history_entry_t e;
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

static void host_free(zorn_host_t *host)
{
    callback_shutdown(host);
    if (host->unit_data_destroy) host->unit_data_destroy(host, host->unit_data);
    observation_guard_close(host);
    zorn_window_capture_forget(&host->resources);
    free(host->capture);
    zorn_resources_destroy(&host->resources);
    inst_free(&host->live);
    for (uint32_t i = 0; i < ZORN_HOST_CANDIDATES_MAX; i++)
        if (host->cands[i].used) candidate_release(host, &host->cands[i]);
    for (uint32_t i = 0; i < host->ring_len; i++) gen_release(host, &host->ring[i]);
    host->ring_len = 0;
    gen_release(host, &host->active);
    if (host->guard) zorn_guard_destroy(host->guard);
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
    const zorn_cell_descriptor_t *d = code->d;
    if (!state || d->state_type >= d->type_count || d->types[d->state_type].kind != ZORN_K_U8) return 0;
    return *(const uint8_t *)state;
}

static bool create_steps(zorn_host_t *h, const zorn_host_config_t *cfg, zorn_host_error_t *err)
{
    if (!private_dir_ok(cfg->gen_dir)) {
        zorn_host_error_set(err, "E_INIT_FAILED",
                          "the generation directory must be a private (0700) directory of this user");
        zorn_host_error_str(err, "gen_dir", cfg->gen_dir);
        return false;
    }
    for (size_t i = 0; i < sizeof(builtin_methods) / sizeof(builtin_methods[0]); i++)
        if (!zorn_host_register_method(h, builtin_methods[i].name, builtin_methods[i].fn, NULL)) {
            zorn_host_error_set(err, "E_OOM", "cannot register methods");
            return false;
        }
    if (!(h->gen_dir = strdup(cfg->gen_dir))) {
        zorn_host_error_set(err, "E_OOM", "cannot copy the configuration");
        return false;
    }
    if (!(h->guard = zorn_guard_create(&h->ctx, cfg->stack_bytes))) {
        zorn_host_error_set(err, "E_INIT_FAILED",
                          "cannot arm the guard: the cell thread needs a fixed stack mapping "
                          "(zorn_host_run_cell_thread) and unblocked fault signals");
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
        zorn_host_error_set(err, "E_USAGE", "a run-once program cannot start paused or use a store");
        code_unref(h, code);
        return false;
    }
    h->active.code = code; /* owned here until start succeeds */
    if (!(h->cell_name = strdup(code->d->cell_name))) {
        zorn_host_error_set(err, "E_OOM", "cannot copy the cell name");
        return false;
    }
    const zorn_cell_descriptor_t *d = code->d;
    if (!cfg->grants_set && !cfg->store.load_state && granted(d->caps, d->cap_count, "process")) {
        zorn_host_error_set(err, "E_CAP_NOT_GRANTED", "native child execution requires an explicit grant");
        zorn_host_error_str(err, "cap", "process");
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
    h->status = cfg->start_paused ? ZORN_HOST_PAUSED : ZORN_HOST_RUNNING;
    if (!code->d->step) request_exit(h, run_once_status(code, h->live.state)); /* run once: no tick */
    return true;
}

zorn_host_t *zorn_host_create(const zorn_host_config_t *cfg, zorn_json_t *err_json)
{
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_t *h = calloc(1, sizeof(*h));
    if (h) {
        h->observation_guard_fd = observation_guard_open(cfg->controlled);
        h->cfg = *cfg;
        if (!h->cfg.tick_ms) h->cfg.tick_ms = 16;
        h->api = (zorn_host_api_t){
            .abi_version = ZORN_RT_ABI_VERSION, .api_size = sizeof(zorn_host_api_t),
            .trap = zorn_guard_trap, .safepoint = zorn_guard_safepoint,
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
        h->hctx.base.trial = h;
        h->resources.process_forbidden = cfg->controlled;
        h->next_gen = h->next_seq = 1;
        atomic_init(&h->trial_active, false);
        atomic_init(&h->step_started, 0);
        atomic_init(&h->exit_requested, false);
        atomic_init(&h->exit_status, 0);
        h->last_fault.invariant_index = -1;
        if (create_steps(h, cfg, &err) && callback_start(h, &err)) return h;
        if (h->active.code) gen_release(h, &h->active);
        host_free(h);
    } else {
        zorn_host_error_set(&err, "E_OOM", "cannot allocate the host");
    }
    if (err_json) {
        zorn_json_destroy(err_json);
        (void)(zorn_json_object_begin(err_json) && kv_bool(err_json, "ok", false) &&
               zorn_json_key(err_json, "error") && zorn_host_error_write(err_json, &err) &&
               zorn_json_object_end(err_json));
    }
    return NULL;
}

void zorn_host_destroy(zorn_host_t *host)
{
    if (!host) return;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    if (!zorn_host_finalize(host, &err))
        fprintf(stderr, "zorn-host: final checkpoint: %s: %s\n", err.code, err.message);
    host_free(host);
}

zorn_guard_t *zorn_host_guard(zorn_host_t *h) { return h->guard; }
uint64_t zorn_host_step_started_ns(const zorn_host_t *h) { return atomic_load(&h->step_started); }
const char *zorn_host_cell_name(const zorn_host_t *h) { return h->cell_name; }
bool zorn_host_run_once(const zorn_host_t *h) { return h->active.code && !h->active.code->d->step; }
uint32_t zorn_host_tick_ms(const zorn_host_t *h) { return h->cfg.tick_ms; }

bool zorn_host_should_exit(const zorn_host_t *h, int *status)
{
    if (!atomic_load(&h->exit_requested)) return false;
    if (status) *status = atomic_load(&h->exit_status);
    return true;
}

int zorn_host_run_cell_thread(size_t stack_bytes, void *(*fn)(void *), void *arg, void **result)
{
    long page = sysconf(_SC_PAGESIZE);
    if (page <= 0) return EINVAL;
    size_t p = (size_t)page;
    size_t size = stack_bytes ? stack_bytes : DEFAULT_CELL_STACK;
    size = (size + p - 1) / p * p;
    size_t guard = (ZORN_STACK_FRAME_MAX + p - 1) / p * p;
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
