#define _XOPEN_SOURCE 700
/* Private managed wire 3: negotiation and framing, byte transfers, the wire 3
 * source_open and patch methods, the seed bootstrap and the zorn-host
 * extension (DESIGN.md §8.5.1 A87). The contract is in zorn_transfer.h. */
#include "zorn_transfer.h"
#include "zorn_rpc.h"
#include "zorn_store.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define NS_PER_MS UINT64_C(1000000)
#define ID_MAX 128
#define MAX_OFFER 64
#define B64_MAX ((ZORN_TRANSFER_CHUNK_MAX + 2) / 3 * 4)

static uint64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

/* ==== Small validators ======================================================= */

static bool hex_lower(const char *s, size_t len, size_t want)
{
    if (!s || len != want) return false;
    for (size_t i = 0; i < len; i++)
        if (!((s[i] >= '0' && s[i] <= '9') || (s[i] >= 'a' && s[i] <= 'f'))) return false;
    return true;
}

static bool wire3_id(const char *s, size_t len)
{
    if (!s || len < 1 || len > ID_MAX) return false;
    for (size_t i = 0; i < len; i++) {
        char c = s[i];
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '.' ||
              c == '_' || c == '-'))
            return false;
    }
    return true;
}

static const char *str_of(const zorn_json_doc_t *doc, const zorn_json_value_t *v, size_t *len)
{
    size_t n = 0;
    const char *s = v ? zorn_json_get_string(doc, v, &n) : NULL;
    if (s && memchr(s, '\0', n)) return NULL; /* an embedded NUL never names anything */
    if (len) *len = n;
    return s;
}

static size_t members(const zorn_json_value_t *o)
{
    size_t n = 0;
    for (const zorn_json_value_t *c = zorn_json_first(o); c; c = zorn_json_next(o, c)) n++;
    return n;
}

/* ==== Replies ================================================================ */

static bool write_id(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    int64_t i;
    uint64_t u;
    size_t len;
    const char *str;
    if (id && (str = zorn_json_get_string(doc, id, &len))) return zorn_json_string_n(j, str, len);
    if (id && zorn_json_get_i64(id, &i)) return zorn_json_i64(j, i);
    if (id && zorn_json_get_u64(id, &u)) return zorn_json_u64(j, u);
    return zorn_json_null(j);
}

static bool kv_str(zorn_json_t *j, const char *k, const char *v) { return zorn_json_key(j, k) && zorn_json_string(j, v); }
static bool kv_u64(zorn_json_t *j, const char *k, uint64_t v) { return zorn_json_key(j, k) && zorn_json_u64(j, v); }

static bool begin(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id, bool ok)
{
    zorn_json_destroy(j);
    return zorn_json_object_begin(j) && kv_u64(j, "v", v) && zorn_json_key(j, "id") && write_id(j, doc, id) &&
           zorn_json_key(j, "ok") && zorn_json_bool(j, ok);
}

/* {"v","id","ok":true,"result":{ */
static bool ok_open(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    return begin(j, v, doc, id, true) && zorn_json_key(j, "result") && zorn_json_object_begin(j);
}

static bool ok_close(zorn_json_t *j)
{
    return zorn_json_object_end(j) && zorn_json_object_end(j);
}

/* {"v","id","ok":false,"error":{"code","message","details":{ */
static bool err_open(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                     const char *code, const char *message)
{
    return begin(j, v, doc, id, false) && zorn_json_key(j, "error") && zorn_json_object_begin(j) &&
           kv_str(j, "code", code) && kv_str(j, "message", message) && zorn_json_key(j, "details") &&
           zorn_json_object_begin(j);
}

static bool err_close(zorn_json_t *j)
{
    return zorn_json_object_end(j) && zorn_json_object_end(j) && zorn_json_object_end(j);
}

void zorn_wire_error(zorn_json_t *reply, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                   const char *code, const char *message)
{
    (void)(err_open(reply, v, doc, id, code, message) && err_close(reply));
}

static void protocol_error(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                           const uint32_t *supported, size_t n, const char *message)
{
    bool ok = err_open(j, v, doc, id, "E_PROTOCOL_VERSION", message) && zorn_json_key(j, "supported") &&
              zorn_json_array_begin(j);
    for (size_t i = 0; ok && i < n; i++) ok = zorn_json_u64(j, supported[i]);
    (void)(ok && zorn_json_array_end(j) && err_close(j));
}

/* A described refusal, written either as a direct reply or into a host reply. */
typedef struct werr {
    const char *code;
    char message[192];
    const char *reason, *field, *resource;
    bool has_next, has_limit;
    uint64_t next, limit;
} werr_t;

static bool fail(werr_t *e, const char *code, const char *message)
{
    memset(e, 0, sizeof(*e));
    e->code = code;
    snprintf(e->message, sizeof(e->message), "%s", message);
    return false;
}

static bool fail_field(werr_t *e, const char *reason, const char *field, const char *message)
{
    fail(e, "E_BAD_REQUEST", message);
    e->reason = reason;
    e->field = field;
    return false;
}

static bool fail_state(werr_t *e, const char *reason, bool has_next, uint64_t next)
{
    static const struct { const char *reason, *message; } messages[] = {
        {"unknown_transfer", "no such transfer on this stream (unknown, expired, closed or foreign)"},
        {"wrong_direction", "the transfer does not serve this verb's direction"},
        {"sealed", "the upload is sealed"},
        {"incomplete", "the upload has not received every byte"},
        {"range", "the range does not start at the accepted prefix, lies outside the object or overlaps it"},
        {"conflict", "the bytes differ from the accepted prefix"},
    };
    const char *message = "transfer state";
    for (size_t i = 0; i < sizeof(messages) / sizeof(messages[0]); i++)
        if (strcmp(messages[i].reason, reason) == 0) message = messages[i].message;
    fail(e, "E_TRANSFER_STATE", message);
    e->reason = reason;
    e->has_next = has_next;
    e->next = next;
    return false;
}

static bool fail_invalid(werr_t *e, const char *reason, const char *message)
{
    fail(e, "E_TRANSFER_INVALID", message);
    e->reason = reason;
    return false;
}

static bool fail_limit(werr_t *e, const char *resource, uint64_t limit)
{
    fail(e, "E_TRANSFER_LIMIT", strcmp(resource, "storage") == 0 ? "the transfer storage budget is exhausted"
                                                                 : "too many transfers are open");
    e->resource = resource;
    e->has_limit = true;
    e->limit = limit;
    return false;
}

static bool fail_io(werr_t *e, const char *what, int errnum)
{
    char message[160];
    snprintf(message, sizeof(message), "%s: %s", what, strerror(errnum ? errnum : EIO));
    fail(e, "E_STORE_WRITE", message);
    return false;
}

static bool write_details(zorn_json_t *j, const werr_t *e)
{
    return (!e->reason || kv_str(j, "reason", e->reason)) && (!e->field || kv_str(j, "field", e->field)) &&
           (!e->resource || kv_str(j, "resource", e->resource)) && (!e->has_limit || kv_u64(j, "limit", e->limit)) &&
           (!e->has_next || kv_u64(j, "next_offset", e->next));
}

static void reply_werr(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id, const werr_t *e)
{
    (void)(err_open(j, 3, doc, id, e->code, e->message) && write_details(j, e) && err_close(j));
}

static void host_werr(zorn_host_reply_t *reply, const werr_t *e)
{
    write_details(zorn_host_reply_error(reply, e->code, e->message), e);
}

/* ==== Parameters ============================================================== */

/* Exactly the listed members, each once (all required). */
static bool strict(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *const *keys, size_t n,
                   const char *what, werr_t *e)
{
    char message[160];
    if (o && zorn_json_kind(o) != ZORN_JSON_OBJECT) {
        snprintf(message, sizeof(message), "%s must be an object", what);
        return fail_field(e, "invalid_field", what, message);
    }
    bool seen[8] = {false};
    size_t count = 0;
    for (const zorn_json_value_t *c = o ? zorn_json_first(o) : NULL; c; c = zorn_json_next(o, c)) {
        size_t len = 0;
        const char *key = zorn_json_get_key(doc, c, &len);
        size_t k = 0;
        while (k < n && !(strlen(keys[k]) == len && memcmp(keys[k], key, len) == 0)) k++;
        if (k == n) {
            snprintf(message, sizeof(message), "%s has an unknown member", what);
            return fail_field(e, "unknown_field", what, message);
        }
        if (seen[k]) {
            snprintf(message, sizeof(message), "%s repeats member %s", what, keys[k]);
            return fail_field(e, "duplicate_field", keys[k], message);
        }
        seen[k] = true;
        if (++count > n) break;
    }
    for (size_t k = 0; k < n; k++) {
        if (!seen[k]) {
            snprintf(message, sizeof(message), "%s needs member %s", what, keys[k]);
            return fail_field(e, "missing_field", keys[k], message);
        }
    }
    return true;
}

