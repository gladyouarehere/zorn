#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE /* flock(2) */
/* Durable generation store (DESIGN.md §7.8): the per-cell directory, the
 * journal, immutable artifacts, ZRSTATE1 checkpoints, recovery with lineage
 * replay, and the zorn-host extension (--store, --restore,
 * --checkpoint-every). The contract is in zorn_store.h.
 *
 * The journal holds one JSON object per line with a strictly increasing "seq"
 * and a "type". The seq is the store's own counter over every record: the
 * host numbers its history after it reserves a generation, so the two cannot
 * share one sequence without host changes.
 *   reserve     {gen}                             a generation number is consumed
 *   commit      {gen, parent, transition, ...}    commit_id is its seq
 *   checkpoint  {commit, gen, tick, bytes, reason} file checkpoints/<seq>.zornstate
 *   attempt     a rejected or rolled-back patch or rollback (history fields)
 *   exec        a successful exec with its source (history fields)
 *   fault       a fault that parked the cell
 * A commit that binds a result checkpoint carries "checkpoint":{"bytes":N};
 * its file is checkpoints/<commit seq>.zornstate. */
#include "zorn_store.h"
#include "zorn_native.h"
#include "zorn_platform.h"
#include "zorn_reflect.h"
#include "zorn_rt.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

enum { HEX = 64, MAX_RECORD = ZORN_JSON_MAX_INPUT - 1 };

/* ==== Records =============================================================== */

typedef enum { R_RESERVE, R_COMMIT, R_CHECKPOINT, R_ATTEMPT, R_EXEC, R_FAULT } rtype_t;

typedef struct record {
    rtype_t type;
    uint64_t seq, gen, tick;
    int64_t time_ms;
    bool has_gen;
    /* commit */
    zorn_host_transition_t transition;
    bool has_parent, has_target, has_base, has_ckpt, migrated;
    uint64_t parent, target, ckpt_bytes, discarded;
    uint32_t probation;
    char artifact[HEX + 1], ir_hash[HEX + 1], base_ir_hash[HEX + 1], state_hash[HEX + 1];
    char **grants;
    uint32_t grant_count;
    char *note;
    /* checkpoint */
    uint64_t commit, bytes;
    char reason[16];
    bool retired; /* file removed by retention */
    /* attempt, exec, fault: the journal line, re-emitted by history */
    char *line;
} record_t;

typedef struct warning {
    const char *kind, *code; /* static */
    uint64_t seq;
    char *message;
} warning_t;

struct zorn_store {
    char *dir, *journal_path, *artifacts_dir, *checkpoints_dir;
    int lock_fd, journal_fd;
    uint64_t journal_size; /* bytes of complete records */
    uint64_t torn_bytes;   /* unterminated tail after journal_size, until repaired */
    record_t *recs;
    size_t nrecs, cap;
    size_t head; /* index of the active commit; SIZE_MAX: none */
    uint64_t next_seq, max_gen;
    uint64_t history_entries, history_last_seq;
    bool restore, broken, is_new, pending_gen;
    uint64_t checkpoint_every;
    uint32_t keep, deadline_ms;
    size_t mem_limit;
    const char *target;
    char *artifact_so; /* the stored head artifact handed to the host */
    zorn_store_fault_fn fault_fn;
    void *fault_user;
    zorn_host_t *host;
    /* The newest state anchor of this process; mutated: the live state changed
     * since then without its tick changing (exec, a trap). */
    uint64_t anchor_commit, anchor_tick;
    bool mutated, restart_anchor;
    struct {
        bool restored, reinitialized, has_anchor;
        uint64_t anchor_seq, anchor_commit, anchor_tick, skipped_ticks, tick, gen;
        uint64_t *replayed;
        size_t nreplayed;
        size_t *skipped_exec;
        size_t nskipped;
        warning_t *warnings;
        size_t nwarnings;
    } rep;
};

/* ==== Small helpers ========================================================= */

static bool failf(zorn_host_error_t *err, const char *code, const char *fmt, ...)
    __attribute__((format(printf, 3, 4)));
static bool failf(zorn_host_error_t *err, const char *code, const char *fmt, ...)
{
    char buf[256];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    if (err) zorn_host_error_set(err, code, "%s", buf);
    return false;
}

static char *fmt_alloc(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static char *fmt_alloc(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (n < 0) return NULL;
    char *p = malloc((size_t)n + 1);
    if (!p) return NULL;
    va_start(ap, fmt);
    vsnprintf(p, (size_t)n + 1, fmt, ap);
    va_end(ap);
    return p;
}

static bool is_hex64(const char *s)
{
    if (!s) return false;
    for (int i = 0; i < HEX; i++)
        if (!((s[i] >= '0' && s[i] <= '9') || (s[i] >= 'a' && s[i] <= 'f'))) return false;
    return s[HEX] == '\0';
}

static bool ident_char(char c, bool first)
{
    return c == '_' || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (!first && c >= '0' && c <= '9');
}

static bool valid_ident(const char *s)
{
    if (!s || !ident_char(*s, true)) return false;
    while (*++s)
        if (!ident_char(*s, false)) return false;
    return true;
}

static int64_t wall_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static bool grow(void **items, size_t *cap, size_t need, size_t size)
{
    if (need <= *cap) return true;
    size_t n = *cap ? *cap : 8;
    while (n < need) n *= 2;
    void *p = realloc(*items, n * size);
    if (!p) return false;
    *items = p;
    *cap = n;
    return true;
}

static void warn_stderr(const char *what, const zorn_host_error_t *err)
{
    fprintf(stderr, "zorn-host: store: %s: %s: %s\n", what, err->code ? err->code : "E_STORE_WRITE",
            err->message);
}

static bool same_set(const char *const *a, uint32_t na, char *const *b, uint32_t nb)
{
    for (int pass = 0; pass < 2; pass++) {
        const char *const *x = pass ? (const char *const *)b : a;
        const char *const *y = pass ? a : (const char *const *)b;
        uint32_t nx = pass ? nb : na, ny = pass ? na : nb;
        for (uint32_t i = 0; i < nx; i++) {
            bool found = false;
            for (uint32_t k = 0; k < ny && !found; k++) found = strcmp(x[i], y[k]) == 0;
            if (!found) return false;
        }
    }
    return true;
}

/* ==== Failure injection (tests) ============================================= */

static int fault(zorn_store_t *s, const char *point)
{
    return s && s->fault_fn ? s->fault_fn(s->fault_user, point) : ZORN_STORE_PROCEED;
}

/* inject() before a durable step: ZORN_STORE_FAIL skips it and fails. after():
 * ZORN_STORE_FAIL_AFTER lets it run and then fails. */
static bool inject(zorn_store_t *s, const char *point, int *mode)
{
    *mode = fault(s, point);
    if (*mode != ZORN_STORE_FAIL) return true;
    errno = EIO;
    return false;
}

static bool after(int mode, bool ok)
{
    if (ok && mode == ZORN_STORE_FAIL_AFTER) {
        errno = EIO;
        return false;
    }
    return ok;
}

void zorn_store_set_fault_hook(zorn_store_t *s, zorn_store_fault_fn fn, void *user)
{
    s->fault_fn = fn;
    s->fault_user = user;
}

/* ==== Files ================================================================= */

static bool write_all(int fd, const void *buf, size_t len)
{
    const unsigned char *p = buf;
    while (len) {
        ssize_t n = write(fd, p, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            if (n == 0) errno = EIO;
            return false;
        }
        p += n;
        len -= (size_t)n;
    }
    return true;
}

static bool pwrite_all(int fd, const char *p, size_t len, uint64_t off, size_t *done)
{
    *done = 0;
    while (*done < len) {
        ssize_t n = pwrite(fd, p + *done, len - *done, (off_t)(off + *done));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            if (n == 0) errno = EIO;
            return false;
        }
        *done += (size_t)n;
    }
    return true;
}

static ssize_t read_some(int fd, void *buf, size_t len)
{
    ssize_t n;
    do n = read(fd, buf, len);
    while (n < 0 && errno == EINTR);
    return n;
}

static bool sync_dir(const char *dir)
{
    int fd = open(dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return false;
    bool ok = fsync(fd) == 0;
    int e = errno;
    close(fd);
    errno = e;
    return ok;
}

/* Copies src to a new file dst (0600). With s, durable: under the artifact
 * fault points and synced. */
static bool copy_file(zorn_store_t *s, const char *src, const char *dst)
{
    int in = open(src, O_RDONLY | O_CLOEXEC);
    if (in < 0) return false;
    int out = open(dst, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, s ? 0600 : 0700);
    if (out < 0) {
        int e = errno;
        close(in);
        errno = e;
        return false;
    }
    int m = ZORN_STORE_PROCEED;
    bool ok = !s || inject(s, "artifact.write", &m);
    char buf[65536];
    while (ok) {
        ssize_t n = read_some(in, buf, sizeof(buf));
        if (n < 0) ok = false;
        if (n <= 0) break;
        ok = write_all(out, buf, (size_t)n);
    }
    ok = ok && after(m, true);
    if (s) ok = ok && inject(s, "artifact.sync", &m) && after(m, fsync(out) == 0);
    int e = errno;
    close(in);
    if (close(out) != 0 && ok) {
        ok = false;
        e = errno;
    }
    errno = e;
    return ok;
}

static bool write_file(zorn_store_t *s, const char *path, const char *data, size_t len)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return false;
    int m;
    bool ok = inject(s, "artifact.write", &m) && after(m, write_all(fd, data, len));
    ok = ok && inject(s, "artifact.sync", &m) && after(m, fsync(fd) == 0);
    int e = errno;
    if (close(fd) != 0 && ok) {
        ok = false;
        e = errno;
    }
    errno = e;
    return ok;
}

/* 1: equal bytes, 0: different, -1: error. b NULL compares a with data. */
static int same_content(const char *a, const char *b, const char *data, size_t len)
{
    int fa = open(a, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fa < 0) return errno == ENOENT ? 0 : -1;
    int fb = b ? open(b, O_RDONLY | O_CLOEXEC) : -1;
    struct stat sa, sb;
    int result = -1;
    if ((b && fb < 0) || fstat(fa, &sa) != 0 || (b && fstat(fb, &sb) != 0)) goto out;
    if (!S_ISREG(sa.st_mode) || (uint64_t)sa.st_size != (b ? (uint64_t)sb.st_size : (uint64_t)len)) {
        result = 0;
        goto out;
    }
    char x[16384], y[16384];
    for (size_t at = 0;;) {
        ssize_t n = read_some(fa, x, sizeof(x));
        if (n < 0) goto out;
        if (n == 0) break;
        if (b) {
            for (ssize_t got = 0; got < n;) {
                ssize_t k = read_some(fb, y + got, (size_t)(n - got));
                if (k <= 0) goto out;
                got += k;
            }
            if (memcmp(x, y, (size_t)n) != 0) {
                result = 0;
                goto out;
            }
        } else if ((size_t)n > len - at || memcmp(x, data + at, (size_t)n) != 0) {
            result = 0;
            goto out;
        }
        at += (size_t)n;
    }
    result = 1;
out:
    close(fa);
    if (fb >= 0) close(fb);
    return result;
}

static bool sha256_file(const char *path, char hex[HEX + 1])
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    zorn_sha256_t h;
    zorn_sha256_init(&h);
    char buf[65536];
    ssize_t n;
    while ((n = read_some(fd, buf, sizeof(buf))) > 0) zorn_sha256_update(&h, buf, (size_t)n);
    int e = errno;
    close(fd);
    if (n < 0) {
        errno = e;
        return false;
    }
    unsigned char d[32];
    zorn_sha256_final(&h, d);
    zorn_sha256_hex(d, hex);
    return true;
}

/* Removes a staging directory and its files (one level). */
static void remove_flat_dir(const char *dir)
{
    DIR *d = opendir(dir);
    if (d) {
        for (struct dirent *e; (e = readdir(d));) {
            if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
            char *p = fmt_alloc("%s/%s", dir, e->d_name);
            if (p) unlink(p);
            free(p);
        }
        closedir(d);
    }
    rmdir(dir);
}

/* Removes the temporary leftovers of an interrupted publication (unreferenced). */
static void remove_temporaries(const char *dir, bool dirs)
{
    DIR *d = opendir(dir);
    if (!d) return;
    for (struct dirent *e; (e = readdir(d));) {
        if (strncmp(e->d_name, ".tmp-", 5) != 0) continue;
        char *p = fmt_alloc("%s/%s", dir, e->d_name);
        if (p && dirs) remove_flat_dir(p);
        else if (p) unlink(p);
        free(p);
    }
    closedir(d);
}

static char *ckpt_path(const zorn_store_t *s, uint64_t seq)
{
    return fmt_alloc("%s/%llu.zornstate", s->checkpoints_dir, (unsigned long long)seq);
}

/* ==== JSON helpers ========================================================== */

static bool kv_str(zorn_json_t *j, const char *k, const char *v)
{
    return zorn_json_key(j, k) && (v ? zorn_json_string(j, v) : zorn_json_null(j));
}
static bool kv_u64(zorn_json_t *j, const char *k, uint64_t v) { return zorn_json_key(j, k) && zorn_json_u64(j, v); }
static bool kv_i64(zorn_json_t *j, const char *k, int64_t v) { return zorn_json_key(j, k) && zorn_json_i64(j, v); }
static bool kv_bool(zorn_json_t *j, const char *k, bool v) { return zorn_json_key(j, k) && zorn_json_bool(j, v); }
static bool kv_opt_u64(zorn_json_t *j, const char *k, bool has, uint64_t v)
{
    return zorn_json_key(j, k) && (has ? zorn_json_u64(j, v) : zorn_json_null(j));
}