static bool invalid(werr_t *e, const char *field, const char *expected)
{
    char message[160];
    snprintf(message, sizeof(message), "%s must be %s", field, expected);
    return fail_field(e, "invalid_field", field, message);
}

static bool get_u64(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, uint64_t *out, werr_t *e)
{
    return zorn_json_get_u64(zorn_json_get(doc, o, key), out) || invalid(e, key, "an unsigned integer");
}

static bool get_hex(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, size_t want,
                    char *out, werr_t *e)
{
    size_t len = 0;
    const char *s = str_of(doc, zorn_json_get(doc, o, key), &len);
    if (!hex_lower(s, len, want))
        return invalid(e, key, want == 32 ? "32 lowercase hex digits" : "64 lowercase hex digits");
    memcpy(out, s, want + 1);
    return true;
}

static bool get_xid(const zorn_json_doc_t *doc, const zorn_json_value_t *o, char out[33], werr_t *e)
{
    return get_hex(doc, o, "transfer_id", 32, out, e);
}

/* {length, sha256} */
static bool get_descriptor(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key, uint64_t *len,
                           char sha[65], werr_t *e)
{
    static const char *const keys[] = {"length", "sha256"};
    const zorn_json_value_t *d = zorn_json_get(doc, o, key);
    if (zorn_json_kind(d) != ZORN_JSON_OBJECT) return invalid(e, key, "an artifact descriptor {length,sha256}");
    return strict(doc, d, keys, 2, key, e) && get_u64(doc, d, "length", len, e) &&
           get_hex(doc, d, "sha256", 64, sha, e);
}

/* A sorted array of distinct nonempty strings; *out (malloc'ed, pointing into doc) */
static bool get_sorted_strings(const zorn_json_doc_t *doc, const zorn_json_value_t *o, const char *key,
                               const char ***out, uint32_t *n, werr_t *e)
{
    const zorn_json_value_t *a = zorn_json_get(doc, o, key);
    *out = NULL;
    *n = 0;
    if (zorn_json_kind(a) != ZORN_JSON_ARRAY) return invalid(e, key, "a sorted array of distinct names");
    size_t count = members(a);
    if (count > 1024) return invalid(e, key, "a sorted array of at most 1024 distinct names");
    const char **v = calloc(count ? count : 1, sizeof(*v));
    if (!v) return fail(e, "E_OOM", "cannot read the name list");
    for (const zorn_json_value_t *c = zorn_json_first(a); c; c = zorn_json_next(a, c)) {
        size_t len = 0;
        const char *s = str_of(doc, c, &len);
        if (!s || !len || (*n && strcmp(v[*n - 1], s) >= 0)) {
            free(v);
            return invalid(e, key, "a sorted array of distinct names");
        }
        v[(*n)++] = s;
    }
    *out = v;
    return true;
}

/* ==== Base64 (RFC 4648 §4, padded, canonical) ================================= */

static const char b64_alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static int b64_value(unsigned char c)
{
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

/* Decodes into out (cap bytes). -1: not canonical padded base64; -2: longer than cap. */
long zorn_b64_decode(const char *s, size_t len, unsigned char *out, size_t cap)
{
    if (len == 0 || len % 4) return -1;
    size_t pad = s[len - 1] == '=' ? (s[len - 2] == '=' ? 2 : 1) : 0;
    size_t n = len / 4 * 3 - pad;
    if (n > cap) return -2;
    size_t o = 0;
    for (size_t i = 0; i < len; i += 4) {
        bool last = i + 4 == len;
        int v[4];
        for (size_t k = 0; k < 4; k++) {
            bool padded = last && k >= 4 - pad;
            v[k] = padded ? (s[i + k] == '=' ? 0 : -1) : b64_value((unsigned char)s[i + k]);
            if (v[k] < 0) return -1;
        }
        uint32_t w = (uint32_t)v[0] << 18 | (uint32_t)v[1] << 12 | (uint32_t)v[2] << 6 | (uint32_t)v[3];
        if (last && pad == 2 && (v[1] & 0x0f)) return -1; /* nonzero pad bits */
        if (last && pad == 1 && (v[2] & 0x03)) return -1;
        out[o++] = (unsigned char)(w >> 16);
        if (!(last && pad == 2)) out[o++] = (unsigned char)(w >> 8 & 0xff);
        if (!(last && pad >= 1)) out[o++] = (unsigned char)(w & 0xff);
    }
    return (long)o;
}

size_t zorn_b64_encode(const unsigned char *p, size_t n, char *out)
{
    size_t o = 0;
    for (size_t i = 0; i < n; i += 3) {
        uint32_t w = (uint32_t)p[i] << 16;
        if (i + 1 < n) w |= (uint32_t)p[i + 1] << 8;
        if (i + 2 < n) w |= p[i + 2];
        out[o++] = b64_alphabet[w >> 18 & 63];
        out[o++] = b64_alphabet[w >> 12 & 63];
        out[o++] = i + 1 < n ? b64_alphabet[w >> 6 & 63] : '=';
        out[o++] = i + 2 < n ? b64_alphabet[w & 63] : '=';
    }
    return o;
}

static void sha_hex(const void *p, size_t n, char hex[65])
{
    zorn_sha256_t s;
    unsigned char d[32];
    zorn_sha256_init(&s);
    zorn_sha256_update(&s, p, n);
    zorn_sha256_final(&s, d);
    zorn_sha256_hex(d, hex);
}

/* ==== Handle table ============================================================= */

enum { DIR_DOWN = 1, DIR_UP = 2 };

typedef struct handle {
    struct handle *next;
    char id[33];
    uint64_t scope;
    int dir;
    bool ready, sealed, closed;
    unsigned refs;
    int fd;
    char *path;
    uint64_t length, prefix, charged, last_ns;
    char sha256[65];
    zorn_sha256_t hash; /* uploads: the accepted prefix */
    /* source pins */
    uint64_t commit_id;
    char ir_hash[65];
    char **granted;
    uint32_t ngranted;
} handle_t;

struct zorn_transfer {
    pthread_mutex_t mu;
    char *gen_dir;
    zorn_transfer_limits_t lim;
    handle_t *list;
    uint32_t live;
    uint64_t used;
};

struct zorn_transfer_pin {
    zorn_transfer_t *t;
    handle_t *h;
    char *text;
    size_t len;
};

zorn_transfer_t *zorn_transfer_create(const char *gen_dir, const zorn_transfer_limits_t *limits)
{
    zorn_transfer_t *t = calloc(1, sizeof(*t));
    if (!t) return NULL;
    t->lim = *limits;
    if (!(t->gen_dir = strdup(gen_dir)) || pthread_mutex_init(&t->mu, NULL) != 0) {
        free(t->gen_dir);
        free(t);
        return NULL;
    }
    return t;
}

static void handle_free(handle_t *h)
{
    if (h->fd >= 0) close(h->fd);
    if (h->path) {
        unlink(h->path);
        free(h->path);
    }
    for (uint32_t i = 0; i < h->ngranted; i++) free(h->granted[i]);
    free(h->granted);
    free(h);
}

/* mu held: invalidates h; its file goes with its last reference. */
static void handle_drop(zorn_transfer_t *t, handle_t *h)
{
    h->closed = true;
    if (h->refs) return;
    for (handle_t **pp = &t->list; *pp; pp = &(*pp)->next) {
        if (*pp == h) {
            *pp = h->next;
            break;
        }
    }
    t->used -= h->charged;
    t->live--;
    handle_free(h);
}

static void handle_unref(zorn_transfer_t *t, handle_t *h, bool consume)
{
    pthread_mutex_lock(&t->mu);
    h->refs--;
    if (consume || h->closed) handle_drop(t, h);
    pthread_mutex_unlock(&t->mu);
}

void zorn_transfer_destroy(zorn_transfer_t *t)
{
    if (!t) return;
    while (t->list) {
        handle_t *h = t->list;
        t->list = h->next;
        handle_free(h);
    }
    pthread_mutex_destroy(&t->mu);
    free(t->gen_dir);
    free(t);
}

static uint64_t idle_ns(const zorn_transfer_t *t) { return (uint64_t)t->lim.idle_ms * NS_PER_MS; }

static void sweep_locked(zorn_transfer_t *t)
{
    uint64_t now = now_ns();
    for (handle_t *h = t->list, *next; h; h = next) {
        next = h->next;
        if (h->ready && !h->closed && !h->refs && now - h->last_ns >= idle_ns(t)) handle_drop(t, h);
    }
}

void zorn_transfer_sweep(zorn_transfer_t *t)
{
    if (!t) return;
    pthread_mutex_lock(&t->mu);
    sweep_locked(t);
    pthread_mutex_unlock(&t->mu);
}

uint64_t zorn_transfer_next_expiry(zorn_transfer_t *t)
{
    if (!t) return 0;
    uint64_t next = 0;
    pthread_mutex_lock(&t->mu);
    for (const handle_t *h = t->list; h; h = h->next) {
        if (!h->ready || h->closed || h->refs) continue;
        uint64_t at = h->last_ns + idle_ns(t);
        if (!next || at < next) next = at;
    }
    pthread_mutex_unlock(&t->mu);
    return next;
}

/* mu held: a live handle of this stream. */
static handle_t *lookup(zorn_transfer_t *t, uint64_t scope, const char *id)
{
    sweep_locked(t);
    for (handle_t *h = t->list; h; h = h->next)
        if (h->ready && !h->closed && h->scope == scope && strcmp(h->id, id) == 0) return h;
    return NULL;
}

static bool random_id(char out[33])
{
    unsigned char b[16];
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    size_t got = 0;
    while (fd >= 0 && got < sizeof(b)) {
        ssize_t n = read(fd, b + got, sizeof(b) - got);
        if (n > 0) got += (size_t)n;
        else if (!(n < 0 && errno == EINTR)) break;
    }
    if (fd >= 0) close(fd);
    if (got != sizeof(b)) return false;
    static const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(b); i++) {
        out[2 * i] = hex[b[i] >> 4];
        out[2 * i + 1] = hex[b[i] & 15];
    }
    out[32] = '\0';
    return true;
}