static bool copy_json(zorn_json_t *w, const zorn_json_doc_t *doc, const zorn_json_value_t *v)
{
    size_t len = 0;
    const char *str;
    bool b = false, ok;
    int64_t i = 0;
    uint64_t u = 0;
    double f = 0;
    switch (zorn_json_kind(v)) {
    case ZORN_JSON_NULL: return zorn_json_null(w);
    case ZORN_JSON_BOOL: return zorn_json_get_bool(v, &b) && zorn_json_bool(w, b);
    case ZORN_JSON_I64: return zorn_json_get_i64(v, &i) && zorn_json_i64(w, i);
    case ZORN_JSON_U64: return zorn_json_get_u64(v, &u) && zorn_json_u64(w, u);
    case ZORN_JSON_F64: return zorn_json_get_f64(v, &f) && zorn_json_f64(w, f);
    case ZORN_JSON_STRING:
        str = zorn_json_get_string(doc, v, &len);
        return str && zorn_json_string_n(w, str, len);
    case ZORN_JSON_ARRAY:
        ok = zorn_json_array_begin(w);
        for (const zorn_json_value_t *c = zorn_json_first(v); ok && c; c = zorn_json_next(v, c)) ok = copy_json(w, doc, c);
        return ok && zorn_json_array_end(w);
    case ZORN_JSON_OBJECT:
        ok = zorn_json_object_begin(w);
        for (const zorn_json_value_t *c = zorn_json_first(v); ok && c; c = zorn_json_next(v, c)) {
            str = zorn_json_get_key(doc, c, &len);
            ok = str && zorn_json_key_n(w, str, len) && copy_json(w, doc, c);
        }
        return ok && zorn_json_object_end(w);
    default: return false;
    }
}

static const char *get_str(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key)
{
    size_t len = 0;
    const char *s = zorn_json_get_string(doc, zorn_json_get(doc, o, key), &len);
    return s && strlen(s) == len ? s : NULL;
}

static bool get_u64(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, uint64_t *out)
{
    return zorn_json_get_u64(zorn_json_get(doc, o, key), out);
}

/* null: has = false; an integer: has = true; anything else (or absent) fails. */
static bool get_opt_u64(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, bool *has,
                        uint64_t *out)
{
    const zorn_json_value_t *v = zorn_json_get(doc, o, key);
    *has = false;
    if (zorn_json_kind(v) == ZORN_JSON_NULL) return true;
    *has = true;
    return zorn_json_get_u64(v, out);
}

static bool get_hash(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, char out[HEX + 1])
{
    const char *s = get_str(doc, o, key);
    if (!is_hex64(s)) return false;
    memcpy(out, s, HEX + 1);
    return true;
}

static bool rec_begin(zorn_json_t *j, uint64_t seq, const char *type, int64_t time_ms)
{
    return zorn_json_object_begin(j) && kv_u64(j, "seq", seq) && kv_str(j, "type", type) &&
           kv_i64(j, "time", time_ms);
}

/* ==== Record parsing and validation ======================================== */

static void record_free(record_t *r)
{
    for (uint32_t i = 0; i < r->grant_count; i++) free(r->grants[i]);
    free(r->grants);
    free(r->note);
    free(r->line);
    memset(r, 0, sizeof(*r));
}

static bool parse_transition(const char *s, zorn_host_transition_t *out)
{
    static const zorn_host_transition_t all[] = {ZORN_HOST_TR_START, ZORN_HOST_TR_PATCH, ZORN_HOST_TR_ROLLBACK_CODE,
                                               ZORN_HOST_TR_ROLLBACK_SNAPSHOT};
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++)
        if (strcmp(s, zorn_host_transition_name(all[i])) == 0) {
            *out = all[i];
            return true;
        }
    return false;
}

static bool is_rollback(zorn_host_transition_t t)
{
    return t == ZORN_HOST_TR_ROLLBACK_CODE || t == ZORN_HOST_TR_ROLLBACK_SNAPSHOT;
}

static const char *parse_commit(const zorn_json_doc_t *doc, const zorn_json_value_t *o, record_t *r)
{
    const char *tr = get_str(doc, o, "transition");
    if (!tr || !parse_transition(tr, &r->transition)) return "unknown transition";
    if (!get_u64(doc, o, "gen", &r->gen) || !r->gen) return "invalid generation";
    r->has_gen = true;
    if (!get_opt_u64(doc, o, "parent", &r->has_parent, &r->parent)) return "invalid parent";
    if (!get_opt_u64(doc, o, "target", &r->has_target, &r->target)) return "invalid rollback target";
    if (!get_hash(doc, o, "artifact", r->artifact) || !get_hash(doc, o, "ir_hash", r->ir_hash) ||
        !get_hash(doc, o, "state_type_hash", r->state_hash))
        return "invalid artifact, ir_hash or state_type_hash";
    const zorn_json_value_t *base = zorn_json_get(doc, o, "base_ir_hash");
    if (zorn_json_kind(base) != ZORN_JSON_NULL) {
        if (!get_hash(doc, o, "base_ir_hash", r->base_ir_hash)) return "invalid base_ir_hash";
        r->has_base = true;
    }
    uint64_t probation;
    if (!get_u64(doc, o, "tick", &r->tick) || !get_u64(doc, o, "probation_ticks", &probation) ||
        probation > UINT32_MAX || !get_u64(doc, o, "discarded_ticks", &r->discarded) ||
        !zorn_json_get_bool(zorn_json_get(doc, o, "migrated"), &r->migrated))
        return "invalid tick, probation_ticks, discarded_ticks or migrated";
    r->probation = (uint32_t)probation;
    const char *note = get_str(doc, o, "note");
    if (!note) return "invalid note";
    if (!(r->note = strdup(note))) return "out of memory";
    const zorn_json_value_t *g = zorn_json_get(doc, o, "grants");
    if (zorn_json_kind(g) != ZORN_JSON_ARRAY) return "invalid grants";
    for (const zorn_json_value_t *c = zorn_json_first(g); c; c = zorn_json_next(g, c)) {
        size_t len = 0;
        const char *cap = zorn_json_get_string(doc, c, &len);
        if (!cap || !len || strlen(cap) != len || r->grant_count == 1024) return "invalid grant";
        char **n = realloc(r->grants, (r->grant_count + 1) * sizeof(*n));
        if (!n) return "out of memory";
        r->grants = n;
        if (!(r->grants[r->grant_count] = strdup(cap))) return "out of memory";
        r->grant_count++;
    }
    const zorn_json_value_t *ck = zorn_json_get(doc, o, "checkpoint");
    if (zorn_json_kind(ck) == ZORN_JSON_OBJECT) {
        if (!get_u64(doc, ck, "bytes", &r->ckpt_bytes)) return "invalid checkpoint reference";
        r->has_ckpt = true;
    } else if (zorn_json_kind(ck) != ZORN_JSON_NULL) {
        return "invalid checkpoint reference";
    }
    return NULL;
}

/* A recorded fault object (zorn_host_fault_write): its kind names it. */
static bool is_fault_object(const zorn_json_doc_t *doc, const zorn_json_value_t *f)
{
    return zorn_json_kind(f) == ZORN_JSON_OBJECT && get_str(doc, f, "kind") != NULL;
}

static bool is_one_of(const char *s, const char *a, const char *b)
{
    return s && (strcmp(s, a) == 0 || strcmp(s, b) == 0);
}

/* A fault that parked the cell: the generation it ran on, the tick and the fault. */
static const char *parse_fault(const zorn_json_doc_t *doc, const zorn_json_value_t *o, record_t *r)
{
    if (!get_u64(doc, o, "gen", &r->gen) || !r->gen) return "invalid generation";
    r->has_gen = true;
    if (!get_u64(doc, o, "tick", &r->tick)) return "invalid tick";
    if (!is_fault_object(doc, zorn_json_get(doc, o, "fault"))) return "invalid fault";
    return NULL;
}

/* An attempt or exec record carries the history fields of DESIGN.md §7.6 as
 * journal_entry writes them; history re-emits the line, so every field it
 * presents must be present and well formed. A rejected attempt never reached a
 * generation (gen null); a rolled-back attempt names its reserved generation;
 * an exec names the generation it ran on and its source. */
static const char *parse_history_event(const zorn_json_doc_t *doc, const zorn_json_value_t *o, record_t *r)
{
    bool exec = r->type == R_EXEC;
    const char *kind = get_str(doc, o, "kind"), *status = get_str(doc, o, "status");
    if (exec ? !kind || strcmp(kind, "exec") != 0 : !is_one_of(kind, "patch", "rollback")) return "invalid kind";
    if (exec ? !status || strcmp(status, "applied") != 0 : !is_one_of(status, "rejected", "rolled_back"))
        return "invalid status";
    bool rejected = !exec && strcmp(status, "rejected") == 0;
    if (!get_opt_u64(doc, o, "gen", &r->has_gen, &r->gen) || (r->has_gen && !r->gen) || r->has_gen == rejected)
        return "invalid generation";
    /* A rejected candidate may never have loaded: its ir_hash is the client's claim. */
    const char *ir = get_str(doc, o, "ir_hash");
    if (!ir || (!rejected && !is_hex64(ir))) return "invalid ir_hash";
    /* ... and a candidate that never loaded has no state type. */
    bool no_state = rejected && zorn_json_kind(zorn_json_get(doc, o, "state_type_hash")) == ZORN_JSON_NULL;
    if (!no_state && !is_hex64(get_str(doc, o, "state_type_hash"))) return "invalid state_type_hash";
    bool has_parent;
    uint64_t parent;
    if (!get_opt_u64(doc, o, "parent_gen", &has_parent, &parent) || (has_parent && !parent) ||
        (!exec && !has_parent))
        return "invalid parent_gen";
    if (!get_str(doc, o, "note")) return "invalid note";
    if (!get_u64(doc, o, "tick", &r->tick)) return "invalid tick";
    uint64_t u;
    bool b;
    if (!exec) {
        if (!get_u64(doc, o, "probation_ticks", &u) || u > UINT32_MAX ||
            !zorn_json_get_bool(zorn_json_get(doc, o, "migrated"), &b))
            return "invalid probation_ticks or migrated";
        const char *mode = get_str(doc, o, "mode");
        bool rollback = strcmp(kind, "rollback") == 0;
        if (rollback ? !is_one_of(mode, "code", "snapshot") : zorn_json_get(doc, o, "mode") != NULL)
            return "invalid mode";
        if (rollback ? !get_u64(doc, o, "target_gen", &u) || !u : zorn_json_get(doc, o, "target_gen") != NULL)
            return "invalid target_gen";
        if (rollback && strcmp(mode, "snapshot") == 0 ? !get_u64(doc, o, "discarded_ticks", &u)
                                                      : zorn_json_get(doc, o, "discarded_ticks") != NULL)
            return "invalid discarded_ticks";
    }
    const zorn_json_value_t *v = zorn_json_get(doc, o, "source");
    if (exec ? !get_str(doc, o, "source") : v != NULL) return "invalid source";
    v = zorn_json_get(doc, o, "source_truncated");
    if (v && (!exec || !zorn_json_get_bool(v, &b))) return "invalid source_truncated";
    v = zorn_json_get(doc, o, "grant");
    if (v) {
        if (zorn_json_kind(v) != ZORN_JSON_ARRAY) return "invalid grant";
        for (const zorn_json_value_t *c = zorn_json_first(v); c; c = zorn_json_next(v, c)) {
            size_t len = 0;
            const char *cap = zorn_json_get_string(doc, c, &len);
            if (!cap || strlen(cap) != len) return "invalid grant";
        }
    }
    if (zorn_json_get(doc, o, "error") && !get_str(doc, o, "error")) return "invalid error";
    v = zorn_json_get(doc, o, "fault");
    if (v && !is_fault_object(doc, v)) return "invalid fault";
    return NULL;
}

static const char *const reasons[] = {"request", "periodic", "shutdown", "restart", "fault-restore"};

static const char *parse_body(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *type,
                              const char *line, size_t len, record_t *r)
{
    if (strcmp(type, "reserve") == 0) {
        r->type = R_RESERVE;
        r->has_gen = true;
        return get_u64(doc, o, "gen", &r->gen) && r->gen ? NULL : "invalid generation";
    }
    if (strcmp(type, "commit") == 0) {
        r->type = R_COMMIT;
        return parse_commit(doc, o, r);
    }
    if (strcmp(type, "checkpoint") == 0) {
        r->type = R_CHECKPOINT;
        const char *reason = get_str(doc, o, "reason");
        if (!get_u64(doc, o, "commit", &r->commit) || !get_u64(doc, o, "gen", &r->gen) ||
            !get_u64(doc, o, "tick", &r->tick) || !get_u64(doc, o, "bytes", &r->bytes) || !reason)
            return "invalid checkpoint record";
        bool known = false;
        for (size_t i = 0; i < sizeof(reasons) / sizeof(reasons[0]) && !known; i++) known = !strcmp(reason, reasons[i]);
        if (!known) return "unknown checkpoint reason";
        snprintf(r->reason, sizeof(r->reason), "%s", reason);
        r->has_gen = true;
        return NULL;
    }
    if (!strcmp(type, "attempt") || !strcmp(type, "exec") || !strcmp(type, "fault")) {
        r->type = !strcmp(type, "attempt") ? R_ATTEMPT : !strcmp(type, "exec") ? R_EXEC : R_FAULT;
        const char *why = r->type == R_FAULT ? parse_fault(doc, o, r) : parse_history_event(doc, o, r);
        if (why) return why;
        if (!(r->line = strndup(line, len))) return "out of memory";
        return NULL;
    }
    return "unknown record type";
}

static bool get_time(const zorn_json_value_t *v, int64_t *out)
{
    uint64_t u;
    if (zorn_json_get_i64(v, out)) return true;
    if (!zorn_json_get_u64(v, &u) || u > INT64_MAX) return false;
    *out = (int64_t)u;
    return true;
}

/* Parses one terminated journal line (without its newline). */
static const char *parse_record(const char *line, size_t len, record_t *out)
{
    memset(out, 0, sizeof(*out));
    if (!len) return "empty line";
    if (len > MAX_RECORD) return "record too long";
    zorn_json_doc_t doc = {0};
    zorn_json_error_t error;
    if (!zorn_json_parse(&doc, line, len, &error)) return error.message;
    const zorn_json_value_t *o = zorn_json_root(&doc);
    const char *why = NULL, *type = get_str(&doc, o, "type");
    if (zorn_json_kind(o) != ZORN_JSON_OBJECT) why = "not an object";
    else if (!get_u64(&doc, o, "seq", &out->seq) || !out->seq) why = "invalid seq";
    else if (!type) why = "missing type";
    else if (!get_time(zorn_json_get(&doc, o, "time"), &out->time_ms)) why = "invalid time";
    else why = parse_body(&doc, o, type, line, len, out);
    zorn_json_doc_destroy(&doc);
    if (why) record_free(out);
    return why;
}

static size_t find_seq(const zorn_store_t *s, uint64_t seq)
{
    size_t lo = 0, hi = s->nrecs;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (s->recs[mid].seq < seq) lo = mid + 1;
        else hi = mid;
    }
    return lo < s->nrecs && s->recs[lo].seq == seq ? lo : SIZE_MAX;
}

static const record_t *commit_at(const zorn_store_t *s, uint64_t seq)
{
    size_t i = find_seq(s, seq);
    return i != SIZE_MAX && s->recs[i].type == R_COMMIT ? &s->recs[i] : NULL;
}

static bool is_history_record(rtype_t type)
{
    return type == R_COMMIT || type == R_ATTEMPT || type == R_EXEC;
}

static void store_history_summary(void *user, uint64_t *entries, uint64_t *last_seq)
{
    const zorn_store_t *s = user;
    *entries = s->history_entries;
    *last_seq = s->history_last_seq;
}

static size_t commit_by_gen(const zorn_store_t *s, uint64_t gen)
{
    for (size_t i = s->nrecs; i-- > 0;)
        if (s->recs[i].type == R_COMMIT && s->recs[i].gen == gen) return i;
    return SIZE_MAX;
}

/* Checks a parsed record against the journal before it. */
static const char *validate_record(const zorn_store_t *s, const record_t *r)
{
    if (s->nrecs && r->seq <= s->recs[s->nrecs - 1].seq) return "sequence number does not increase";
    if (r->type == R_RESERVE)
        return r->gen > s->max_gen ? NULL : "generation reservation does not increase";
    if ((r->type == R_COMMIT || (r->type == R_ATTEMPT && r->has_gen)) &&
        (!s->pending_gen || r->gen != s->max_gen)) return "no matching generation reservation";
    const record_t *head = s->head == SIZE_MAX ? NULL : &s->recs[s->head];
    if (r->type == R_COMMIT) {
        if (!head && (r->has_parent || r->transition != ZORN_HOST_TR_START))
            return "the first commit must be a start without a parent";
        if (head && r->transition == ZORN_HOST_TR_START) return "a second start commit";
        if (head && (!r->has_parent || r->parent != head->seq)) return "broken parentage";
        if (head && r->gen <= head->gen) return "generation does not increase";
        if ((r->transition == ZORN_HOST_TR_START || r->transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT) && !r->has_ckpt)
            return "a start or snapshot rollback needs its result checkpoint";
        if (is_rollback(r->transition) != r->has_target) return "rollback target mismatch";
        if (r->has_target && !commit_at(s, r->target)) return "unknown rollback target";
    } else if (r->type == R_CHECKPOINT) {
        if (!head || r->commit != head->seq || r->gen != head->gen)
            return "checkpoint is not bound to the active commit";
    } else {
        if (!head) return "a history event before the root commit";
        if ((r->type == R_FAULT || r->type == R_EXEC) && r->gen != head->gen)
            return "the event does not name the active generation";
    }
    return NULL;
}

/* Everything that can allocate or reject a record happens before publication. */
static const char *stage_record(zorn_store_t *s, const char *line, size_t len, record_t *r)
{
    const char *why = parse_record(line, len, r);
    if (why) return why;
    why = validate_record(s, r);
    if (!why && !grow((void **)&s->recs, &s->cap, s->nrecs + 1, sizeof(*s->recs))) why = "out of memory";
    if (why) record_free(r);
    return why;
}

/* Appends a validated record to memory (ownership of its strings passes). */
static void absorb(zorn_store_t *s, record_t *r)
{
    s->recs[s->nrecs] = *r;
    if (r->type == R_COMMIT) s->head = s->nrecs;
    s->nrecs++;
    if (is_history_record(r->type)) {
        s->history_entries++;
        s->history_last_seq = r->seq;
    }
    s->next_seq = r->seq + 1;
    if (r->type == R_RESERVE) {
        s->max_gen = r->gen;
        s->pending_gen = true;
    } else if (r->type == R_COMMIT || (r->type == R_ATTEMPT && r->has_gen)) s->pending_gen = false;
    memset(r, 0, sizeof(*r));
}

/* ==== Journal ============================================================== */

typedef enum { J_OK, J_VETO, J_UNCERTAIN } jresult_t;

static void writer_stopped(zorn_host_error_t *err)
{
    failf(err, "E_STORE_WRITE",
          "the store writer stopped after an uncertain journal write; restart the host to recover the journal");
    if (err) zorn_host_error_bool(err, "writer_stopped", true);
}

/* The record may survive: stop the writer and, once attached, the service
 * (DESIGN.md §7.8). Before attach the host decides itself (a failed start). */
static jresult_t uncertain(zorn_store_t *s)
{
    s->broken = true;
    if (s->host) zorn_host_stop_service(s->host);
    return J_UNCERTAIN;
}

/* Appends one record and syncs (DESIGN.md §7.8 "Publication"). J_VETO: the
 * record is definitely absent. J_UNCERTAIN: it may survive; the writer and the
 * service stop. */
static jresult_t write_record(zorn_store_t *s, const char *data, size_t len, zorn_host_error_t *err)
{
    char *line = malloc(len + 1);
    if (!line) {
        failf(err, "E_OOM", "cannot encode the journal record");
        return J_VETO;
    }
    memcpy(line, data, len);
    line[len] = '\n';
    int mode = fault(s, "journal.append");
    bool torn = fault(s, "journal.torn") == ZORN_STORE_FAIL;
    size_t done = 0;
    bool wrote = mode != ZORN_STORE_FAIL && pwrite_all(s->journal_fd, line, torn ? (len + 1) / 2 : len + 1,
                                                     s->journal_size, &done) && !torn;
    int e = mode == ZORN_STORE_FAIL || torn ? EIO : errno;
    free(line);
    if (!wrote) {
        failf(err, "E_STORE_WRITE", "cannot append to the journal: %s", strerror(e));
        if (done) {
            /* An unterminated line is never a record; repair it before any later append. */
            bool repaired = fault(s, "journal.repair") == ZORN_STORE_PROCEED &&
                            ftruncate(s->journal_fd, (off_t)s->journal_size) == 0 && fsync(s->journal_fd) == 0;
            if (!repaired) s->broken = true;
        }
        return J_VETO;
    }
    if (mode == ZORN_STORE_FAIL_AFTER) {
        failf(err, "E_STORE_WRITE", "the journal append reported a failure after writing the record");
        if (err) zorn_host_error_bool(err, "indeterminate", true);
        return uncertain(s);
    }
    int sm = fault(s, "journal.sync");
    if (sm == ZORN_STORE_FAIL || fsync(s->journal_fd) != 0 || sm == ZORN_STORE_FAIL_AFTER) {
        failf(err, "E_STORE_WRITE", "the journal sync failed; whether the record is durable is unknown");
        if (err) zorn_host_error_bool(err, "indeterminate", true);
        return uncertain(s);
    }
    s->journal_size += len + 1;
    return J_OK;
}

static jresult_t journal_append(zorn_store_t *s, const zorn_json_t *rec, zorn_host_error_t *err)
{
    if (s->broken) {
        writer_stopped(err);
        return J_VETO;
    }
    const char *data = zorn_json_data(rec);
    size_t len = zorn_json_size(rec);
    if (!data || len > MAX_RECORD) {
        failf(err, data ? "E_STORE_WRITE" : "E_OOM", "cannot encode the journal record");
        return J_VETO;
    }
    record_t staged;
    const char *why = stage_record(s, data, len, &staged);
    if (why) {
        failf(err, !strcmp(why, "out of memory") ? "E_OOM" : "E_STORE_WRITE", "cannot stage the journal record: %s", why);
        return J_VETO;
    }
    jresult_t result = write_record(s, data, len, err);
    if (result == J_OK) absorb(s, &staged);
    else record_free(&staged);
    return result;
}

/* The HEAD cache: a synced temporary file renamed into place. It never vetoes. */
static bool head_write(zorn_store_t *s, uint64_t commit_id)
{
    char *tmp = fmt_alloc("%s/HEAD.tmp", s->dir), *final = fmt_alloc("%s/HEAD", s->dir);
    char text[32];
    int n = snprintf(text, sizeof(text), "%llu\n", (unsigned long long)commit_id);
    bool ok = tmp && final;
    if (ok) unlink(tmp);
    int fd = ok ? open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600) : -1;
    int m;
    ok = fd >= 0 && inject(s, "head.write", &m) && after(m, write_all(fd, text, (size_t)n));
    ok = ok && inject(s, "head.sync", &m) && after(m, fsync(fd) == 0);
    if (fd >= 0 && close(fd) != 0) ok = false;
    ok = ok && inject(s, "head.rename", &m) && after(m, rename(tmp, final) == 0);
    ok = ok && inject(s, "head.dirsync", &m) && after(m, sync_dir(s->dir));
    if (!ok && tmp) unlink(tmp);
    free(tmp);
    free(final);
    return ok;
}

static void add_warning(zorn_store_t *s, const char *kind, const char *code, uint64_t seq, const char *fmt, ...)
    __attribute__((format(printf, 5, 6)));
static void add_warning(zorn_store_t *s, const char *kind, const char *code, uint64_t seq, const char *fmt, ...)
{
    char buf[256];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    size_t cap = s->rep.nwarnings;
    if (s->rep.nwarnings >= 64 ||
        !grow((void **)&s->rep.warnings, &cap, s->rep.nwarnings + 1, sizeof(*s->rep.warnings)))
        return;
    /* grow() rounds up; keep the exact count. */
    warning_t *w = &s->rep.warnings[s->rep.nwarnings];
    *w = (warning_t){.kind = kind, .code = code, .seq = seq, .message = strdup(buf)};
    if (w->message) s->rep.nwarnings++;
}

/* Reads and validates the journal under the lock; repair_journal removes an
 * unterminated tail later. */
static bool load_journal(zorn_store_t *s, zorn_host_error_t *err)
{
    struct stat st;
    if (fstat(s->journal_fd, &st) != 0 || !S_ISREG(st.st_mode))
        return failf(err, "E_STORE_CORRUPT", "the journal is not a regular file");
    size_t n = (size_t)st.st_size, got = 0;
    if ((uint64_t)st.st_size != (uint64_t)n) return failf(err, "E_OOM", "the journal is too large");
    char *buf = malloc(n ? n : 1);
    if (!buf) return failf(err, "E_OOM", "cannot read the journal");
    while (got < n) {
        ssize_t k = pread(s->journal_fd, buf + got, n - got, (off_t)got);
        if (k < 0 && errno == EINTR) continue;
        if (k <= 0) {
            free(buf);
            return failf(err, "E_STORE_CORRUPT", "cannot read the journal: %s", k ? strerror(errno) : "short read");
        }
        got += (size_t)k;
    }
    size_t start = 0, line_no = 0;
    for (size_t i = 0; i < n; i++) {
        if (buf[i] != '\n') continue;
        line_no++;
        record_t r;
        const char *why = stage_record(s, buf + start, i - start, &r);
        if (why) {
            free(buf);
            if (!strcmp(why, "out of memory")) return failf(err, "E_OOM", "cannot hold the journal");
            failf(err, "E_STORE_CORRUPT", "journal record %zu is invalid: %s", line_no, why);
            zorn_host_error_u64(err, "line", line_no);
            zorn_host_error_u64(err, "offset", start);
            zorn_host_error_str(err, "journal", s->journal_path);
            return false;
        }
        absorb(s, &r);
        start = i + 1;
    }
    free(buf);
    s->journal_size = start;
    s->torn_bytes = n - start;
    return true;
}

/* A complete line can survive an uncertain append without being durable. Sync
 * the validated prefix under the lock before HEAD or the service can expose it. */
static bool repair_journal(zorn_store_t *s, zorn_host_error_t *err)
{
    if (!s->journal_size && !s->torn_bytes) return true;
    if (s->torn_bytes && ftruncate(s->journal_fd, (off_t)s->journal_size) != 0)
        return failf(err, "E_STORE_WRITE", "cannot truncate the unterminated journal tail: %s", strerror(errno));
    int m;
    if (!inject(s, "journal.reopen.sync", &m) || !after(m, fsync(s->journal_fd) == 0))
        return failf(err, "E_STORE_WRITE", "cannot sync the recovered journal: %s", strerror(errno));
    if (!s->torn_bytes) return true;
    add_warning(s, "torn_tail", NULL, 0, "removed %llu bytes of an unterminated last journal line",
                (unsigned long long)s->torn_bytes);
    s->torn_bytes = 0;
    return true;
}