/* mu held: admits a new handle against both budgets (pending until ready). */
static handle_t *admit(zorn_transfer_t *t, uint64_t scope, int dir, uint64_t charge, werr_t *e)
{
    sweep_locked(t);
    if (t->live >= t->lim.handles) {
        fail_limit(e, "in_flight", t->lim.handles);
        return NULL;
    }
    if (charge > t->lim.storage - t->used) {
        fail_limit(e, "storage", t->lim.storage);
        return NULL;
    }
    handle_t *h = calloc(1, sizeof(*h));
    if (!h) {
        fail(e, "E_OOM", "cannot allocate a transfer");
        return NULL;
    }
    bool unique = false;
    for (int tries = 0; tries < 4 && !unique; tries++) {
        if (!random_id(h->id)) break;
        unique = true;
        for (const handle_t *o = t->list; o && unique; o = o->next) unique = strcmp(o->id, h->id) != 0;
    }
    if (!unique) {
        free(h);
        fail(e, "E_INTERNAL", "cannot draw a transfer id from /dev/urandom");
        return NULL;
    }
    h->fd = -1;
    h->scope = scope;
    h->dir = dir;
    h->charged = charge;
    h->last_ns = now_ns();
    t->used += charge;
    t->live++;
    h->next = t->list;
    t->list = h;
    return h;
}

static char *staging_path(const zorn_transfer_t *t, const char *id, const char *suffix)
{
    size_t n = strlen(t->gen_dir) + strlen(id) + strlen(suffix) + 8;
    char *p = malloc(n);
    if (p) snprintf(p, n, "%s/xfer-%s%s", t->gen_dir, id, suffix);
    return p;
}

static bool pwrite_all(int fd, const unsigned char *p, size_t n, uint64_t off)
{
    while (n) {
        ssize_t w = pwrite(fd, p, n, (off_t)off);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) {
            if (w == 0) errno = EIO;
            return false;
        }
        p += w;
        n -= (size_t)w;
        off += (uint64_t)w;
    }
    return true;
}

static bool pread_all(int fd, unsigned char *p, size_t n, uint64_t off)
{
    while (n) {
        ssize_t r = pread(fd, p, n, (off_t)off);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) {
            if (r == 0) errno = EIO;
            return false;
        }
        p += r;
        n -= (size_t)r;
        off += (uint64_t)r;
    }
    return true;
}

/* ==== Shared verbs ================================================================ */

typedef struct vcall {
    zorn_transfer_t *t;
    uint64_t scope;
    const zorn_json_doc_t *doc;
    const zorn_json_value_t *params, *id;
    zorn_json_t *reply;
} vcall_t;

static handle_t *verb_handle(vcall_t *c, const char *id, int dir, werr_t *e)
{
    handle_t *h = lookup(c->t, c->scope, id);
    if (!h) {
        fail_state(e, "unknown_transfer", false, 0);
        return NULL;
    }
    if (h->dir != dir) {
        fail_state(e, "wrong_direction", false, 0);
        return NULL;
    }
    h->last_ns = now_ns();
    return h;
}

static bool write_artifact(zorn_json_t *j, uint64_t length, const char *sha)
{
    return zorn_json_key(j, "artifact") && zorn_json_object_begin(j) && kv_u64(j, "length", length) &&
           kv_str(j, "sha256", sha) && zorn_json_object_end(j);
}

static bool v_code_open(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"artifact"};
    uint64_t length;
    char sha[65];
    if (!strict(c->doc, c->params, keys, 1, "params", e) ||
        !get_descriptor(c->doc, c->params, "artifact", &length, sha, e))
        return false;
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = admit(c->t, c->scope, DIR_UP, length, e);
    if (h) {
        h->path = staging_path(c->t, h->id, ".part");
        h->fd = h->path ? open(h->path, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600) : -1;
        if (h->fd < 0) {
            int errnum = h->path ? errno : ENOMEM;
            free(h->path); /* nothing was created */
            h->path = NULL;
            handle_drop(c->t, h);
            h = NULL;
            fail_io(e, "cannot create the upload staging file", errnum);
        } else {
            h->length = length;
            memcpy(h->sha256, sha, sizeof(sha));
            zorn_sha256_init(&h->hash);
            h->ready = true;
        }
    }
    char id[33];
    if (h) memcpy(id, h->id, sizeof(id));
    pthread_mutex_unlock(&c->t->mu);
    if (!h) return false;
    (void)(ok_open(c->reply, 3, c->doc, c->id) && kv_str(c->reply, "transfer_id", id) && ok_close(c->reply));
    return true;
}

static bool v_get_chunk(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"transfer_id", "offset", "length"};
    char id[33];
    uint64_t offset, length;
    if (!strict(c->doc, c->params, keys, 3, "params", e) || !get_xid(c->doc, c->params, id, e) ||
        !get_u64(c->doc, c->params, "offset", &offset, e) || !get_u64(c->doc, c->params, "length", &length, e))
        return false;
    unsigned char *buf = malloc(ZORN_TRANSFER_CHUNK_MAX);
    char *b64 = malloc(B64_MAX + 1);
    if (!buf || !b64) {
        free(buf);
        free(b64);
        return fail(e, "E_OOM", "cannot allocate the chunk buffer");
    }
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = verb_handle(c, id, DIR_DOWN, e);
    bool ok = h != NULL;
    if (ok && (length < 1 || length > ZORN_TRANSFER_CHUNK_MAX)) {
        fail(e, "E_BAD_REQUEST", "length must be between 1 and 65536");
        e->reason = "chunk_length";
        e->field = "length";
        ok = false;
    }
    if (ok && (offset > h->length || length > h->length - offset)) ok = fail_state(e, "range", false, 0);
    if (ok && !pread_all(h->fd, buf, (size_t)length, offset)) ok = fail_io(e, "cannot read the pinned object", errno);
    pthread_mutex_unlock(&c->t->mu);
    if (ok) {
        char sha[65];
        sha_hex(buf, (size_t)length, sha);
        size_t n = zorn_b64_encode(buf, (size_t)length, b64);
        (void)(ok_open(c->reply, 3, c->doc, c->id) && kv_u64(c->reply, "offset", offset) &&
               kv_u64(c->reply, "length", length) && kv_str(c->reply, "sha256", sha) &&
               zorn_json_key(c->reply, "data") && zorn_json_string_n(c->reply, b64, n) && ok_close(c->reply));
    }
    free(buf);
    free(b64);
    return ok;
}

static bool v_put_chunk(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"transfer_id", "chunk"};
    static const char *const chunk_keys[] = {"offset", "length", "sha256", "data"};
    char id[33], sha[65];
    uint64_t offset, length;
    size_t dlen = 0;
    if (!strict(c->doc, c->params, keys, 2, "params", e) || !get_xid(c->doc, c->params, id, e)) return false;
    const zorn_json_value_t *chunk = zorn_json_get(c->doc, c->params, "chunk");
    if (zorn_json_kind(chunk) != ZORN_JSON_OBJECT) return invalid(e, "chunk", "a chunk object");
    const char *data = NULL;
    if (!strict(c->doc, chunk, chunk_keys, 4, "chunk", e) || !get_u64(c->doc, chunk, "offset", &offset, e) ||
        !get_u64(c->doc, chunk, "length", &length, e) || !get_hex(c->doc, chunk, "sha256", 64, sha, e))
        return false;
    if (!(data = zorn_json_get_string(c->doc, zorn_json_get(c->doc, chunk, "data"), &dlen)))
        return invalid(e, "data", "a base64 string");
    unsigned char *buf = malloc(ZORN_TRANSFER_CHUNK_MAX), *old = malloc(ZORN_TRANSFER_CHUNK_MAX);
    if (!buf || !old) {
        free(buf);
        free(old);
        return fail(e, "E_OOM", "cannot allocate the chunk buffer");
    }
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = verb_handle(c, id, DIR_UP, e);
    bool ok = h != NULL;
    if (ok && h->sealed) ok = fail_state(e, "sealed", false, 0);
    long n = 0;
    if (ok && (length < 1 || length > ZORN_TRANSFER_CHUNK_MAX))
        ok = fail_invalid(e, "length", "a chunk carries between 1 and 65536 bytes");
    if (ok && (n = zorn_b64_decode(data, dlen, buf, ZORN_TRANSFER_CHUNK_MAX)) == -1)
        ok = fail_invalid(e, "encoding", "data is not canonical padded base64");
    if (ok && (n < 0 || (uint64_t)n != length))
        ok = fail_invalid(e, "length", "the decoded data does not have the declared length");
    if (ok) {
        char got[65];
        sha_hex(buf, (size_t)length, got);
        if (strcmp(got, sha) != 0) ok = fail_invalid(e, "digest", "the chunk digest does not match its data");
    }
    if (ok && (offset > h->length || length > h->length - offset)) ok = fail_state(e, "range", true, h->prefix);
    if (ok && offset == h->prefix) {
        if (!pwrite_all(h->fd, buf, (size_t)length, offset)) {
            ok = fail_io(e, "cannot write the upload staging file", errno); /* the prefix is unchanged */
        } else {
            zorn_sha256_update(&h->hash, buf, (size_t)length);
            h->prefix += length;
        }
    } else if (ok && offset < h->prefix && length <= h->prefix - offset) {
        if (!pread_all(h->fd, old, (size_t)length, offset)) ok = fail_io(e, "cannot read the upload staging file", errno);
        else if (memcmp(old, buf, (size_t)length) != 0) ok = fail_state(e, "conflict", true, h->prefix);
    } else if (ok) {
        ok = fail_state(e, "range", true, h->prefix);
    }
    uint64_t next = ok ? h->prefix : 0;
    pthread_mutex_unlock(&c->t->mu);
    free(buf);
    free(old);
    if (ok) (void)(ok_open(c->reply, 3, c->doc, c->id) && kv_u64(c->reply, "next_offset", next) && ok_close(c->reply));
    return ok;
}

static bool v_put_status(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"transfer_id"};
    char id[33];
    if (!strict(c->doc, c->params, keys, 1, "params", e) || !get_xid(c->doc, c->params, id, e)) return false;
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = verb_handle(c, id, DIR_UP, e);
    uint64_t next = h ? h->prefix : 0;
    bool sealed = h && h->sealed;
    pthread_mutex_unlock(&c->t->mu);
    if (!h) return false;
    (void)(ok_open(c->reply, 3, c->doc, c->id) && kv_u64(c->reply, "next_offset", next) &&
           zorn_json_key(c->reply, "sealed") && zorn_json_bool(c->reply, sealed) && ok_close(c->reply));
    return true;
}

static bool v_put_seal(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"transfer_id"};
    char id[33], sha[65];
    if (!strict(c->doc, c->params, keys, 1, "params", e) || !get_xid(c->doc, c->params, id, e)) return false;
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = verb_handle(c, id, DIR_UP, e);
    bool ok = h != NULL;
    if (ok && !h->sealed) {
        if (h->prefix < h->length) {
            ok = fail_state(e, "incomplete", true, h->prefix);
        } else {
            /* The prefix equals the declared length (writes never pass it): check the digest. */
            zorn_sha256_t s = h->hash;
            unsigned char d[32];
            char got[65];
            zorn_sha256_final(&s, d);
            zorn_sha256_hex(d, got);
            if (strcmp(got, h->sha256) != 0) {
                handle_drop(c->t, h);
                ok = fail_invalid(e, "digest", "the object digest does not match the declared sha256; the upload "
                                               "is discarded");
            } else {
                (void)fchmod(h->fd, 0400);
                h->sealed = true;
            }
        }
    }
    uint64_t length = ok ? h->length : 0;
    if (ok) memcpy(sha, h->sha256, sizeof(sha));
    pthread_mutex_unlock(&c->t->mu);
    if (ok) (void)(ok_open(c->reply, 3, c->doc, c->id) && write_artifact(c->reply, length, sha) && ok_close(c->reply));
    return ok;
}

static bool v_close(vcall_t *c, werr_t *e)
{
    static const char *const keys[] = {"transfer_id"};
    char id[33];
    if (!strict(c->doc, c->params, keys, 1, "params", e) || !get_xid(c->doc, c->params, id, e)) return false;
    pthread_mutex_lock(&c->t->mu);
    handle_t *h = lookup(c->t, c->scope, id);
    if (h) handle_drop(c->t, h);
    pthread_mutex_unlock(&c->t->mu);
    (void)(ok_open(c->reply, 3, c->doc, c->id) && ok_close(c->reply));
    return true;
}

bool zorn_transfer_verb(zorn_transfer_t *t, uint64_t scope, const zorn_json_doc_t *doc, const zorn_json_value_t *root,
                      const char *method, zorn_json_t *reply)
{
    static const struct {
        const char *name;
        bool (*fn)(vcall_t *c, werr_t *e);
    } verbs[] = {
        {"code_open", v_code_open}, {"get_chunk", v_get_chunk}, {"put_chunk", v_put_chunk},
        {"put_status", v_put_status}, {"put_seal", v_put_seal}, {"transfer_close", v_close},
    };
    size_t i = 0;
    while (i < sizeof(verbs) / sizeof(verbs[0]) && strcmp(verbs[i].name, method) != 0) i++;
    if (i == sizeof(verbs) / sizeof(verbs[0])) return false;
    vcall_t c = {.t = t, .scope = scope, .doc = doc, .params = zorn_json_get(doc, root, "params"),
                 .id = zorn_json_get(doc, root, "id"), .reply = reply};
    werr_t e;
    if (!verbs[i].fn(&c, &e)) reply_werr(reply, doc, c.id, &e);
    return true;
}

/* ==== Framing ======================================================================== */

/* Every number token of a JSON line is an exact integer: digits after an
 * optional sign, without fraction or exponent (the parser would accept 1.0 or
 * 1e3 as integers). No wire 3 member takes another kind of number. */
static bool integer_tokens(const char *p, size_t n)
{
    bool in_string = false;
    for (size_t i = 0; i < n; i++) {
        char c = p[i];
        if (in_string) {
            if (c == '\\') i++;
            else if (c == '"') in_string = false;
        } else if (c == '"') {
            in_string = true;
        } else if (c == '-' || (c >= '0' && c <= '9')) {
            while (i + 1 < n && (p[i + 1] == '.' || p[i + 1] == 'e' || p[i + 1] == 'E' || p[i + 1] == '+' ||
                                 p[i + 1] == '-' || (p[i + 1] >= '0' && p[i + 1] <= '9'))) {
                if (p[i + 1] == '.' || p[i + 1] == 'e' || p[i + 1] == 'E') return false;
                i++;
            }
        }
    }
    return true;
}

static const uint32_t SUPPORTED_3[] = {3};

static zorn_frame_t negotiate(int *phase, const zorn_json_doc_t *doc, const zorn_json_value_t *root, zorn_json_t *reply,
                            bool integers)
{
    static const char *const keys[] = {"v", "id", "method", "params"};
    static const char *const pkeys[] = {"versions"};
    werr_t e;
    size_t len = 0;
    const zorn_json_value_t *idv = zorn_json_get(doc, root, "id");
    const char *id = str_of(doc, idv, &len);
    if (!strict(doc, root, keys, 4, "the request", &e)) {
        (void)(err_open(reply, 2, doc, wire3_id(id, len) ? idv : NULL, e.code, e.message) && write_details(reply, &e) &&
               err_close(reply));
        return ZORN_FRAME_REPLY;
    }
    if (!wire3_id(id, len)) {
        zorn_wire_error(reply, 2, doc, NULL, "E_BAD_REQUEST", "id must be 1-128 characters of [A-Za-z0-9._-]");
        return ZORN_FRAME_REPLY;
    }
    const zorn_json_value_t *params = zorn_json_get(doc, root, "params");
    bool ok = strict(doc, params, pkeys, 1, "params", &e);
    if (ok && !integers) ok = invalid(&e, "versions", "an array of exact integer tokens");
    const zorn_json_value_t *versions = ok ? zorn_json_get(doc, params, "versions") : NULL;
    if (ok && (zorn_json_kind(versions) != ZORN_JSON_ARRAY || members(versions) < 1 || members(versions) > MAX_OFFER))
        ok = invalid(&e, "versions", "a nonempty array of at most 64 distinct versions");
    uint32_t seen[MAX_OFFER];
    size_t n = 0;
    bool three = false;
    for (const zorn_json_value_t *c = ok ? zorn_json_first(versions) : NULL; ok && c; c = zorn_json_next(versions, c)) {
        uint64_t v;
        if (!zorn_json_get_u64(c, &v) || v < 1 || v > UINT32_MAX) {
            ok = invalid(&e, "versions", "an array of distinct versions between 1 and 4294967295");
            break;
        }
        for (size_t k = 0; k < n && ok; k++)
            if (seen[k] == v) ok = invalid(&e, "versions", "an array of distinct versions");
        seen[n++] = (uint32_t)v;
        three |= v == 3;
    }
    if (!ok) {
        (void)(err_open(reply, 2, doc, idv, e.code, e.message) && write_details(reply, &e) && err_close(reply));
        return ZORN_FRAME_REPLY;
    }
    if (!three) {
        protocol_error(reply, 2, doc, idv, SUPPORTED_3, 1, "no offered version is supported; the stream closes");
        return ZORN_FRAME_CLOSE;
    }
    *phase = ZORN_WIRE_3;
    (void)(ok_open(reply, 2, doc, idv) && kv_u64(reply, "version", 3) && ok_close(reply));
    return ZORN_FRAME_REPLY;
}