static void head_check(zorn_store_t *s)
{
    char *path = fmt_alloc("%s/HEAD", s->dir);
    if (!path) return;
    char text[32] = {0};
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    ssize_t n = fd >= 0 ? read_some(fd, text, sizeof(text) - 1) : -1;
    if (fd >= 0) close(fd);
    if (s->head == SIZE_MAX) {
        if (fd >= 0 && unlink(path) == 0) sync_dir(s->dir);
        free(path);
        return;
    }
    uint64_t want = s->recs[s->head].seq, have = 0;
    bool valid = n > 1 && text[n - 1] == '\n';
    for (ssize_t i = 0; valid && i < n - 1; i++) {
        valid = text[i] >= '0' && text[i] <= '9' && have <= (UINT64_MAX - 9) / 10;
        have = have * 10 + (uint64_t)(text[i] - '0');
    }
    if (!valid || have != want) {
        if (head_write(s, want)) add_warning(s, "head_rebuilt", NULL, want, "rebuilt the HEAD cache from the journal");
        else add_warning(s, "head_stale", NULL, want, "the HEAD cache is stale and could not be rebuilt");
    }
    free(path);
}

/* ==== Opening ============================================================== */

typedef const zorn_cell_descriptor_t *(*describe_fn)(void);

/* Learns the cell name and program of a cell .so before the host exists, from
 * a private copy in the generation directory (DESIGN.md §7.9). */
static bool probe_cell(const char *so_path, const char *gen_dir, char **name, char ir[HEX + 1],
                       zorn_host_error_t *err)
{
    char *path = gen_dir ? fmt_alloc("%s/store-probe-%ld.so", gen_dir, (long)getpid()) : NULL;
    if (!path) return failf(err, "E_INIT_FAILED", "no generation directory to inspect the cell");
    unlink(path);
    if (!copy_file(NULL, so_path, path)) {
        failf(err, "E_LOAD_FAILED", "cannot copy %s into the generation directory: %s", so_path, strerror(errno));
        free(path);
        return false;
    }
    void *dl = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    const zorn_cell_descriptor_t *d = NULL;
    if (dl) {
        void *sym = dlsym(dl, ZORN_CELL_DESCRIBE_SYMBOL);
        describe_fn fn;
        memcpy(&fn, &sym, sizeof(fn));
        d = sym ? fn() : NULL;
    }
    bool ok = d && d->abi_version == ZORN_RT_ABI_VERSION &&
              (d->descriptor_size == sizeof(*d) ||
               d->descriptor_size == offsetof(zorn_cell_descriptor_t, callbacks)) &&
              valid_ident(d->cell_name) && is_hex64(d->ir_hash);
    if (ok && !d->step) {
        zorn_host_error_set(err, "E_USAGE", "--store does not apply to a run-once program");
        zorn_host_error_str(err, "flag", "--store");
        zorn_host_error_bool(err, "run_once", true);
        ok = false;
    } else if (ok && (*name = strdup(d->cell_name))) {
        memcpy(ir, d->ir_hash, HEX + 1);
    } else {
        ok = false;
    }
    if (!ok && !err->code) failf(err, "E_LOAD_FAILED", "%s does not describe a Zorn cell (%s)", so_path,
                                 dl ? "no valid descriptor" : "dlopen failed");
    if (dl) dlclose(dl);
    unlink(path);
    free(path);
    return ok;
}

static char *default_dir(const char *cell, zorn_host_error_t *err)
{
    const char *xdg = getenv("XDG_STATE_HOME"), *home = getenv("HOME");
    if (xdg && xdg[0] == '/') return fmt_alloc("%s/zorn/cells/%s", xdg, cell);
    if (home && home[0] == '/') return fmt_alloc("%s/.local/state/zorn/cells/%s", home, cell);
    failf(err, "E_USAGE", "cannot locate the default store: set XDG_STATE_HOME or HOME, or give --store DIR");
    return NULL;
}

static char *absolute(const char *dir)
{
    char *p;
    if (dir[0] == '/') {
        p = strdup(dir);
    } else {
        char cwd[4096];
        p = getcwd(cwd, sizeof(cwd)) ? fmt_alloc("%s/%s", cwd, dir) : NULL;
    }
    for (size_t n = p ? strlen(p) : 0; n > 1 && p[n - 1] == '/';) p[--n] = '\0';
    return p;
}

/* mkdir -p with 0700 for every directory created, each made durable in its
 * parent. A directory whose parent sync failed is removed again, so that a
 * retry creates and syncs it rather than finding it present. */
static bool make_dirs(zorn_store_t *s, const char *dir, zorn_host_error_t *err)
{
    char *p = strdup(dir);
    if (!p) return failf(err, "E_OOM", "cannot allocate a path");
    bool ok = true;
    for (char *q = p + 1; ok; q++) {
        if (*q != '/' && *q != '\0') continue;
        char c = *q;
        *q = '\0';
        if (mkdir(p, 0700) == 0) {
            char *slash = strrchr(p, '/');
            char keep = slash[1];
            if (slash == p) slash[1] = '\0';
            else *slash = '\0';
            int m;
            ok = inject(s, "store.mkdir.dirsync", &m) && after(m, sync_dir(p));
            int e = errno;
            if (slash == p) slash[1] = keep;
            else *slash = '/';
            if (!ok) {
                rmdir(p);
                failf(err, "E_STORE_WRITE", "cannot sync the parent of %s: %s", p, strerror(e));
            }
        } else if (errno != EEXIST) {
            ok = failf(err, "E_STORE_WRITE", "cannot create %s: %s", p, strerror(errno));
        }
        *q = c;
        if (!c) break;
    }
    free(p);
    struct stat st;
    if (ok && (stat(dir, &st) != 0 || !S_ISDIR(st.st_mode)))
        ok = failf(err, "E_STORE_WRITE", "the store %s is not a directory", dir);
    if (ok && st.st_uid != geteuid()) ok = failf(err, "E_STORE_WRITE", "the store %s belongs to another user", dir);
    if (ok && (st.st_mode & 077) && chmod(dir, 0700) != 0)
        ok = failf(err, "E_STORE_WRITE", "cannot make the store %s private: %s", dir, strerror(errno));
    return ok;
}

static bool make_subdir(zorn_store_t *s, const char *path, zorn_host_error_t *err)
{
    if (mkdir(path, 0700) == 0) {
        int m;
        if (inject(s, "store.subdir.dirsync", &m) && after(m, sync_dir(s->dir))) return true;
        int e = errno;
        rmdir(path); /* a retry creates and syncs it again */
        return failf(err, "E_STORE_WRITE", "cannot sync %s: %s", s->dir, strerror(e));
    }
    struct stat st;
    if (errno != EEXIST || lstat(path, &st) != 0 || !S_ISDIR(st.st_mode))
        return failf(err, "E_STORE_WRITE", "cannot create %s: %s", path, strerror(errno));
    return true;
}

/* Before the root commit (DESIGN.md §7.8: newly created parent entries are
 * synced before publication). An earlier open interrupted between creating an
 * entry and syncing its parent leaves the entry present but perhaps not
 * durable, and EEXIST cannot tell. Until a commit exists, sync the store itself
 * (artifacts/, checkpoints/, the journal), then the parent of the store and of
 * each ancestor, nearest first, while the entry is a directory this user owns:
 * one owned by someone else was not created by any earlier open. Fails closed. */
static bool sync_surviving_entries(zorn_store_t *s, zorn_host_error_t *err)
{
    char *p = strdup(s->dir);
    if (!p) return failf(err, "E_OOM", "cannot allocate a path");
    int m;
    bool ok = inject(s, "store.entry.dirsync", &m) && after(m, sync_dir(p));
    struct stat st;
    while (ok && p[1] && lstat(p, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == geteuid()) {
        char *slash = strrchr(p, '/');
        if (slash == p) slash[1] = '\0'; /* a top-level entry's parent is "/" */
        else *slash = '\0';
        ok = inject(s, "store.entry.dirsync", &m) && after(m, sync_dir(p));
    }
    if (!ok) failf(err, "E_STORE_WRITE", "cannot sync %s: %s", p, strerror(errno));
    free(p);
    return ok;
}

static zorn_host_store_outcome_t store_commit(void *user, zorn_host_t *host, const zorn_host_commit_t *c,
                                            zorn_host_error_t *err);
static bool store_reserve(void *user, zorn_host_t *host, uint64_t gen, zorn_host_error_t *err);
static void store_after_step(void *user, zorn_host_t *host, zorn_host_error_t *error);
static bool store_before_destroy(void *user, zorn_host_t *host, zorn_host_error_t *err);
static bool store_fault_restore(void *user, zorn_host_t *host);
static bool store_publish_fault_restore(void *user, zorn_host_t *host, const void *state, zorn_host_error_t *err);
static bool store_load_state(void *user, zorn_host_t *host, zorn_host_recovery_t *rec, zorn_host_error_t *err);
static uint64_t store_first_gen(void *user, zorn_host_t *host);
static void store_on_event(void *user, zorn_host_t *host, const zorn_host_event_t *ev);
static bool store_prepare_exec(void *user, zorn_host_t *host, const zorn_host_history_entry_t *e,
                               zorn_json_t *record, zorn_host_error_t *err);

/* The stored artifact of commit r, verified against its digest. */
static char *artifact_check(const zorn_store_t *s, const record_t *r, zorn_host_error_t *err)
{
    char *path = fmt_alloc("%s/%s/cell.so", s->artifacts_dir, r->artifact);
    char hex[HEX + 1];
    const char *why = !path ? "out of memory" : !sha256_file(path, hex) ? "it is missing or unreadable"
                      : strcmp(hex, r->artifact) != 0 ? "its bytes do not match its digest" : NULL;
    if (!why) return path;
    free(path);
    failf(err, "E_CHECKPOINT_LINEAGE_BROKEN", "artifact %s of commit %llu: %s", r->artifact,
          (unsigned long long)r->seq, why);
    zorn_host_error_u64(err, "commit_id", r->seq);
    zorn_host_error_u64(err, "gen", r->gen);
    zorn_host_error_str(err, "artifact_id", r->artifact);
    zorn_host_error_str(err, "missing", "artifact");
    return NULL;
}

zorn_store_t *zorn_store_open(const zorn_store_options_t *opts, zorn_host_config_t *cfg, zorn_host_error_t *err)
{
    zorn_store_t *s = calloc(1, sizeof(*s));
    if (!s) {
        failf(err, "E_OOM", "cannot allocate the store");
        return NULL;
    }
    s->lock_fd = s->journal_fd = -1;
    s->head = SIZE_MAX;
    s->next_seq = 1;
    s->restore = opts->restore;
    s->checkpoint_every = opts->checkpoint_every;
    s->keep = opts->keep ? opts->keep : ZORN_STORE_DEFAULT_KEEP;
    s->deadline_ms = cfg->step_deadline_ms;
    s->mem_limit = cfg->mem_limit;
    s->target = zorn_zornstate_host_target() ? zorn_zornstate_host_target() : "unknown";
    s->fault_fn = opts->fault_fn;
    s->fault_user = opts->fault_user;
    char *cell = NULL, *stored = NULL, given_ir[HEX + 1] = "";
    if (opts->cell && (cfg->so_path || !valid_ident(opts->cell))) {
        failf(err, "E_USAGE", cfg->so_path ? "--expect-cell names a stored cell: give it without a cell .so"
                                           : "--expect-cell needs a cell name ([A-Za-z_][A-Za-z0-9_]*)");
        goto fail;
    }
    if (cfg->so_path && !probe_cell(cfg->so_path, cfg->gen_dir, &cell, given_ir, err)) goto fail;
    if (opts->dir && opts->dir[0]) {
        s->dir = absolute(opts->dir);
    } else if (opts->cell) {
        if (!(s->dir = default_dir(opts->cell, err))) goto fail;
    } else {
        if (!cfg->so_path) {
            failf(err, "E_USAGE", "--store without a directory needs the cell to name its default store");
            goto fail;
        }
        if (!(s->dir = default_dir(cell, err))) goto fail;
    }
    if (!s->dir || !(s->journal_path = fmt_alloc("%s/journal.ndjson", s->dir)) ||
        !(s->artifacts_dir = fmt_alloc("%s/artifacts", s->dir)) ||
        !(s->checkpoints_dir = fmt_alloc("%s/checkpoints", s->dir))) {
        failf(err, "E_OOM", "cannot allocate the store paths");
        goto fail;
    }
    struct stat st;
    if (!cfg->so_path && stat(s->journal_path, &st) != 0) {
        failf(err, "E_TARGET_NOT_FOUND", "no stored cell in %s: give the cell .so to create it", s->dir);
        if (opts->cell) zorn_host_error_str(err, "cell_name", opts->cell);
        zorn_host_error_str(err, "store_dir", s->dir);
        goto fail;
    }
    if (!make_dirs(s, s->dir, err)) goto fail;
    char *lock = fmt_alloc("%s/lock", s->dir);
    s->lock_fd = lock ? open(lock, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600) : -1;
    free(lock);
    if (s->lock_fd < 0) {
        failf(err, "E_STORE_WRITE", "cannot open the lock of %s: %s", s->dir, strerror(errno));
        goto fail;
    }
    if (flock(s->lock_fd, LOCK_EX | LOCK_NB) != 0) {
        if (errno == EWOULDBLOCK || errno == EAGAIN)
            failf(err, "E_STORE_LOCKED", "another host holds the store %s", s->dir);
        else
            failf(err, "E_STORE_WRITE", "cannot lock the store %s: %s", s->dir, strerror(errno));
        zorn_host_error_str(err, "store_dir", s->dir);
        goto fail;
    }
    if (!make_subdir(s, s->artifacts_dir, err) || !make_subdir(s, s->checkpoints_dir, err)) goto fail;
    remove_temporaries(s->artifacts_dir, true);
    remove_temporaries(s->checkpoints_dir, false);
    bool created = stat(s->journal_path, &st) != 0;
    s->journal_fd = open(s->journal_path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (s->journal_fd < 0 || (created && !sync_dir(s->dir))) {
        failf(err, "E_STORE_WRITE", "cannot open the journal %s: %s", s->journal_path, strerror(errno));
        goto fail;
    }
    if (!load_journal(s, err)) goto fail;

    if (s->head == SIZE_MAX) {
        if (opts->cell) {
            failf(err, "E_TARGET_NOT_FOUND", "no stored cell %s: the store %s has no committed generation", opts->cell,
                  s->dir);
            zorn_host_error_str(err, "cell_name", opts->cell);
            zorn_host_error_str(err, "store_dir", s->dir);
            goto fail;
        }
        if (!cfg->so_path) {
            failf(err, "E_TARGET_NOT_FOUND", "the store %s has no committed generation: give the cell .so", s->dir);
            goto fail;
        }
        if (s->restore) {
            failf(err, "E_CHECKPOINT_LINEAGE_BROKEN",
                  "--restore needs a committed generation, and the store %s has none", s->dir);
            zorn_host_error_str(err, "missing", "root");
            goto fail;
        }
        s->is_new = true;
        cfg->store.first_gen = store_first_gen;
    } else {
        record_t *h = &s->recs[s->head];
        if (cfg->so_path) {
            if (strcmp(given_ir, h->ir_hash) != 0) {
                failf(err, "E_STORE_MISMATCH", "the given cell is not the program of the store's active commit %llu",
                      (unsigned long long)h->seq);
                zorn_host_error_str(err, "ir_hash", given_ir);
                zorn_host_error_str(err, "store_ir_hash", h->ir_hash);
                zorn_host_error_u64(err, "commit_id", h->seq);
                goto fail;
            }
        }
        if (cfg->grants_set && !same_set(cfg->grants, cfg->grant_count, h->grants, h->grant_count)) {
            failf(err, "E_STORE_MISMATCH", "the launch grants differ from the grants of the store's active commit");
            zorn_host_error_u64(err, "commit_id", h->seq);
            goto fail;
        }
        if (!(s->artifact_so = artifact_check(s, h, err))) goto fail;
        if (opts->cell) {
            /* run <cell-name> --store: the name must be the stored head's own (its verified descriptor). */
            char stored_ir[HEX + 1];
            if (!probe_cell(s->artifact_so, cfg->gen_dir, &stored, stored_ir, err)) goto fail;
            if (strcmp(stored, opts->cell) != 0) {
                failf(err, "E_STORE_MISMATCH", "the store %s holds cell %s, not %s", s->dir, stored, opts->cell);
                zorn_host_error_str(err, "cell_name", opts->cell);
                zorn_host_error_str(err, "store_cell_name", stored);
                zorn_host_error_u64(err, "commit_id", h->seq);
                zorn_host_error_str(err, "store_dir", s->dir);
                goto fail;
            }
        }
        cfg->so_path = s->artifact_so;
        cfg->grants = (const char *const *)h->grants;
        cfg->grant_count = h->grant_count;
        cfg->grants_set = true;
        cfg->store.load_state = store_load_state;
    }
    /* Every launch identity check passed: only now repair the journal tail and the HEAD cache. */
    if (s->is_new && !sync_surviving_entries(s, err)) goto fail;
    if (!repair_journal(s, err)) goto fail;
    head_check(s);
    zorn_host_observer_t obs = {.on_event = store_on_event, .user = s};
    if (!zorn_host_config_add_observer(cfg, &obs)) {
        failf(err, "E_INIT_FAILED", "too many host observers");
        goto fail;
    }
    cfg->store_dir = s->dir;
    cfg->store.reserve_gen = store_reserve;
    cfg->store.commit = store_commit;
    cfg->store.after_step = s->checkpoint_every ? store_after_step : NULL;
    cfg->store.before_destroy = store_before_destroy;
    cfg->store.fault_restore = store_fault_restore;
    cfg->store.publish_fault_restore = store_publish_fault_restore;
    cfg->store.history_summary = store_history_summary;
    cfg->store.prepare_exec = store_prepare_exec;
    cfg->store.user = s;
    free(cell);
    free(stored);
    return s;
fail:
    free(cell);
    free(stored);
    zorn_store_close(s);
    return NULL;
}

const char *zorn_store_dir(const zorn_store_t *s) { return s->dir; }

bool zorn_store_head_commit(const zorn_store_t *s, uint64_t *commit_id)
{
    if (!s || s->head == SIZE_MAX) return false;
    *commit_id = s->recs[s->head].seq;
    return true;
}

bool zorn_store_probe(const char *so_path, const char *gen_dir, char **name, char ir[65], zorn_host_error_t *err)
{
    return probe_cell(so_path, gen_dir, name, ir, err);
}

void zorn_store_close(zorn_store_t *s)
{
    if (!s) return;
    for (size_t i = 0; i < s->nrecs; i++) record_free(&s->recs[i]);
    free(s->recs);
    for (size_t i = 0; i < s->rep.nwarnings; i++) free(s->rep.warnings[i].message);
    free(s->rep.warnings);
    free(s->rep.replayed);
    free(s->rep.skipped_exec);
    if (s->journal_fd >= 0) close(s->journal_fd);
    if (s->lock_fd >= 0) close(s->lock_fd); /* releases the lock */
    free(s->artifact_so);
    free(s->dir);
    free(s->journal_path);
    free(s->artifacts_dir);
    free(s->checkpoints_dir);
    free(s);
}

/* ==== Publication: artifacts and checkpoints ================================ */

static bool artifact_referenced(const zorn_store_t *s, const char *id)
{
    for (size_t i = 0; i < s->nrecs; i++)
        if (s->recs[i].type == R_COMMIT && strcmp(s->recs[i].artifact, id) == 0) return true;
    return false;
}

static const char *const embedded_names[] = {"manifest.json", "ir.json", "source.zorn"};

static const char *embedded(const zorn_cell_descriptor_t *d, size_t i)
{
    return i == 0 ? d->manifest_json : i == 1 ? d->ir_json : d->source_zorn;
}

/* 1: the stored artifact is exactly this binary and its embedded files. */
static int artifact_same(const char *dir, const char *so_path, const zorn_cell_descriptor_t *d)
{
    char *p = fmt_alloc("%s/cell.so", dir);
    int same = p ? same_content(p, so_path, NULL, 0) : -1;
    free(p);
    for (size_t i = 0; same == 1 && i < 3; i++) {
        const char *text = embedded(d, i);
        p = fmt_alloc("%s/%s", dir, embedded_names[i]);
        if (!p) same = -1;
        else if (text) same = same_content(p, NULL, text, strlen(text));
        else same = access(p, F_OK) == 0 ? 0 : 1;
        free(p);
    }
    return same;
}

/* Stores the exact private binary and its embedded manifest, IR and source
 * under artifacts/<sha256>/, durable before the journal names it. */
static bool artifact_publish(zorn_store_t *s, const char *so_path, const zorn_cell_descriptor_t *d,
                             char id[HEX + 1], zorn_host_error_t *err)
{
    if (!sha256_file(so_path, id))
        return failf(err, "E_STORE_WRITE", "cannot read the loaded artifact: %s", strerror(errno));
    char *final = fmt_alloc("%s/%s", s->artifacts_dir, id), *tmp = fmt_alloc("%s/.tmp-%s", s->artifacts_dir, id);
    bool ok = final && tmp;
    struct stat st;
    if (ok && lstat(final, &st) == 0) {
        int same = artifact_same(final, so_path, d);
        if (same == 1) {
            /* Reuse, after making sure its entry is durable. */
            int m;
            ok = inject(s, "artifacts.dirsync", &m) && after(m, sync_dir(s->artifacts_dir));
            if (!ok) failf(err, "E_STORE_WRITE", "cannot sync %s: %s", s->artifacts_dir, strerror(errno));
            free(final);
            free(tmp);
            return ok;
        }
        if (same < 0 || artifact_referenced(s, id)) {
            failf(err, same < 0 ? "E_STORE_WRITE" : "E_STORE_CORRUPT",
                  "stored artifact %s %s", id, same < 0 ? "cannot be verified" : "does not match its digest");
            free(final);
            free(tmp);
            return false;
        }
        remove_flat_dir(final); /* an unreferenced leftover */
    }
    if (ok) {
        remove_flat_dir(tmp);
        ok = mkdir(tmp, 0700) == 0;
    }
    char *path = ok ? fmt_alloc("%s/cell.so", tmp) : NULL;
    ok = ok && path && copy_file(s, so_path, path);
    free(path);
    for (size_t i = 0; ok && i < 3; i++) {
        const char *text = embedded(d, i);
        if (!text) continue;
        path = fmt_alloc("%s/%s", tmp, embedded_names[i]);
        ok = path && write_file(s, path, text, strlen(text));
        free(path);
    }
    int m;
    ok = ok && inject(s, "artifact.dirsync", &m) && after(m, sync_dir(tmp));
    ok = ok && inject(s, "artifact.rename", &m) && after(m, rename(tmp, final) == 0);
    ok = ok && inject(s, "artifacts.dirsync", &m) && after(m, sync_dir(s->artifacts_dir));
    if (!ok) {
        int e = errno;
        if (tmp) remove_flat_dir(tmp);
        failf(err, "E_STORE_WRITE", "cannot publish artifact %s: %s", id, strerror(e));
    }
    free(final);
    free(tmp);
    return ok;
}

static bool fd_sink(void *user, const void *bytes, size_t len)
{
    return write_all(*(int *)user, bytes, len);
}

/* Writes checkpoints/<seq>.zornstate durably (temporary file, sync, rename,
 * directory sync). Nothing references it until a journal record does. */
static bool checkpoint_file(zorn_store_t *s, uint64_t seq, const zorn_cell_descriptor_t *d, const void *state,
                            const zorn_zornstate_anchor_t *anchor, uint64_t *bytes, zorn_host_error_t *err)
{
    char *tmp = fmt_alloc("%s/.tmp-%llu.zornstate", s->checkpoints_dir, (unsigned long long)seq);
    char *final = ckpt_path(s, seq);
    if (!tmp || !final) {
        free(tmp);
        free(final);
        return failf(err, "E_OOM", "cannot allocate a checkpoint path");
    }
    unlink(tmp);
    int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    zorn_zornstate_error_t ae = {0};
    int m;
    bool encoded = false, ok = fd >= 0 && inject(s, "checkpoint.write", &m);
    if (ok) {
        encoded = zorn_zornstate_encode(d->types, d->state_type, state, anchor, fd_sink, &fd, bytes, &ae);
        ok = after(m, encoded);
    }
    ok = ok && inject(s, "checkpoint.sync", &m) && after(m, fsync(fd) == 0);
    if (fd >= 0 && close(fd) != 0) ok = false;
    ok = ok && inject(s, "checkpoint.rename", &m) && after(m, rename(tmp, final) == 0);
    ok = ok && inject(s, "checkpoint.dirsync", &m) && after(m, sync_dir(s->checkpoints_dir));
    if (!ok) {
        int e = errno;
        unlink(tmp);
        unlink(final); /* renamed before a later step failed: no record names this seq yet */
        if (fd >= 0 && !encoded && ae.code && strcmp(ae.code, "E_IO") != 0)
            failf(err, ae.code, "cannot encode the checkpoint: %s", ae.reason);
        else
            failf(err, "E_STORE_WRITE", "cannot write checkpoint %llu: %s", (unsigned long long)seq, strerror(e));
    }
    free(tmp);
    free(final);
    return ok;
}

/* After a new anchor: keep the newest bound result checkpoint, every
 * checkpoint after it that marks a state replacement (restart, fault-restore),
 * and the newest K optional ones after it. Nothing older than the newest bound
 * anchor is on a recovery path: falling back past it is never allowed. */
static void retention(zorn_store_t *s)
{
    size_t bound = SIZE_MAX;
    for (size_t i = s->nrecs; i-- > 0 && bound == SIZE_MAX;)
        if (s->recs[i].type == R_COMMIT && s->recs[i].has_ckpt) bound = i;
    if (bound == SIZE_MAX) return;
    uint32_t kept = 0;
    for (size_t i = s->nrecs; i-- > 0;) {
        record_t *r = &s->recs[i];
        bool file = (r->type == R_COMMIT && r->has_ckpt) || r->type == R_CHECKPOINT;
        if (!file || r->retired || i == bound) continue;
        bool drop;
        if (i < bound) drop = true;
        else if (!strcmp(r->reason, "restart") || !strcmp(r->reason, "fault-restore")) drop = false;
        else drop = kept++ >= s->keep;
        if (!drop) continue;
        char *path = ckpt_path(s, r->seq);
        if (path && (unlink(path) == 0 || errno == ENOENT)) r->retired = true;
        free(path);
    }
}

/* A standalone checkpoint bound to the active commit and live tick. */
static bool checkpoint_now(zorn_store_t *s, zorn_host_t *host, const void *state, const char *reason,
                           uint64_t *seq_out, uint64_t *bytes_out, zorn_host_error_t *err)
{
    if (s->broken) {
        writer_stopped(err);
        return false;
    }
    const record_t *h = s->head == SIZE_MAX ? NULL : &s->recs[s->head];
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(host);
    if (!h || zorn_host_generation(host) != h->gen || strcmp(d->ir_hash, h->ir_hash) != 0)
        return failf(err, "E_STORE_CORRUPT", "the active generation is not the journal's active commit");
    uint64_t tick = zorn_host_tick_count(host), seq = s->next_seq, bytes = 0, commit = h->seq, gen = h->gen;
    zorn_zornstate_anchor_t a = {.target = s->target, .commit_id = commit, .gen = gen, .tick = tick,
                             .ir_hash = h->ir_hash, .state_type_hash = h->state_hash};
    if (!checkpoint_file(s, seq, d, state, &a, &bytes, err)) return false;
    zorn_json_t j = {0};
    bool ok = rec_begin(&j, seq, "checkpoint", wall_ms()) && kv_u64(&j, "commit", commit) && kv_u64(&j, "gen", gen) &&
              kv_u64(&j, "tick", tick) && kv_u64(&j, "bytes", bytes) && kv_str(&j, "reason", reason) &&
              zorn_json_object_end(&j);
    jresult_t r = ok ? journal_append(s, &j, err) : J_VETO;
    if (!ok) failf(err, "E_OOM", "cannot encode the checkpoint record");
    if (r == J_OK) {
        s->anchor_commit = commit;
        s->anchor_tick = tick;
        s->mutated = false;
        retention(s);
        if (seq_out) *seq_out = seq;
        if (bytes_out) *bytes_out = bytes;
    } else if (r == J_VETO) {
        char *path = ckpt_path(s, seq); /* unreferenced: safe to remove */
        if (path) unlink(path);
        free(path);
    }
    zorn_json_destroy(&j);
    return r == J_OK;
}

/* ==== The terminal store participant ====================================== */

static bool store_reserve(void *user, zorn_host_t *host, uint64_t gen, zorn_host_error_t *err)
{
    (void)host;
    zorn_store_t *s = user;
    zorn_json_t j = {0};
    if (!rec_begin(&j, s->next_seq, "reserve", wall_ms()) || !kv_u64(&j, "gen", gen) || !zorn_json_object_end(&j)) {
        zorn_json_destroy(&j);
        return failf(err, "E_OOM", "cannot encode the reservation");
    }
    jresult_t r = journal_append(s, &j, err);
    zorn_json_destroy(&j);
    return r == J_OK;
}

/* A store without a commit may still hold reservations of failed root commits
 * (DESIGN.md §7.8): a fresh start never reuses their generations. */
static uint64_t store_first_gen(void *user, zorn_host_t *host)
{
    (void)host;
    const zorn_store_t *s = user;
    return s->max_gen + 1;
}

static bool write_grants(zorn_json_t *j, const char *const *g, uint32_t n)
{
    bool ok = zorn_json_key(j, "grants") && zorn_json_array_begin(j);
    for (uint32_t i = 0; ok && i < n; i++) ok = zorn_json_string(j, g[i]);
    return ok && zorn_json_array_end(j);
}

/* The journal-first commit decision (DESIGN.md §7.8): objects, then the
 * synced record (the commit point), then the HEAD cache. */
static zorn_host_store_outcome_t store_commit(void *user, zorn_host_t *host, const zorn_host_commit_t *c,
                                            zorn_host_error_t *err)
{
    zorn_store_t *s = user;
    if (s->broken) {
        writer_stopped(err);
        return ZORN_HOST_STORE_VETO;
    }
    const record_t *parent = s->head == SIZE_MAX ? NULL : &s->recs[s->head];
    if (c->transition == ZORN_HOST_TR_START ? parent != NULL : (!parent || parent->gen != c->parent_gen)) {
        failf(err, "E_STORE_CORRUPT", "the host's active generation %llu is not the journal's active commit",
              (unsigned long long)c->parent_gen);
        return ZORN_HOST_STORE_VETO;
    }
    uint64_t parent_seq = parent ? parent->seq : 0, target = 0;
    if (is_rollback(c->transition)) {
        size_t ti = commit_by_gen(s, c->target_gen);
        if (ti == SIZE_MAX) {
            failf(err, "E_STORE_CORRUPT", "rollback target generation %llu has no commit in the journal",
                  (unsigned long long)c->target_gen);
            return ZORN_HOST_STORE_VETO;
        }
        target = s->recs[ti].seq;
    }
    const zorn_cell_descriptor_t *d = c->desc;
    char id[HEX + 1];
    if (!artifact_publish(s, c->artifact_path, d, id, err)) return ZORN_HOST_STORE_VETO;
    bool need = c->transition == ZORN_HOST_TR_START || c->transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT ||
                c->dirty_since_parent || c->probation_ticks > 0;
    uint64_t seq = s->next_seq, bytes = 0;
    if (need) {
        zorn_zornstate_anchor_t a = {.target = s->target, .commit_id = seq, .gen = c->gen, .tick = c->tick,
                                 .ir_hash = d->ir_hash, .state_type_hash = d->state_type_hash};
        if (!checkpoint_file(s, seq, d, c->state, &a, &bytes, err)) return ZORN_HOST_STORE_VETO;
    }
    uint64_t live = zorn_host_tick_count(host), resumed = c->tick - (c->tick >= c->probation_ticks ? c->probation_ticks : 0);
    uint64_t discarded = c->transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT && live > resumed ? live - resumed : 0;
    zorn_json_t j = {0};
    bool ok = rec_begin(&j, seq, "commit", wall_ms()) && kv_u64(&j, "gen", c->gen) &&
              kv_opt_u64(&j, "parent", parent != NULL, parent_seq) &&
              kv_str(&j, "transition", zorn_host_transition_name(c->transition)) &&
              kv_opt_u64(&j, "target", is_rollback(c->transition), target) && kv_str(&j, "artifact", id) &&
              kv_str(&j, "ir_hash", d->ir_hash) && kv_str(&j, "base_ir_hash", d->base_ir_hash) &&
              kv_str(&j, "state_type_hash", d->state_type_hash) && kv_u64(&j, "tick", c->tick) &&
              write_grants(&j, c->grants, c->grant_count) && zorn_json_key(&j, "checkpoint");
    if (ok && need) ok = zorn_json_object_begin(&j) && kv_u64(&j, "bytes", bytes) && zorn_json_object_end(&j);
    else if (ok) ok = zorn_json_null(&j);
    ok = ok && kv_u64(&j, "probation_ticks", c->probation_ticks) &&
         kv_bool(&j, "migrated", c->transition == ZORN_HOST_TR_PATCH && d->migrate) &&
         kv_u64(&j, "discarded_ticks", discarded) && kv_str(&j, "note", c->note ? c->note : "") &&
         zorn_json_object_end(&j);
    jresult_t r = ok ? journal_append(s, &j, err) : J_VETO;
    if (!ok) failf(err, "E_OOM", "cannot encode the commit record");
    if (r == J_VETO && need) {
        char *path = ckpt_path(s, seq);
        if (path) unlink(path);
        free(path);
    }
    if (r == J_OK) {
        head_write(s, seq); /* a cache: its failure cannot undo the commit */
        if (need) {
            s->anchor_commit = seq;
            s->anchor_tick = c->tick;
            s->mutated = false;
            retention(s);
        }
    }
    zorn_json_destroy(&j);
    return r == J_OK ? ZORN_HOST_STORE_COMMITTED : r == J_VETO ? ZORN_HOST_STORE_VETO : ZORN_HOST_STORE_INDETERMINATE;
}

static bool store_before_destroy(void *user, zorn_host_t *host, zorn_host_error_t *err)
{
    zorn_store_t *s = user;
    /* An anchor of exactly this state exists already. */
    if (!s->broken && s->head != SIZE_MAX && s->anchor_commit == s->recs[s->head].seq &&
        s->anchor_tick == zorn_host_tick_count(host) && !s->mutated) return true;
    return checkpoint_now(s, host, zorn_host_live_state(host), "shutdown", NULL, NULL, err);
}

/* ==== Recovery ============================================================== */

typedef struct loaded {
    zorn_host_image_t *img;
    const zorn_cell_descriptor_t *d;
    zorn_fnptr_t *slots;
} loaded_t;

static void loaded_free(zorn_host_t *host, loaded_t *l)
{
    free(l->slots);
    if (l->img) zorn_host_image_unload(host, l->img);
    *l = (loaded_t){0};
}

static bool lineage_broken(zorn_host_error_t *err, const record_t *r, const char *missing, const char *fmt, ...)
    __attribute__((format(printf, 4, 5)));
static bool lineage_broken(zorn_host_error_t *err, const record_t *r, const char *missing, const char *fmt, ...)
{
    char buf[200];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    failf(err, "E_CHECKPOINT_LINEAGE_BROKEN", "commit %llu (generation %llu): %s", (unsigned long long)r->seq,
          (unsigned long long)r->gen, buf);
    zorn_host_error_u64(err, "commit_id", r->seq);
    zorn_host_error_u64(err, "gen", r->gen);
    zorn_host_error_str(err, "missing", missing);
    return false;
}

/* Loads the exact private artifact of commit r and passes its recorded gates:
 * digest, descriptor, program, lineage against the parent for a patch, and
 * imports under the recorded grants. */
static bool load_commit(zorn_store_t *s, zorn_host_t *host, const record_t *r, const record_t *parent, loaded_t *out,
                        zorn_host_error_t *err)
{
    *out = (loaded_t){0};
    char *path = artifact_check(s, r, err);
    if (!path) return false;
    zorn_host_error_t lerr;
    zorn_host_error_init(&lerr);
    out->img = zorn_host_image_load(host, path, ZORN_CELL_DESCRIBE_SYMBOL, &lerr);
    free(path);
    if (!out->img) return lineage_broken(err, r, "artifact", "cannot load its artifact: %s", lerr.message);
    out->d = zorn_host_image_descriptor(out->img);
    out->slots = calloc(out->d->import_count ? out->d->import_count : 1, sizeof(*out->slots));
    zorn_host_lineage_t lin = {
        .ir_hash = r->ir_hash,
        .base_ir_hash = r->transition == ZORN_HOST_TR_PATCH && parent ? parent->ir_hash : NULL,
        .state_type_hash = parent ? parent->state_hash : r->state_hash,
        .grants = (const char *const *)r->grants,
        .grant_count = r->grant_count,
    };
    bool ok = out->slots && zorn_host_cell_gates(host, out->img, &lin, out->slots, &lerr) &&
              out->d->state_type_hash && strcmp(out->d->state_type_hash, r->state_hash) == 0;
    if (!ok) {
        loaded_free(host, out);
        lineage_broken(err, r, "artifact", "its artifact fails the recorded gates: %s",
                       lerr.code ? lerr.message : "state type or memory");
        if (lerr.code) zorn_host_error_str(err, "gate", lerr.code);
    }
    return ok;
}

static bool decode_file(zorn_store_t *s, uint64_t file_seq, const record_t *c, uint64_t tick,
                        const zorn_cell_descriptor_t *d, size_t mem_limit, void **state, zorn_domain_t **domain,
                        zorn_zornstate_error_t *ae)
{
    char *path = ckpt_path(s, file_seq);
    int fd = path ? open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW) : -1;
    bool missing = fd < 0 && errno == ENOENT;
    free(path);
    zorn_zornstate_reader_t rd;
    if (fd < 0 || !zorn_zornstate_fd_reader(fd, &rd)) {
        *ae = (zorn_zornstate_error_t){"E_CHECKPOINT_INVALID",
                                   missing ? "the checkpoint file is missing" : "the checkpoint file cannot be read", 0};
        if (fd >= 0) close(fd);
        return false;
    }
    zorn_zornstate_anchor_t a = {.target = s->target, .commit_id = c->seq, .gen = c->gen, .tick = tick,
                             .ir_hash = c->ir_hash, .state_type_hash = c->state_hash};
    zorn_zornstate_decode_opts_t o = {.mem_limit = mem_limit};
    bool ok = zorn_zornstate_decode(&rd, &a, d->types, d->state_type, &o, state, domain, ae);
    close(fd);
    const char *why;
    if (ok && !zorn_reflect_validate(d->types, d->state_type, *state, &why)) {
        zorn_domain_destroy(*domain);
        *state = NULL;
        *domain = NULL;
        *ae = (zorn_zornstate_error_t){"E_CHECKPOINT_INVALID", "the restored state is not structurally valid", 0};
        ok = false;
    }
    return ok;
}

static void push_u64(uint64_t **arr, size_t *n, uint64_t v)
{
    size_t cap = *n;
    if (grow((void **)arr, &cap, *n + 1, sizeof(**arr))) (*arr)[(*n)++] = v;
}

/* Replays the commits after index ci onto a state decoded at commit ci
 * (DESIGN.md §7.8 "Restart"): patches pass their recorded gates and run their
 * migration once, or carry the state; code rollbacks carry it. Never reserves,
 * submits requests, runs probation or appends records. */
static bool replay(zorn_store_t *s, zorn_host_t *host, size_t ci, loaded_t *cur, void **state, zorn_domain_t **domain,
                   uint64_t *tick, bool report, zorn_host_error_t *err)
{
    const record_t *prev = &s->recs[ci];
    for (size_t k = ci + 1; k < s->nrecs; k++) {
        const record_t *n = &s->recs[k];
        if (n->type != R_COMMIT) continue;
        loaded_t next;
        if (!load_commit(s, host, n, prev, &next, err)) return false;
        bool ok = true;
        if (n->has_ckpt || n->transition == ZORN_HOST_TR_START || n->transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT) {
            ok = lineage_broken(err, n, "checkpoint", "its required result checkpoint is unusable");
        } else if (n->transition == ZORN_HOST_TR_PATCH && next.d->migrate) {
            void *ns = NULL;
            zorn_domain_t *nd = NULL;
            zorn_host_error_t merr;
            zorn_host_error_init(&merr);
            const char *why;
            if (!zorn_host_migrate(host, next.d, next.slots, *state, s->deadline_ms, &ns, &nd, &merr)) {
                if (merr.code && strcmp(merr.code, "E_OOM") == 0) {
                    ok = failf(err, merr.code, "%s", merr.message);
                    zorn_host_error_u64(err, "commit_id", n->seq);
                } else {
                    ok = lineage_broken(err, n, "migration", "replaying its migration failed: %s", merr.message);
                    if (merr.code) zorn_host_error_str(err, "migration_error", merr.code);
                }
            } else if (!zorn_reflect_validate(next.d->types, next.d->state_type, ns, &why)) {
                zorn_domain_destroy(nd);
                ok = lineage_broken(err, n, "migration", "its replayed migration built an invalid state: %s", why);
            } else {
                zorn_domain_destroy(*domain);
                *state = ns;
                *domain = nd;
            }
        } else if (n->transition == ZORN_HOST_TR_ROLLBACK_CODE && strcmp(n->state_hash, prev->state_hash) != 0) {
            ok = lineage_broken(err, n, "checkpoint", "a code rollback across state types");
        }
        if (ok && n->tick != *tick)
            ok = lineage_broken(err, n, "checkpoint", "it records tick %llu, the replayed state is at tick %llu",
                                (unsigned long long)n->tick, (unsigned long long)*tick);
        if (!ok) {
            loaded_free(host, &next);
            return false;
        }
        loaded_free(host, cur);
        *cur = next;
        prev = n;
        if (report) push_u64(&s->rep.replayed, &s->rep.nreplayed, n->seq);
    }
    return true;
}

/* Selects the newest usable anchor on the (linear) parent chain and replays
 * up to the active commit. A bad optional checkpoint falls back to an older
 * one; a bad required anchor or a missing artifact is fatal. */
static bool recover(zorn_store_t *s, zorn_host_t *host, size_t mem_limit, bool report, void **state_out,
                    zorn_domain_t **domain_out, uint64_t *tick_out, size_t *anchor_out, zorn_host_error_t *err)
{
    *state_out = NULL;
    *domain_out = NULL;
    for (size_t i = s->nrecs; i-- > 0;) {
        const record_t *r = &s->recs[i];
        bool bound = r->type == R_COMMIT && r->has_ckpt;
        if (!bound && r->type != R_CHECKPOINT) continue;
        size_t ci = bound ? i : find_seq(s, r->commit);
        if (ci == SIZE_MAX) return failf(err, "E_STORE_CORRUPT", "checkpoint %llu names no commit", (unsigned long long)r->seq);
        const record_t *c = &s->recs[ci];
        const record_t *cp = c->has_parent ? commit_at(s, c->parent) : NULL;
        loaded_t cur;
        if (!load_commit(s, host, c, cp, &cur, err)) return false;
        uint64_t tick = bound ? c->tick : r->tick;
        zorn_zornstate_error_t ae = {0};
        void *st = NULL;
        zorn_domain_t *dom = NULL;
        if (!decode_file(s, r->seq, c, tick, cur.d, mem_limit, &st, &dom, &ae)) {
            loaded_free(host, &cur);
            if (!strcmp(ae.code, "E_OOM") || !strcmp(ae.code, "E_CHECKPOINT_TARGET")) {
                failf(err, ae.code, "checkpoint %llu: %s", (unsigned long long)r->seq, ae.reason);
                zorn_host_error_u64(err, "checkpoint", r->seq);
                return false;
            }
            if (bound) {
                lineage_broken(err, c, "checkpoint", "its required result checkpoint is unusable: %s", ae.reason);
                zorn_host_error_u64(err, "checkpoint", r->seq);
                return false;
            }
            if (report)
                add_warning(s, "checkpoint_skipped", ae.code, r->seq, "checkpoint %llu skipped: %s",
                            (unsigned long long)r->seq, ae.reason);
            continue;
        }
        bool ok = replay(s, host, ci, &cur, &st, &dom, &tick, report, err);
        loaded_free(host, &cur);
        if (!ok) {
            if (dom) zorn_domain_destroy(dom);
            return false;
        }
        *state_out = st;
        *domain_out = dom;
        *tick_out = tick;
        *anchor_out = i;
        return true;
    }
    if (s->head != SIZE_MAX) return lineage_broken(err, &s->recs[s->head], "checkpoint", "no usable checkpoint");
    return failf(err, "E_CHECKPOINT_LINEAGE_BROKEN", "the store has no commit");
}

typedef struct init_call {
    const zorn_cell_descriptor_t *d;
    void *state;
} init_call_t;

/* Guard entry for init on a restart without --restore; qualified with the
 * host's own entries (runtime/qualification/check.py DISPATCH). */
ZORN_SERVICE static void store_call_init(zorn_ctx_t *ctx, void *arg)
{
    init_call_t *c = arg;
    c->d->init(ctx, c->state);
}

static bool reinitialize(zorn_store_t *s, zorn_host_t *host, const record_t *h, zorn_host_recovery_t *rec,
                         zorn_host_error_t *err)
{
    const zorn_cell_descriptor_t *d = rec->desc;
    zorn_fnptr_t *slots = calloc(d->import_count ? d->import_count : 1, sizeof(*slots));
    zorn_platform_error_t pe = {0};
    if (!slots) return failf(err, "E_OOM", "cannot allocate the import table");
    if (!zorn_platform_resolve(d->imports, d->import_count, (const char *const *)h->grants, h->grant_count, false,
                             slots, &pe)) {
        free(slots);
        failf(err, pe.code ? pe.code : "E_IMPORT_UNAVAILABLE", "import %s cannot be resolved under the stored grants",
              pe.name ? pe.name : "?");
        return false;
    }
    const zorn_type_desc_t *t = &d->types[d->state_type];
    zorn_domain_t *dom = zorn_domain_create(rec->mem_limit);
    void *st = dom ? zorn_domain_alloc(dom, t->size, t->align) : NULL;
    if (!st) {
        if (dom) zorn_domain_destroy(dom);
        free(slots);
        return failf(err, "E_OOM", "cannot allocate the initial state");
    }
    init_call_t call = {.d = d, .state = st};
    zorn_guard_result_t r;
    zorn_host_run_guarded(host, dom, slots, store_call_init, &call, s->deadline_ms, &r);
    free(slots);
    if (r.kind != ZORN_GUARD_OK) {
        zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, "init", &err->fault);
        failf(err, "E_INIT_FAILED", "init %s",
              zorn_host_fault_is_timeout(&err->fault) ? "exceeded its deadline" : "trapped");
        zorn_domain_destroy(dom);
        return false;
    }
    rec->state = st;
    rec->domain = dom;
    return true;
}