zorn_frame_t zorn_wire_frame(int *phase, bool legacy, const char *line, size_t len, const zorn_json_doc_t *doc,
                         zorn_json_t *reply, zorn_frame_info_t *info)
{
    static const uint32_t undecided[] = {2, 1};
    if (*phase == ZORN_WIRE_LEGACY) return ZORN_FRAME_LEGACY;
    const zorn_json_value_t *root = zorn_json_root(doc);
    bool object = zorn_json_kind(root) == ZORN_JSON_OBJECT;
    const zorn_json_value_t *v = object ? zorn_json_get(doc, root, "v") : NULL;
    const zorn_json_value_t *idv = object ? zorn_json_get(doc, root, "id") : NULL;
    const char *method = object ? str_of(doc, zorn_json_get(doc, root, "method"), NULL) : NULL;
    uint64_t ver = 0;
    bool has_ver = v && zorn_json_get_u64(v, &ver);
    if (*phase == ZORN_WIRE_UNDECIDED) {
        if (has_ver && ver == 2 && method && strcmp(method, "negotiate") == 0) return negotiate(phase, doc, root, reply, integer_tokens(line, len));
        if (!legacy) {
            protocol_error(reply, 2, doc, idv, undecided, 1, "negotiate wire 3 first; the stream closes");
            return ZORN_FRAME_CLOSE;
        }
        if (has_ver && ver == 3) {
            protocol_error(reply, 2, doc, idv, undecided, 2, "wire 3 needs negotiation first; the stream closes");
            return ZORN_FRAME_CLOSE;
        }
        if (object && (!v || (has_ver && ver == 1))) *phase = ZORN_WIRE_LEGACY;
        return ZORN_FRAME_LEGACY;
    }
    /* Wire 3. */
    if (!object) {
        zorn_wire_error(reply, 3, doc, NULL, "E_BAD_REQUEST", "a request is a JSON object {\"v\":3,\"id\",\"method\",\"params\"}");
        return ZORN_FRAME_REPLY;
    }
    if (!has_ver || ver != 3) {
        protocol_error(reply, 3, doc, idv, SUPPORTED_3, 1, "this stream speaks wire 3 only; the stream closes");
        return ZORN_FRAME_CLOSE;
    }
    if (method && strcmp(method, "negotiate") == 0) {
        protocol_error(reply, 3, doc, idv, SUPPORTED_3, 1, "wire 3 is already selected; the stream closes");
        return ZORN_FRAME_CLOSE;
    }
    size_t idlen = 0;
    const char *id = str_of(doc, idv, &idlen);
    bool good_id = wire3_id(id, idlen);
    werr_t e = {0};
    bool ok = true;
    size_t count = 0;
    for (const zorn_json_value_t *c = zorn_json_first(root); ok && c; c = zorn_json_next(root, c)) {
        size_t len = 0;
        const char *key = zorn_json_get_key(doc, c, &len);
        static const char *const keys[] = {"v", "id", "method", "params", "timeout_ms"};
        size_t k = 0;
        while (k < 5 && !(strlen(keys[k]) == len && memcmp(keys[k], key, len) == 0)) k++;
        if (k == 5) ok = fail_field(&e, "unknown_field", "request", "the request has an unknown member");
        else if (zorn_json_get_n(doc, root, key, len) != c)
            ok = fail_field(&e, "duplicate_field", keys[k], "the request repeats a member");
        if (++count > 5 && ok) ok = fail_field(&e, "duplicate_field", "request", "the request repeats a member");
    }
    const zorn_json_value_t *params = zorn_json_get(doc, root, "params");
    const zorn_json_value_t *timeout = zorn_json_get(doc, root, "timeout_ms");
    if (ok && !good_id) ok = invalid(&e, "id", "1-128 characters of [A-Za-z0-9._-]");
    if (ok && !method) ok = invalid(&e, "method", "a method name");
    if (ok && params && zorn_json_kind(params) != ZORN_JSON_OBJECT) ok = invalid(&e, "params", "an object");
    uint64_t timeout_ms = 0;
    if (ok && timeout && !zorn_json_get_u64(timeout, &timeout_ms)) ok = invalid(&e, "timeout_ms", "an unsigned integer");
    if (ok && !integer_tokens(line, len)) ok = invalid(&e, "number", "an exact integer token (no fraction or exponent)");
    if (!ok) {
        (void)(err_open(reply, 3, doc, good_id ? idv : NULL, e.code, e.message) && write_details(reply, &e) &&
               err_close(reply));
        return ZORN_FRAME_REPLY;
    }
    *info = (zorn_frame_info_t){.method = method, .id = idv, .params = params, .has_timeout = timeout != NULL,
                              .timeout_ms = timeout_ms};
    return ZORN_FRAME_WIRE3;
}

/* ==== Wire 3 host methods: source_open and patch ====================================== */

static int cmp_str(const void *a, const void *b)
{
    return strcmp(*(char *const *)a, *(char *const *)b);
}

static bool wire3_call(const zorn_host_req_t *req, zorn_host_reply_t *reply)
{
    if (req->wire == 3 && req->ctx) return true;
    zorn_json_t *j = zorn_host_reply_error(reply, "E_UNKNOWN_METHOD", "unknown method");
    (void)kv_str(j, "method", req->method);
    return false;
}

static void m_source_open(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    zorn_transfer_t *t = user;
    if (!wire3_call(req, reply)) return;
    zorn_transfer_call_t *call = req->ctx;
    werr_t e;
    const char *const keys[] = {"format"};
    bool ir = req->params && zorn_json_kind(req->params) == ZORN_JSON_OBJECT &&
              zorn_json_first(req->params);
    if (!strict(req->doc, req->params, ir ? keys : NULL, ir ? 1 : 0, "params", &e)) {
        host_werr(reply, &e);
        return;
    }
    if (ir) {
        size_t n;
        const char *format = str_of(req->doc, zorn_json_get(req->doc, req->params, "format"), &n);
        if (!format || n != 2 || memcmp(format, "ir", 2) != 0) {
            invalid(&e, "format", "\"ir\"");
            host_werr(reply, &e);
            return;
        }
    }
    uint64_t commit = 0;
    if (!zorn_store_head_commit(zorn_store_ext_instance(), &commit)) {
        zorn_host_reply_error(reply, "E_NO_STORE", "source_open needs the host's store");
        return;
    }
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(host);
    const char *text = ir ? d->ir_json : d->source_zorn;
    if (!text) text = "";
    size_t len = strlen(text);
    uint32_t ng = 0;
    const char *const *grants = zorn_host_grants(host, &ng);
    zorn_transfer_pin_t *pin = calloc(1, sizeof(*pin));
    char *copy = malloc(len ? len : 1);
    char **granted = calloc(ng ? ng : 1, sizeof(*granted));
    bool ok = pin && copy && granted;
    for (uint32_t i = 0; ok && i < ng; i++) ok = (granted[i] = strdup(grants[i])) != NULL;
    if (!ok) {
        for (uint32_t i = 0; granted && i < ng; i++) free(granted[i]);
        free(granted);
        free(copy);
        free(pin);
        zorn_host_reply_error(reply, "E_OOM", "cannot pin the source");
        return;
    }
    qsort(granted, ng, sizeof(*granted), cmp_str);
    memcpy(copy, text, len);
    pthread_mutex_lock(&t->mu);
    handle_t *h = admit(t, call->scope, DIR_DOWN, len, &e);
    if (h) {
        h->length = len;
        h->commit_id = commit;
        snprintf(h->ir_hash, sizeof(h->ir_hash), "%s", d->ir_hash);
        h->granted = granted;
        h->ngranted = ng;
        h->sealed = true;
    }
    pthread_mutex_unlock(&t->mu);
    if (!h) {
        for (uint32_t i = 0; i < ng; i++) free(granted[i]);
        free(granted);
        free(copy);
        free(pin);
        host_werr(reply, &e);
        return;
    }
    *pin = (zorn_transfer_pin_t){.t = t, .h = h, .text = copy, .len = len};
    call->pin = pin;
    zorn_host_reply_result(reply); /* provisional: zorn_transfer_pin_finish writes the reply */
}