static bool store_load_state(void *user, zorn_host_t *host, zorn_host_recovery_t *rec, zorn_host_error_t *err)
{
    zorn_store_t *s = user;
    const record_t *h = &s->recs[s->head];
    const zorn_cell_descriptor_t *d = rec->desc;
    if (strcmp(d->ir_hash, h->ir_hash) != 0 || !d->state_type_hash || strcmp(d->state_type_hash, h->state_hash) != 0)
        return failf(err, "E_STORE_CORRUPT", "the stored artifact does not run the program of commit %llu",
                     (unsigned long long)h->seq);
    if (s->restore) {
        size_t ai;
        uint64_t tick;
        if (!recover(s, host, rec->mem_limit, true, &rec->state, &rec->domain, &tick, &ai, err)) return false;
        const record_t *a = &s->recs[ai];
        rec->tick = tick;
        /* A later checkpoint of the active commit may hold steps and exec after it. */
        rec->dirty = a->type == R_CHECKPOINT && a->commit == h->seq;
        s->rep.restored = true;
        s->rep.has_anchor = true;
        s->rep.anchor_seq = a->seq;
        s->rep.anchor_commit = a->type == R_COMMIT ? a->seq : a->commit;
        s->rep.anchor_tick = a->tick;
        uint64_t last = tick;
        for (size_t k = ai + 1; k < s->nrecs; k++) {
            const record_t *x = &s->recs[k];
            if (x->type == R_EXEC) {
                size_t cap = s->rep.nskipped;
                if (grow((void **)&s->rep.skipped_exec, &cap, s->rep.nskipped + 1, sizeof(size_t)))
                    s->rep.skipped_exec[s->rep.nskipped++] = k;
            }
            if ((x->type == R_EXEC || x->type == R_FAULT || x->type == R_CHECKPOINT) && x->tick > last) last = x->tick;
        }
        s->rep.skipped_ticks = last - tick;
        /* The journal reproduces this state exactly: it is an anchor. */
        s->anchor_commit = h->seq;
        s->anchor_tick = tick;
        s->mutated = false;
    } else {
        if (!reinitialize(s, host, h, rec, err)) return false;
        rec->tick = 0;
        rec->dirty = true; /* reinitialization counts as a mutation since the commit */
        s->restart_anchor = true;
        s->rep.reinitialized = true;
    }
    rec->gen = h->gen;
    rec->commit_seq = h->seq;
    rec->next_gen = s->max_gen + 1;
    rec->next_seq = s->next_seq;
    rec->grants = (const char *const *)h->grants;
    rec->grant_count = h->grant_count;
    rec->grants_set = true;
    return true;
}

/* On-fault restore without a retained snapshot: the newest usable checkpoint,
 * replayed to the active commit, becomes the live state and a new anchor. */
static bool store_fault_restore(void *user, zorn_host_t *host)
{
    zorn_store_t *s = user;
    if (s->broken || s->head == SIZE_MAX || zorn_host_generation(host) != s->recs[s->head].gen) return false;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    void *st;
    zorn_domain_t *dom;
    uint64_t tick;
    size_t ai;
    if (!recover(s, host, s->mem_limit, false, &st, &dom, &tick, &ai, &err)) {
        warn_stderr("on-fault restore", &err);
        return false;
    }
    zorn_host_fault_t f;
    if (!zorn_host_check_invariants(host, NULL, NULL, st, dom, s->deadline_ms, &f)) {
        zorn_domain_destroy(dom);
        return false;
    }
    if (!zorn_host_replace_state(host, st, dom, &err)) {
        zorn_domain_destroy(dom);
        warn_stderr("on-fault restore", &err);
        return false;
    }
    return true;
}

static bool store_publish_fault_restore(void *user, zorn_host_t *host, const void *state, zorn_host_error_t *err)
{
    return checkpoint_now(user, host, state, "fault-restore", NULL, NULL, err);
}

/* ==== Observer: history records ============================================ */

/* publish: the event's success reply waits for this record; report a failure
 * there instead of only warning. */
static void append_event(zorn_store_t *s, const zorn_json_t *j, zorn_host_error_t *publish)
{
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_error_t *e = publish ? publish : &err;
    if (journal_append(s, j, e) != J_OK && !publish) warn_stderr("history record", &err);
}

static bool encode_entry(zorn_json_t *j, zorn_store_t *s, zorn_host_t *host, const char *type,
                         const zorn_host_history_entry_t *e)
{
    bool ok = rec_begin(j, s->next_seq, type, e->timestamp_ms ? e->timestamp_ms : wall_ms()) &&
              kv_opt_u64(j, "gen", e->has_gen, e->gen) && kv_str(j, "ir_hash", e->ir_hash) &&
              kv_str(j, "state_type_hash", e->state_type_hash[0] ? e->state_type_hash : NULL) &&
              kv_str(j, "kind", e->kind) && kv_opt_u64(j, "parent_gen", e->has_parent, e->parent_gen) &&
              kv_str(j, "status", e->status) && kv_str(j, "note", e->note ? e->note : "");
    if (ok && e->mode) ok = kv_str(j, "mode", e->mode) && kv_u64(j, "target_gen", e->target_gen);
    if (ok && e->mode && strcmp(e->mode, "snapshot") == 0) ok = kv_u64(j, "discarded_ticks", e->discarded_ticks);
    if (ok && (strcmp(e->kind, "patch") == 0 || strcmp(e->kind, "rollback") == 0))
        ok = kv_u64(j, "probation_ticks", e->probation_ticks) && kv_bool(j, "migrated", e->migrated);
    if (ok && e->grant) {
        ok = zorn_json_key(j, "grant") && zorn_json_array_begin(j);
        for (const char *g = e->grant; ok && *g;) {
            size_t n = strcspn(g, ",");
            ok = zorn_json_string_n(j, g, n);
            g += n + (g[n] == ',');
        }
        ok = ok && zorn_json_array_end(j);
    }
    if (ok && e->source) ok = kv_str(j, "source", e->source);
    if (ok && e->error) ok = kv_str(j, "error", e->error);
    if (ok && e->fault.present) ok = zorn_json_key(j, "fault") && zorn_host_fault_write(j, &e->fault);
    return ok && kv_u64(j, "tick", zorn_host_tick_count(host)) && zorn_json_object_end(j);
}

static bool store_prepare_exec(void *user, zorn_host_t *host, const zorn_host_history_entry_t *e,
                               zorn_json_t *record, zorn_host_error_t *err)
{
    if (strnlen(e->source, MAX_RECORD + 1) <= MAX_RECORD) {
        if (!encode_entry(record, user, host, "exec", e))
            return failf(err, "E_OOM", "cannot encode the exec record");
        if (zorn_json_size(record) <= MAX_RECORD) return true;
    }
    failf(err, "E_STORE_WRITE", "the encoded exec record exceeds the %u-byte journal limit", (unsigned)MAX_RECORD);
    zorn_host_error_u64(err, "max_record_bytes", MAX_RECORD);
    return false;
}

static void journal_entry(zorn_store_t *s, zorn_host_t *host, const char *type, const zorn_host_history_entry_t *e,
                          zorn_host_error_t *publish)
{
    zorn_json_t j = {0};
    bool ok = encode_entry(&j, s, host, type, e);
    if (ok) append_event(s, &j, publish);
    else if (publish) failf(publish, "E_OOM", "cannot encode the %s record", type);
    zorn_json_destroy(&j);
}

static void store_on_event(void *user, zorn_host_t *host, const zorn_host_event_t *ev)
{
    zorn_store_t *s = user;
    if (s->head == SIZE_MAX) return; /* nothing is journaled before the root commit */
    if (ev->kind == ZORN_HOST_EV_HISTORY && ev->entry) {
        const zorn_host_history_entry_t *e = ev->entry;
        bool exec = strcmp(e->kind, "exec") == 0 && strcmp(e->status, "applied") == 0;
        bool attempt = strcmp(e->status, "rejected") == 0 || strcmp(e->status, "rolled_back") == 0;
        if (exec) {
            /* exec mutates the live state: a later patch needs a result anchor. */
            zorn_host_mark_dirty(host);
            s->mutated = true;
        }
        /* Commits are written once, by the terminal participant; supersession is derived. */
        if (ev->journal_record) append_event(s, ev->journal_record, ev->publish);
        else if (exec || attempt) journal_entry(s, host, exec ? "exec" : "attempt", e, ev->publish);
    } else if (ev->kind == ZORN_HOST_EV_STATUS && ev->status == ZORN_HOST_PARKED && ev->fault) {
        s->mutated = true;
        zorn_json_t j = {0};
        if (rec_begin(&j, s->next_seq, "fault", wall_ms()) && kv_u64(&j, "gen", zorn_host_generation(host)) &&
            kv_u64(&j, "tick", zorn_host_tick_count(host)) && zorn_json_key(&j, "fault") &&
            zorn_host_fault_write(&j, ev->fault) && zorn_json_object_end(&j))
            append_event(s, &j, NULL);
        zorn_json_destroy(&j);
    }
}