void zorn_transfer_pin_finish(zorn_transfer_call_t *call, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                            bool deliver, zorn_json_t *reply)
{
    zorn_transfer_pin_t *pin = call ? call->pin : NULL;
    if (!pin) return;
    call->pin = NULL;
    zorn_transfer_t *t = pin->t;
    handle_t *h = pin->h;
    werr_t e;
    bool ok = deliver;
    char *path = NULL;
    int fd = -1;
    char sha[65];
    if (ok) {
        path = staging_path(t, h->id, ".pin");
        fd = path ? open(path, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600) : -1;
        if (fd < 0) {
            ok = fail_io(&e, "cannot create the pinned source file", path ? errno : ENOMEM);
            free(path);
            path = NULL;
        } else if (!pwrite_all(fd, (const unsigned char *)pin->text, pin->len, 0)) {
            ok = fail_io(&e, "cannot write the pinned source file", errno);
        } else {
            (void)fchmod(fd, 0400);
            sha_hex(pin->text, pin->len, sha);
        }
    }
    pthread_mutex_lock(&t->mu);
    if (ok) {
        h->fd = fd;
        h->path = path;
        memcpy(h->sha256, sha, sizeof(sha));
        h->last_ns = now_ns();
        h->ready = true;
    } else {
        h->fd = fd;
        h->path = path; /* removed with the handle */
        handle_drop(t, h);
    }
    char xid[33];
    memcpy(xid, h->id, sizeof(xid));
    uint64_t length = pin->len, commit = 0;
    char ir[65] = "";
    if (ok) {
        commit = h->commit_id;
        memcpy(ir, h->ir_hash, sizeof(ir));
    }
    /* granted is immutable once pinned; the handle cannot go while we write: copy under the lock. */
    zorn_json_t out = {0};
    if (ok) {
        bool w = ok_open(&out, 3, doc, id) && kv_str(&out, "transfer_id", xid) && write_artifact(&out, length, sha) &&
                 kv_u64(&out, "commit_id", commit) && kv_str(&out, "ir_hash", ir) && zorn_json_key(&out, "granted") &&
                 zorn_json_array_begin(&out);
        for (uint32_t i = 0; w && i < h->ngranted; i++) w = zorn_json_string(&out, h->granted[i]);
        (void)(w && zorn_json_array_end(&out) && ok_close(&out));
    }
    pthread_mutex_unlock(&t->mu);
    free(pin->text);
    free(pin);
    if (!deliver) {
        zorn_json_destroy(&out);
        return;
    }
    zorn_json_destroy(reply);
    if (ok) *reply = out;
    else reply_werr(reply, doc, id, &e);
}

static bool write_stale(zorn_json_t *j, uint64_t base_commit, const char *base_ir, uint64_t commit, const char *ir)
{
    return kv_u64(j, "base_commit", base_commit) && kv_str(j, "base_ir_hash", base_ir) &&
           kv_u64(j, "commit_id", commit) && kv_str(j, "ir_hash", ir);
}

static void m_patch(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    static const char *const keys[] = {"transfer_id", "proposal_id", "base_commit", "base_ir_hash", "ir_hash",
                                       "added_caps"};
    zorn_transfer_t *t = user;
    if (!wire3_call(req, reply)) return;
    zorn_transfer_call_t *call = req->ctx;
    const zorn_json_doc_t *doc = req->doc;
    const zorn_json_value_t *p = req->params;
    werr_t e;
    char xid[33], proposal[65], base_ir[65], ir[65];
    uint64_t base_commit;
    const char **caps = NULL;
    uint32_t ncaps = 0;
    if (!strict(doc, p, keys, 6, "params", &e) || !get_xid(doc, p, xid, &e) ||
        !get_hex(doc, p, "proposal_id", 64, proposal, &e) || !get_u64(doc, p, "base_commit", &base_commit, &e) ||
        !get_hex(doc, p, "base_ir_hash", 64, base_ir, &e) || !get_hex(doc, p, "ir_hash", 64, ir, &e) ||
        !get_sorted_strings(doc, p, "added_caps", &caps, &ncaps, &e)) {
        host_werr(reply, &e);
        return;
    }
    pthread_mutex_lock(&t->mu);
    handle_t *h = lookup(t, call->scope, xid);
    bool ok = h != NULL;
    if (!ok) fail_state(&e, "unknown_transfer", false, 0);
    else if (h->dir != DIR_UP) ok = fail_state(&e, "wrong_direction", false, 0);
    else if (!h->sealed) ok = fail_state(&e, "incomplete", true, h->prefix);
    char *so_path = ok ? strdup(h->path) : NULL;
    if (ok && !so_path) ok = fail(&e, "E_OOM", "cannot reference the sealed upload");
    if (ok) {
        h->refs++; /* this operation's own reference until it completes */
        h->last_ns = now_ns();
    }
    pthread_mutex_unlock(&t->mu);
    if (!ok) {
        free(caps);
        host_werr(reply, &e);
        return;
    }
    /* At the update point: the exact durable base (DESIGN.md §8.5.1), before any candidate code. */
    uint64_t commit = 0;
    bool have_commit = zorn_store_head_commit(zorn_store_ext_instance(), &commit);
    const char *active_ir = zorn_host_active_descriptor(host)->ir_hash;
    if (!have_commit || commit != base_commit || strcmp(active_ir, base_ir) != 0) {
        zorn_json_t *j = zorn_host_reply_error(reply, "E_PATCH_STALE_BASE",
                                           "the patch base is not the active store commit and program");
        write_stale(j, base_commit, base_ir, commit, active_ir);
        handle_unref(t, h, false);
        free(so_path);
        free(caps);
        return;
    }
    char note[8 + 65];
    snprintf(note, sizeof(note), "managed:%s", proposal);
    zorn_host_patch_args_t a = {.so_path = so_path, .ir_hash = ir, .base_ir_hash = base_ir, .note = note,
                              .probation_ticks = 1, .deadline_ms = 200, .snapshot_full = true,
                              .grant = caps, .grant_count = ncaps};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    uint64_t old_gen = 0, new_gen = 0;
    bool migrated = false;
    ok = zorn_host_patch(host, &a, &err, &old_gen, &new_gen, &migrated);
    handle_unref(t, h, ok);
    free(so_path);
    free(caps);
    if (!ok) {
        zorn_host_reply_host_error(reply, &err);
        return;
    }
    uint64_t new_commit = 0;
    (void)zorn_store_head_commit(zorn_store_ext_instance(), &new_commit);
    zorn_json_t *j = zorn_host_reply_result(reply);
    (void)(kv_u64(j, "old_gen", old_gen) && kv_u64(j, "new_gen", new_gen) && zorn_json_key(j, "migrated") &&
           zorn_json_bool(j, migrated) && kv_u64(j, "probation_ticks", 1) && kv_u64(j, "commit_id", new_commit));
}

/* ==== The zorn-host extension and the seed bootstrap ============================== */

#define SCOPE_CONTROL ZORN_TRANSFER_SCOPE_CONTROL

static struct {
    bool await_seed, any;
    zorn_transfer_limits_t lim;
} xo = {.lim = {ZORN_TRANSFER_DEFAULT_STORAGE, ZORN_TRANSFER_DEFAULT_HANDLES, ZORN_TRANSFER_DEFAULT_IDLE_MS}};

static struct {
    zorn_transfer_t *table;
    int fd;
    char so_path[4096];
    char *id;        /* install_seed request id, once accepted */
    char *reply;     /* its success reply line */
    char *left;      /* stream bytes past the install_seed line */
    size_t left_len;
    bool answered;
} xs = {.fd = -1};

static void ext_close(void)
{
    zorn_transfer_destroy(xs.table);
    xs.table = NULL;
    free(xs.id);
    free(xs.reply);
    free(xs.left);
    xs.id = xs.reply = xs.left = NULL;
}

static bool parse_count(const char *s, uint64_t max, uint64_t *out)
{
    uint64_t v = 0;
    if (!s || !*s) return false;
    for (const char *p = s; *p; p++) {
        if (*p < '0' || *p > '9' || v > (UINT64_MAX - 9) / 10) return false;
        v = v * 10 + (uint64_t)(*p - '0');
    }
    if (v < 1 || v > max) return false;
    *out = v;
    return true;
}

static int ext_parse_flag(const char *flag, const char *value)
{
    uint64_t v;
    if (strcmp(flag, "--await-seed") == 0) {
        xo.await_seed = xo.any = true;
        return 1;
    }
    if (strcmp(flag, "--transfer-storage") == 0) {
        if (!parse_count(value, UINT64_MAX, &v)) return -1;
        xo.lim.storage = v;
    } else if (strcmp(flag, "--transfer-handles") == 0) {
        if (!parse_count(value, UINT32_MAX, &v)) return -1;
        xo.lim.handles = (uint32_t)v;
    } else if (strcmp(flag, "--transfer-idle-ms") == 0) {
        if (!parse_count(value, UINT32_MAX, &v)) return -1;
        xo.lim.idle_ms = (uint32_t)v;
    } else {
        return 0;
    }
    xo.any = true;
    return 2;
}

void zorn_transfer_ext_bind(int control_fd)
{
    xs.fd = control_fd;
}

/* -- Seed phase: one blocking stream on the initial thread -- */

typedef struct seed {
    int fd, phase;
    char *in;
    size_t len, cap;
    bool eof;
    const zorn_host_config_t *cfg;
    zorn_host_error_t *err;
} seed_t;

static bool send_line(int fd, const char *data, size_t len)
{
    for (size_t done = 0, total = len + 1; done < total;) {
        ssize_t n = done < len ? send(fd, data + done, len - done, MSG_NOSIGNAL) : send(fd, "\n", 1, MSG_NOSIGNAL);
        if (n > 0) {
            done += (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd p = {.fd = fd, .events = POLLOUT};
            if (poll(&p, 1, 30000) > 0) continue;
        }
        return false;
    }
    return true;
}

static bool send_json(int fd, zorn_json_t *j)
{
    bool ok = zorn_json_data(j) && send_line(fd, zorn_json_data(j), zorn_json_size(j));
    zorn_json_destroy(j);
    return ok;
}

static bool same_grants(const zorn_host_config_t *cfg, const char *const *g, uint32_t n)
{
    uint32_t have = cfg->grants_set ? cfg->grant_count : 0;
    char **sorted = calloc(have ? have : 1, sizeof(*sorted));
    if (!sorted) return false;
    uint32_t m = 0;
    for (uint32_t i = 0; i < have; i++) {
        bool dup = false;
        for (uint32_t k = 0; k < m && !dup; k++) dup = strcmp(sorted[k], cfg->grants[i]) == 0;
        if (!dup) sorted[m++] = (char *)cfg->grants[i];
    }
    qsort(sorted, m, sizeof(*sorted), cmp_str);
    bool same = m == n;
    for (uint32_t i = 0; same && i < n; i++) same = strcmp(sorted[i], g[i]) == 0;
    free(sorted);
    return same;
}

/* install_seed: 1 installed, 0 refused (reply written). */
static int install_seed(seed_t *s, const zorn_json_doc_t *doc, const zorn_json_value_t *root, zorn_json_t *reply)
{
    static const char *const keys[] = {"transfer_id", "ir_hash", "granted"};
    const zorn_json_value_t *idv = zorn_json_get(doc, root, "id");
    const zorn_json_value_t *p = zorn_json_get(doc, root, "params");
    werr_t e;
    char xid[33], ir[65];
    const char **granted = NULL;
    uint32_t ng = 0;
    if (!strict(doc, p, keys, 3, "params", &e) || !get_xid(doc, p, xid, &e) ||
        !get_hex(doc, p, "ir_hash", 64, ir, &e) || !get_sorted_strings(doc, p, "granted", &granted, &ng, &e)) {
        reply_werr(reply, doc, idv, &e);
        return 0;
    }
    bool same = same_grants(s->cfg, granted, ng);
    free(granted);
    if (!same) {
        fail_field(&e, "granted_mismatch", "granted", "granted must equal the bootstrap grant set");
        reply_werr(reply, doc, idv, &e);
        return 0;
    }
    zorn_transfer_t *t = xs.table;
    pthread_mutex_lock(&t->mu);
    handle_t *h = lookup(t, SCOPE_CONTROL, xid);
    bool ok = h != NULL;
    if (!ok) fail_state(&e, "unknown_transfer", false, 0);
    else if (h->dir != DIR_UP) ok = fail_state(&e, "wrong_direction", false, 0);
    else if (!h->sealed) ok = fail_state(&e, "incomplete", true, h->prefix);
    if (ok) h->refs++;
    pthread_mutex_unlock(&t->mu);
    if (!ok) {
        reply_werr(reply, doc, idv, &e);
        return 0;
    }
    /* The probed program must be the checked one before the store exists. */
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    char *name = NULL, probed[65] = "";
    if (!zorn_store_probe(h->path, s->cfg->gen_dir, &name, probed, &err)) {
        handle_unref(t, h, false);
        (void)(err_open(reply, 3, doc, idv, err.code ? err.code : "E_LOAD_FAILED", err.message) && err_close(reply));
        return 0;
    }
    free(name);
    if (strcmp(probed, ir) != 0) {
        handle_unref(t, h, false);
        (void)(err_open(reply, 3, doc, idv, "E_BUNDLE_MISMATCH", "the sealed code is not the checked seed program") &&
               kv_str(reply, "expected", ir) && kv_str(reply, "loaded", probed) && err_close(reply));
        return 0;
    }
    int n = snprintf(xs.so_path, sizeof(xs.so_path), "%s/seed-%ld.so", s->cfg->gen_dir, (long)getpid());
    size_t idlen = 0;
    const char *id = zorn_json_get_string(doc, idv, &idlen);
    pthread_mutex_lock(&t->mu);
    h->refs--;
    ok = n > 0 && (size_t)n < sizeof(xs.so_path) && rename(h->path, xs.so_path) == 0;
    int errnum = errno;
    if (ok) {
        free(h->path); /* the file now belongs to the bootstrap */
        h->path = NULL;
    }
    handle_drop(t, h); /* install_seed consumes the transfer */
    pthread_mutex_unlock(&t->mu);
    if (!ok) {
        fail_io(&e, "cannot keep the sealed seed", errnum);
        reply_werr(reply, doc, idv, &e);
        return 0;
    }
    if (!(xs.id = strndup(id, idlen))) {
        fail(&e, "E_OOM", "cannot keep the request id");
        reply_werr(reply, doc, idv, &e);
        unlink(xs.so_path);
        return 0;
    }
    return 1;
}

static void seed_ping(zorn_json_t *reply, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    (void)(ok_open(reply, 3, doc, id) && kv_u64(reply, "pid", (uint64_t)getpid()) && zorn_json_key(reply, "cell_name") &&
           zorn_json_null(reply) && kv_str(reply, "status", "awaiting_seed") && kv_u64(reply, "step_running_ms", 0) &&
           kv_u64(reply, "queued", 0) && ok_close(reply));
}

static bool host_method(const char *m)
{
    static const char *const names[] = {"inspect", "state", "checkpoint", "resume", "shutdown", "source_open", "patch"};
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++)
        if (strcmp(names[i], m) == 0) return true;
    return false;
}

/* One line: 1 installed, 0 continue, -1 close. */
static int seed_line(seed_t *s, const char *line, size_t len)
{
    size_t i = 0;
    while (i < len && (line[i] == ' ' || line[i] == '\t' || line[i] == '\r')) i++;
    if (i == len) return 0;
    zorn_json_doc_t doc = {0};
    zorn_json_t reply = {0};
    zorn_json_error_t perr = {0};
    int result = 0;
    if (!zorn_json_parse(&doc, line, len, &perr)) {
        zorn_wire_error(&reply, s->phase == ZORN_WIRE_3 ? 3 : 2, NULL, NULL, "E_BAD_REQUEST", "the request is not valid JSON");
        return send_json(s->fd, &reply) ? 0 : -1;
    }
    zorn_frame_info_t info;
    switch (zorn_wire_frame(&s->phase, false, line, len, &doc, &reply, &info)) {
    case ZORN_FRAME_CLOSE:
        result = -1;
        break;
    case ZORN_FRAME_REPLY:
    case ZORN_FRAME_LEGACY: /* not reachable without legacy */
        break;
    case ZORN_FRAME_WIRE3:
        if (strcmp(info.method, "ping") == 0) {
            seed_ping(&reply, &doc, info.id);
        } else if (strcmp(info.method, "install_seed") == 0) {
            result = install_seed(s, &doc, zorn_json_root(&doc), &reply);
        } else if (zorn_transfer_verb(xs.table, SCOPE_CONTROL, &doc, zorn_json_root(&doc), info.method, &reply)) {
            /* replied */
        } else if (host_method(info.method)) {
            (void)(err_open(&reply, 3, &doc, info.id, "E_CELL_BUSY", "the host awaits its seed (install_seed)") &&
                   kv_str(&reply, "reason", "awaiting_seed") && err_close(&reply));
        } else {
            (void)(err_open(&reply, 3, &doc, info.id, "E_UNKNOWN_METHOD", "unknown method") &&
                   kv_str(&reply, "method", info.method) && err_close(&reply));
        }
        break;
    }
    zorn_json_doc_destroy(&doc);
    if (result == 1) {
        zorn_json_destroy(&reply); /* answered after the bootstrap */
        return 1;
    }
    if (!send_json(s->fd, &reply)) return -1;
    return result;
}