/* ==== Methods =============================================================== */

static void m_checkpoint(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    zorn_store_t *s = user;
    if (!s) {
        zorn_host_reply_error(reply, "E_NO_STORE", "the host was started without --store");
        return;
    }
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    uint64_t seq = 0, bytes = 0;
    if (!checkpoint_now(s, host, zorn_host_live_state(host), "request", &seq, &bytes, &err)) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    /* Managed wire 3 never discloses the private file path (DESIGN.md §8.5.1). */
    char *path = req->wire == 3 ? NULL : ckpt_path(s, seq);
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)((req->wire == 3 || kv_str(j, "path", path)) && kv_u64(j, "bytes", bytes) &&
           kv_u64(j, "tick", zorn_host_tick_count(host)));
    free(path);
}

static bool write_commit_entry(zorn_json_t *j, const zorn_store_t *s, size_t i)
{
    const record_t *r = &s->recs[i];
    const record_t *p = r->has_parent ? commit_at(s, r->parent) : NULL;
    const record_t *t = r->has_target ? commit_at(s, r->target) : NULL;
    bool rollback = is_rollback(r->transition), snapshot = r->transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT;
    const char *kind = r->transition == ZORN_HOST_TR_START ? "start" : rollback ? "rollback" : "patch";
    bool ok = zorn_json_object_begin(j) && kv_u64(j, "seq", r->seq) && kv_u64(j, "gen", r->gen) &&
              kv_str(j, "ir_hash", r->ir_hash) && kv_str(j, "state_type_hash", r->state_hash) &&
              kv_str(j, "kind", kind) && kv_opt_u64(j, "parent_gen", p != NULL, p ? p->gen : 0) &&
              kv_str(j, "status", i == s->head ? "active" : "superseded") && kv_i64(j, "timestamp", r->time_ms) &&
              kv_str(j, "note", r->note ? r->note : "");
    if (ok && rollback) ok = kv_str(j, "mode", snapshot ? "snapshot" : "code") && kv_u64(j, "target_gen", t ? t->gen : 0);
    if (ok && snapshot) ok = kv_u64(j, "discarded_ticks", r->discarded);
    if (ok && r->transition != ZORN_HOST_TR_START)
        ok = kv_u64(j, "probation_ticks", r->probation) && kv_bool(j, "migrated", r->migrated);
    bool added = false;
    for (uint32_t g = 0; ok && p && g < r->grant_count; g++) {
        bool had = false;
        for (uint32_t k = 0; k < p->grant_count && !had; k++) had = strcmp(r->grants[g], p->grants[k]) == 0;
        if (had) continue;
        if (!added) ok = zorn_json_key(j, "grant") && zorn_json_array_begin(j);
        added = true;
        ok = ok && zorn_json_string(j, r->grants[g]);
    }
    if (ok && added) ok = zorn_json_array_end(j);
    return ok && kv_u64(j, "commit_id", r->seq) && kv_opt_u64(j, "parent_commit", r->has_parent, r->parent) &&
           kv_str(j, "artifact_id", r->artifact) && zorn_json_object_end(j);
}

/* An attempt or exec record, as the host writes history entries. */
static bool write_event_entry(zorn_json_t *j, const record_t *r)
{
    zorn_json_doc_t doc = {0};
    if (!zorn_json_parse(&doc, r->line, strlen(r->line), NULL)) return false;
    const zorn_json_value_t *o = zorn_json_root(&doc);
    bool ok = zorn_json_object_begin(j);
    for (const zorn_json_value_t *c = zorn_json_first(o); ok && c; c = zorn_json_next(o, c)) {
        size_t len = 0;
        const char *key = zorn_json_get_key(&doc, c, &len);
        if (!key || !strcmp(key, "type") || !strcmp(key, "tick")) continue;
        ok = (strcmp(key, "time") == 0 ? zorn_json_key(j, "timestamp") : zorn_json_key_n(j, key, len)) &&
             copy_json(j, &doc, c);
    }
    zorn_json_doc_destroy(&doc);
    return ok && zorn_json_object_end(j);
}

/* Journal-backed history across restarts (DESIGN.md §8.2). */
static void m_history(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)host;
    (void)req;
    const zorn_store_t *s = user;
    zorn_json_t *j = zorn_host_reply_result(reply);
    bool ok = zorn_json_key(j, "entries") && zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < s->nrecs; i++) {
        const record_t *r = &s->recs[i];
        if (!is_history_record(r->type)) continue;
        ok = r->type == R_COMMIT ? write_commit_entry(j, s, i) : write_event_entry(j, r);
    }
    (void)(ok && zorn_json_array_end(j));
}

/* ==== Attach, report, tick ================================================== */

bool zorn_store_attach(zorn_store_t *s, zorn_host_t *host, zorn_host_error_t *err)
{
    s->host = host;
    if (!zorn_host_register_method(host, "checkpoint", m_checkpoint, s) ||
        !zorn_host_register_method(host, "history", m_history, s)) {
        failf(err, "E_OOM", "cannot register the store methods");
        goto failed;
    }
    if (s->restart_anchor) {
        /* Without --restore: a fresh anchor on the same commit before accepting work. */
        s->restart_anchor = false;
        uint64_t seq = 0;
        if (!checkpoint_now(s, host, zorn_host_live_state(host), "restart", &seq, NULL, err)) goto failed;
        s->rep.has_anchor = true;
        s->rep.anchor_seq = seq;
        s->rep.anchor_commit = s->anchor_commit;
        s->rep.anchor_tick = s->anchor_tick;
    } else if (s->is_new && s->head != SIZE_MAX) {
        s->rep.has_anchor = true;
        s->rep.anchor_seq = s->rep.anchor_commit = s->recs[s->head].seq;
        s->rep.anchor_tick = s->recs[s->head].tick;
    }
    s->rep.tick = zorn_host_tick_count(host);
    s->rep.gen = zorn_host_generation(host);
    return true;

failed:
    /* Failed startup is not an orderly shutdown of the reinitialized state. */
    zorn_host_stop_service(host);
    return false;
}

bool zorn_store_report(const zorn_store_t *s, zorn_json_t *j)
{
    const record_t *h = s->head == SIZE_MAX ? NULL : &s->recs[s->head];
    bool ok = zorn_json_key(j, "store") && zorn_json_object_begin(j) && kv_str(j, "dir", s->dir) &&
              kv_bool(j, "new", s->is_new) && kv_bool(j, "restored", s->rep.restored) &&
              kv_bool(j, "reinitialized", s->rep.reinitialized) && kv_opt_u64(j, "commit_id", h != NULL, h ? h->seq : 0) &&
              kv_u64(j, "gen", s->rep.gen) && kv_u64(j, "tick", s->rep.tick) && zorn_json_key(j, "checkpoint");
    if (ok && s->rep.has_anchor) {
        char *path = ckpt_path(s, s->rep.anchor_seq);
        ok = zorn_json_object_begin(j) && kv_u64(j, "seq", s->rep.anchor_seq) && kv_str(j, "path", path) &&
             kv_u64(j, "commit_id", s->rep.anchor_commit) && kv_u64(j, "tick", s->rep.anchor_tick) &&
             zorn_json_object_end(j);
        free(path);
    } else if (ok) {
        ok = zorn_json_null(j);
    }
    ok = ok && zorn_json_key(j, "replayed") && zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < s->rep.nreplayed; i++) ok = zorn_json_u64(j, s->rep.replayed[i]);
    ok = ok && zorn_json_array_end(j) && zorn_json_key(j, "skipped_exec") && zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < s->rep.nskipped; i++) {
        const record_t *r = &s->recs[s->rep.skipped_exec[i]];
        ok = zorn_json_object_begin(j) && kv_u64(j, "seq", r->seq) && kv_opt_u64(j, "gen", r->has_gen, r->gen) &&
             kv_u64(j, "tick", r->tick);
        zorn_json_doc_t doc = {0};
        if (ok && zorn_json_parse(&doc, r->line, strlen(r->line), NULL)) {
            const zorn_json_value_t *src = zorn_json_get(&doc, zorn_json_root(&doc), "source");
            if (src) ok = zorn_json_key(j, "source") && copy_json(j, &doc, src);
            const zorn_json_value_t *truncated = zorn_json_get(&doc, zorn_json_root(&doc), "source_truncated");
            if (ok && truncated) ok = zorn_json_key(j, "source_truncated") && copy_json(j, &doc, truncated);
            zorn_json_doc_destroy(&doc);
        }
        ok = ok && zorn_json_object_end(j);
    }
    ok = ok && zorn_json_array_end(j) && kv_u64(j, "skipped_ticks", s->rep.skipped_ticks) &&
         zorn_json_key(j, "warnings") && zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < s->rep.nwarnings; i++) {
        const warning_t *w = &s->rep.warnings[i];
        ok = zorn_json_object_begin(j) && kv_str(j, "kind", w->kind) && (!w->code || kv_str(j, "code", w->code)) &&
             (!w->seq || kv_u64(j, "seq", w->seq)) && kv_str(j, "message", w->message) && zorn_json_object_end(j);
    }
    return ok && zorn_json_array_end(j) && zorn_json_object_end(j);
}

static void store_after_step(void *user, zorn_host_t *host, zorn_host_error_t *error)
{
    zorn_store_t *s = user;
    uint64_t tick = zorn_host_tick_count(host);
    if (tick == s->anchor_tick || (tick > s->anchor_tick && tick - s->anchor_tick < s->checkpoint_every)) return;
    zorn_host_error_t warning;
    zorn_host_error_t *err = error ? error : &warning;
    zorn_host_error_init(err);
    if (!checkpoint_now(s, host, zorn_host_live_state(host), "periodic", NULL, NULL, err) && !error)
        warn_stderr("periodic checkpoint", err);
}

/* ==== The zorn-host extension ========================================== */

static struct {
    bool on, restore, every_set;
    const char *dir, *cell;
    uint64_t every;
} ext_opts;
static zorn_store_t *ext_store;

static void ext_close(void)
{
    zorn_store_close(ext_store);
    ext_store = NULL;
}

static bool regular_file(const char *path)
{
    struct stat st;
    return stat(path, &st) == 0 && S_ISREG(st.st_mode);
}

static int ext_parse_flag(const char *flag, const char *value)
{
    if (strncmp(flag, "--store=", 8) == 0) {
        if (!flag[8]) return -1;
        ext_opts.on = true;
        ext_opts.dir = flag + 8;
        return 1;
    }
    if (strcmp(flag, "--store") == 0) {
        ext_opts.on = true;
        /* --store DIR, unless the next argument is a flag or the cell itself. */
        if (value && value[0] && value[0] != '-' && !regular_file(value)) {
            ext_opts.dir = value;
            return 2;
        }
        return 1;
    }
    if (strcmp(flag, "--restore") == 0) {
        ext_opts.restore = true;
        return 1;
    }
    if (strcmp(flag, "--expect-cell") == 0) {
        if (!value || !valid_ident(value)) return -1;
        ext_opts.cell = value;
        return 2;
    }
    if (strcmp(flag, "--checkpoint-every") == 0) {
        uint64_t v = 0;
        if (!value || !*value) return -1;
        for (const char *p = value; *p; p++) {
            if (*p < '0' || *p > '9' || v > (UINT64_MAX - 9) / 10) return -1;
            v = v * 10 + (uint64_t)(*p - '0');
        }
        ext_opts.every_set = true;
        ext_opts.every = v;
        return 2;
    }
    return 0;
}

static bool ext_pre_create(zorn_host_config_t *cfg, zorn_host_error_t *err)
{
    if (!ext_opts.on) {
        if (ext_opts.restore || ext_opts.every_set || ext_opts.cell)
            return failf(err, "E_USAGE", "%s needs --store",
                         ext_opts.restore ? "--restore" : ext_opts.every_set ? "--checkpoint-every" : "--expect-cell");
        return true;
    }
    zorn_store_options_t o = {.dir = ext_opts.dir, .cell = ext_opts.cell, .restore = ext_opts.restore,
                            .checkpoint_every = ext_opts.every};
    if (!o.dir && !o.cell && !cfg->so_path) return true; /* zorn-host reports the missing cell */
    if (!(ext_store = zorn_store_open(&o, cfg, err))) return false;
    atexit(ext_close);
    return true;
}

static bool ext_post_create(zorn_host_t *host, zorn_host_error_t *err)
{
    if (ext_store) return zorn_store_attach(ext_store, host, err);
    /* Without a store the method exists and refuses (DESIGN.md §8.2). */
    if (!zorn_host_register_method(host, "checkpoint", m_checkpoint, NULL))
        return failf(err, "E_OOM", "cannot register the checkpoint method");
    return true;
}

zorn_store_t *zorn_store_ext_instance(void) { return ext_store; }

const char *zorn_store_ext_dir(void) { return ext_opts.on ? ext_opts.dir : NULL; }

static bool ext_ready(zorn_json_t *ready)
{
    return !ext_store || zorn_store_report(ext_store, ready);
}

const zorn_host_ext_t zorn_ext_store = {
    .name = "store",
    .usage = "--store[=DIR] or --store DIR (the cell's store directory), --restore, --checkpoint-every N "
             "(a non-negative integer) and --expect-cell NAME (the stored cell's name, instead of a cell .so); "
             "--restore, --checkpoint-every and --expect-cell need --store",
    .parse_flag = ext_parse_flag,
    .pre_create = ext_pre_create,
    .post_create = ext_post_create,
    .ready = ext_ready,
};