static bool signal_pending(void)
{
    sigset_t set;
    return sigpending(&set) == 0 && (sigismember(&set, SIGINT) == 1 || sigismember(&set, SIGTERM) == 1);
}

/* 1 installed, 0 the peer left (EOF, signal or a closing refusal). */
static int seed_serve(seed_t *s)
{
    for (;;) {
        for (;;) {
            char *nl = s->len ? memchr(s->in, '\n', s->len) : NULL;
            size_t len, consume;
            if (nl) {
                len = (size_t)(nl - s->in);
                consume = len + 1;
            } else if (s->len > ZORN_RPC_MAX_REQUEST) {
                zorn_json_t reply = {0};
                (void)(err_open(&reply, s->phase == ZORN_WIRE_3 ? 3 : 2, NULL, NULL, "E_BAD_REQUEST",
                                "the request line exceeds 1 MiB (1048576 bytes without its newline); the stream "
                                "closes") &&
                       kv_u64(&reply, "limit_bytes", ZORN_RPC_MAX_REQUEST) && err_close(&reply));
                (void)send_json(s->fd, &reply);
                return 0;
            } else if (s->eof && s->len) {
                len = consume = s->len;
            } else {
                break;
            }
            int r = seed_line(s, s->in, len);
            memmove(s->in, s->in + consume, s->len - consume);
            s->len -= consume;
            if (r) return r > 0;
        }
        if (s->eof) return 0;
        uint64_t next = zorn_transfer_next_expiry(xs.table), now = now_ns();
        int timeout = 100; /* also the bound on noticing SIGINT/SIGTERM, which stay blocked */
        if (next && next > now && (next - now) / NS_PER_MS < 100) timeout = (int)((next - now) / NS_PER_MS) + 1;
        if (next && next <= now) timeout = 0;
        struct pollfd p = {.fd = s->fd, .events = POLLIN};
        int n = poll(&p, 1, timeout);
        if (signal_pending()) return 0;
        zorn_transfer_sweep(xs.table);
        if (n <= 0) continue;
        if (s->len == s->cap) {
            size_t cap = s->cap ? 2 * s->cap : 65536;
            if (cap > (size_t)ZORN_RPC_MAX_REQUEST + 1) cap = (size_t)ZORN_RPC_MAX_REQUEST + 1;
            if (cap == s->cap) continue; /* full: the oversized check above answers */
            char *q = realloc(s->in, cap);
            if (!q) return 0;
            s->in = q;
            s->cap = cap;
        }
        ssize_t r = recv(s->fd, s->in + s->len, s->cap - s->len, 0);
        if (r > 0) s->len += (size_t)r;
        else if (r == 0) s->eof = true;
        else if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) s->eof = true;
    }
}

static bool store_not_empty(const char *dir)
{
    size_t n = strlen(dir) + 32;
    char *path = malloc(n);
    if (!path) return true;
    snprintf(path, n, "%s/journal.ndjson", dir);
    struct stat st;
    bool used = stat(path, &st) == 0 && (!S_ISREG(st.st_mode) || st.st_size > 0);
    free(path);
    return used;
}

static bool ext_pre_create(zorn_host_config_t *cfg, zorn_host_error_t *err)
{
    if (!cfg->controlled) {
        if (!xo.any) return true;
        zorn_host_error_set(err, "E_USAGE", "%s --control-fd",
                          xo.await_seed ? "--await-seed needs"
                                        : "--transfer-storage, --transfer-handles and --transfer-idle-ms need");
        zorn_host_error_str(err, "flag", xo.await_seed ? "--await-seed" : "--transfer-storage");
        return false;
    }
    const char *store = zorn_store_ext_dir();
    if (xo.await_seed) {
        if (cfg->so_path) {
            zorn_host_error_set(err, "E_USAGE", "--await-seed takes no cell .so: the seed arrives on the control stream");
            zorn_host_error_str(err, "flag", "--await-seed");
            return false;
        }
        if (!store || !*store) {
            zorn_host_error_set(err, "E_USAGE", "--await-seed needs --store DIR");
            zorn_host_error_str(err, "flag", "--await-seed");
            return false;
        }
        if (store_not_empty(store)) {
            zorn_host_error_set(err, "E_STORE_MISMATCH", "--await-seed needs an empty store: %s already has a journal",
                              store);
            zorn_host_error_str(err, "reason", "not_empty");
            zorn_host_error_str(err, "store_dir", store);
            return false;
        }
    }
    if (!(xs.table = zorn_transfer_create(cfg->gen_dir, &xo.lim))) {
        zorn_host_error_set(err, "E_OOM", "cannot allocate the transfer table");
        return false;
    }
    atexit(ext_close);
    if (!xo.await_seed) return true;
    if (!cfg->grants_set) { /* the bootstrap grants are exactly --grant */
        cfg->grants = NULL;
        cfg->grant_count = 0;
        cfg->grants_set = true;
    }
    seed_t s = {.fd = xs.fd, .phase = ZORN_WIRE_UNDECIDED, .cfg = cfg, .err = err};
    int r = s.fd >= 0 ? seed_serve(&s) : 0;
    if (r != 1) {
        /* No seed: leave without a store (DESIGN.md §8.5.1). */
        free(s.in);
        ext_close();
        zorn_rpc_remove_gen_dir(cfg->gen_dir);
        exit(0);
    }
    if (s.len) {
        xs.left = s.in; /* handed to the RPC server */
        xs.left_len = s.len;
    } else {
        free(s.in);
    }
    cfg->so_path = xs.so_path;
    return true;
}

static bool ext_post_create(zorn_host_t *host, zorn_host_error_t *err)
{
    if (!xs.table) return true;
    if (!zorn_host_register_method(host, "wire3.source_open", m_source_open, xs.table) ||
        !zorn_host_register_method(host, "wire3.patch", m_patch, xs.table)) {
        zorn_host_error_set(err, "E_OOM", "cannot register the wire 3 methods");
        return false;
    }
    if (!xs.id) return true;
    uint64_t commit = 0;
    if (!zorn_store_head_commit(zorn_store_ext_instance(), &commit)) {
        zorn_host_error_set(err, "E_INIT_FAILED", "the seed bootstrap produced no root commit");
        return false;
    }
    zorn_json_t j = {0};
    bool ok = zorn_json_object_begin(&j) && kv_u64(&j, "v", 3) && kv_str(&j, "id", xs.id) && zorn_json_key(&j, "ok") &&
         zorn_json_bool(&j, true) && zorn_json_key(&j, "result") && zorn_json_object_begin(&j) &&
         kv_u64(&j, "commit_id", commit) && kv_u64(&j, "generation", zorn_host_generation(host)) &&
         kv_str(&j, "ir_hash", zorn_host_active_descriptor(host)->ir_hash) && ok_close(&j) && zorn_json_data(&j);
    if (ok) ok = (xs.reply = strdup(zorn_json_data(&j))) != NULL;
    zorn_json_destroy(&j);
    if (!ok) zorn_host_error_set(err, "E_OOM", "cannot build the install_seed reply");
    return ok;
}

void zorn_transfer_ext_rpc_config(struct zorn_rpc_config *cfg)
{
    if (!xs.table || cfg->dir) return;
    cfg->transfers = xs.table;
    if (xs.reply) {
        cfg->wire3 = true;
        cfg->initial_reply = xs.reply;
        cfg->initial_input = xs.left;
        cfg->initial_input_len = xs.left_len;
        xs.answered = true;
    }
}

void zorn_transfer_seed_failed(const char *startup_error_json)
{
    if (!xs.id || xs.answered || xs.fd < 0 || !startup_error_json || startup_error_json[0] != '{') return;
    xs.answered = true;
    size_t n = strlen(xs.id) + strlen(startup_error_json) + 32;
    char *line = malloc(n);
    if (!line) return;
    /* {"ok":false,"error":{...}} becomes {"v":3,"id":ID,"ok":false,"error":{...}} */
    int len = snprintf(line, n, "{\"v\":3,\"id\":\"%s\",%s", xs.id, startup_error_json + 1);
    if (len > 0 && (size_t)len < n) (void)send_line(xs.fd, line, (size_t)len);
    free(line);
}

const zorn_host_ext_t zorn_ext_transfer = {
    .name = "transfer",
    .usage = "--await-seed (needs --control-fd and --store DIR, no cell .so), --transfer-storage BYTES, "
             "--transfer-handles N and --transfer-idle-ms MS (positive integers; need --control-fd)",
    .parse_flag = ext_parse_flag,
    .pre_create = ext_pre_create,
    .post_create = ext_post_create,
};
