#define _XOPEN_SOURCE 700
/* libFuzzer target: request framing and validation of the RPC server
 * (src/rpc.c, DESIGN.md §8.2, include/zorn_rpc.h "Wire limits").
 *
 * The input is the byte stream one client sends on a standalone connection.
 * The harness compiles src/rpc.c into this translation unit to reach its
 * static connection code, and drives one connection in a single thread in the
 * order of rpc_main: conn_read, deliver_done, process_lines, conn_flush. The
 * cell thread is played in between by claim and execute. The stream reaches
 * the server through a nonblocking AF_UNIX socketpair, written in chunks
 * whose sizes derive from the input, so lines arrive split at arbitrary
 * points; the write side is shut down at the end (end of stream).
 *
 * Only the host is replaced, at link time (-Wl,--wrap, see the Makefile):
 * zorn_host_request answers {"result":{"method":...}} for every queued request,
 * and the accessors used by ping and interrupt return fixed values.
 *
 * Asserted for every input, independently of rpc.c's own parser:
 *   - each complete non-blank line of at most ZORN_RPC_MAX_REQUEST bytes, and an
 *     unterminated non-blank last line, is answered by exactly one reply line,
 *     in order; blank lines (spaces, tabs, CRs) are not answered;
 *   - a longer line is answered with E_BAD_REQUEST and the connection closes:
 *     nothing after it is answered;
 *   - every reply is a JSON object {"v":1,"id","ok":bool,...} whose id is the
 *     request's string or integer id (else null), with E_BAD_REQUEST exactly for
 *     lines that are not JSON objects with a "method" string, "v" 1, "params"
 *     an object or null and "timeout_ms" a non-negative integer or null;
 *   - nothing is left queued or outstanding, and nothing leaks.
 *
 * Known issue tolerated unless built with -DZORN_FUZZ_STRICT: tk-54fc62 (a method
 * containing a NUL byte is dispatched by its prefix), see classify. */
#include "../src/rpc.c"

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size);

#define REQUIRE(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: fuzz_rpc invariant failed: %s\n", __FILE__, __LINE__, #cond); \
        abort(); \
    } \
} while (0)

/* ---- The host, replaced at link time ------------------------------------------ */

const char *__wrap_zorn_host_cell_name(const zorn_host_t *host);
uint64_t __wrap_zorn_host_step_started_ns(const zorn_host_t *host);
zorn_guard_t *__wrap_zorn_host_guard(zorn_host_t *host);
bool __wrap_zorn_guard_request(zorn_guard_t *guard, uint32_t poll_flags);
void __wrap_zorn_host_request(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                            zorn_json_t *reply);

const char *__wrap_zorn_host_cell_name(const zorn_host_t *host)
{
    (void)host;
    return "fuzz";
}

uint64_t __wrap_zorn_host_step_started_ns(const zorn_host_t *host)
{
    (void)host;
    return 0;
}

zorn_guard_t *__wrap_zorn_host_guard(zorn_host_t *host)
{
    (void)host;
    return NULL;
}

bool __wrap_zorn_guard_request(zorn_guard_t *guard, uint32_t poll_flags)
{
    (void)guard;
    (void)poll_flags;
    return false;
}

void __wrap_zorn_host_request(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                            zorn_json_t *reply)
{
    (void)host;
    size_t len = 0;
    const char *method = zorn_json_get_string(doc, zorn_json_get(doc, request, "method"), &len);
    REQUIRE(method != NULL); /* handle_line queues only requests with a method */
    (void)(envelope(reply, doc, zorn_json_get(doc, request, "id"), true) && zorn_json_key(reply, "result") &&
           zorn_json_object_begin(reply) && zorn_json_key(reply, "method") &&
           zorn_json_string_n(reply, method, len) && zorn_json_object_end(reply) && zorn_json_object_end(reply));
}

/* ---- The expected replies, from the framing rules ------------------------------ */

enum { EXP_BAD, EXP_PING, EXP_INTERRUPT, EXP_QUEUED, EXP_OVERSIZED };

typedef struct {
    int what;
    zorn_json_doc_t doc; /* the request, when it parsed */
    const zorn_json_value_t *id;
    const char *method;
    size_t method_len;
    bool known_nul_method; /* tk-54fc62, see classify */
} expect_t;

static bool is_blank(const uint8_t *p, size_t n)
{
    for (size_t i = 0; i < n; i++)
        if (p[i] != ' ' && p[i] != '\t' && p[i] != '\r') return false;
    return true;
}

static void classify(const uint8_t *line, size_t len, expect_t *e)
{
    *e = (expect_t){.what = EXP_BAD};
    if (!zorn_json_parse(&e->doc, (const char *)line, len, NULL)) return;
    const zorn_json_value_t *root = zorn_json_root(&e->doc);
    if (zorn_json_kind(root) != ZORN_JSON_OBJECT) return;
    e->id = zorn_json_get(&e->doc, root, "id");
    const zorn_json_value_t *v = zorn_json_get(&e->doc, root, "v");
    const zorn_json_value_t *params = zorn_json_get(&e->doc, root, "params");
    const zorn_json_value_t *timeout = zorn_json_get(&e->doc, root, "timeout_ms");
    e->method = zorn_json_get_string(&e->doc, zorn_json_get(&e->doc, root, "method"), &e->method_len);
    uint64_t u;
    if (!e->method) return;
    if (v && !(zorn_json_get_u64(v, &u) && u == 1)) return;
    if (params && zorn_json_kind(params) != ZORN_JSON_OBJECT && zorn_json_kind(params) != ZORN_JSON_NULL) return;
    if (timeout && zorn_json_kind(timeout) != ZORN_JSON_NULL && !zorn_json_get_u64(timeout, &u)) return;
    if (e->method_len == 4 && !memcmp(e->method, "ping", 4)) e->what = EXP_PING;
    else if (e->method_len == 9 && !memcmp(e->method, "interrupt", 9)) e->what = EXP_INTERRUPT;
    else e->what = EXP_QUEUED;
#ifndef ZORN_FUZZ_STRICT
    /* Known issue tk-54fc62: rpc.c and host.c dispatch a method by its C string,
     * so "ping\u0000x" is answered as ping. Only the dispatch assertion is
     * skipped for a valid request whose method contains a NUL byte; remove this
     * tolerance with the fix (make fuzz-replay checks the reproducer
     * fuzz/crashes/rpc-method-embedded-nul in both builds). */
    e->known_nul_method = memchr(e->method, '\0', e->method_len) != NULL;
#endif
}

/* The id written back: the request's string or integer id, otherwise null. */
static void check_id(const expect_t *e, const zorn_json_doc_t *rdoc, const zorn_json_value_t *rid)
{
    REQUIRE(rid != NULL);
    size_t a = 0, b = 0;
    int64_t i, j;
    uint64_t u, w;
    const char *s = e->id ? zorn_json_get_string(&e->doc, e->id, &a) : NULL;
    if (s) {
        const char *t = zorn_json_get_string(rdoc, rid, &b);
        REQUIRE(t && a == b && memcmp(s, t, a) == 0);
    } else if (e->id && zorn_json_get_i64(e->id, &i)) {
        REQUIRE(zorn_json_get_i64(rid, &j) && i == j);
    } else if (e->id && zorn_json_get_u64(e->id, &u)) {
        REQUIRE(zorn_json_kind(rid) == ZORN_JSON_U64 && zorn_json_get_u64(rid, &w) && u == w);
    } else {
        REQUIRE(zorn_json_kind(rid) == ZORN_JSON_NULL);
    }
}

static void check_reply(const expect_t *e, const char *line, size_t len)
{
    zorn_json_doc_t doc = {0};
    REQUIRE(zorn_json_parse_artifact(&doc, line, len, NULL));
    const zorn_json_value_t *root = zorn_json_root(&doc);
    REQUIRE(zorn_json_kind(root) == ZORN_JSON_OBJECT);
    uint64_t v;
    bool ok;
    REQUIRE(zorn_json_get_u64(zorn_json_get(&doc, root, "v"), &v) && v == 1);
    REQUIRE(zorn_json_get_bool(zorn_json_get(&doc, root, "ok"), &ok));
    if (e->what == EXP_OVERSIZED) {
        REQUIRE(zorn_json_kind(zorn_json_get(&doc, root, "id")) == ZORN_JSON_NULL);
    } else {
        check_id(e, &doc, zorn_json_get(&doc, root, "id"));
    }
    const zorn_json_value_t *result = zorn_json_get(&doc, root, "result");
    const zorn_json_value_t *error = zorn_json_get(&doc, root, "error");
    const char *code = zorn_json_get_string(&doc, zorn_json_get(&doc, error, "code"), NULL);
    size_t mlen = 0;
    const char *method;
    switch (e->known_nul_method ? -1 : e->what) {
    case EXP_BAD:
    case EXP_OVERSIZED:
        REQUIRE(!ok && code && !strcmp(code, "E_BAD_REQUEST"));
        REQUIRE(zorn_json_kind(zorn_json_get(&doc, error, "message")) == ZORN_JSON_STRING);
        REQUIRE(zorn_json_kind(zorn_json_get(&doc, error, "details")) == ZORN_JSON_OBJECT);
        break;
    case EXP_PING:
        REQUIRE(ok && zorn_json_kind(result) == ZORN_JSON_OBJECT);
        REQUIRE(zorn_json_get(&doc, result, "pid") && zorn_json_get(&doc, result, "queued"));
        break;
    case EXP_INTERRUPT:
        REQUIRE(ok && zorn_json_kind(zorn_json_get(&doc, result, "interrupted")) == ZORN_JSON_BOOL);
        break;
    case -1: /* tk-54fc62: accepted, but which method answered is not checked */
        REQUIRE(ok);
        break;
    case EXP_QUEUED:
        method = zorn_json_get_string(&doc, zorn_json_get(&doc, result, "method"), &mlen);
        REQUIRE(ok && method && mlen == e->method_len && !memcmp(method, e->method, mlen));
        break;
    }
    zorn_json_doc_destroy(&doc);
}

/* ---- One connection ------------------------------------------------------------- */

static zorn_rpc_t *server_new(void)
{
    zorn_rpc_t *s = calloc(1, sizeof(*s));
    REQUIRE(s != NULL);
    s->listen_fd = s->wake[0] = s->wake[1] = s->cell_wake[0] = s->cell_wake[1] = -1;
    s->timeout_ms = ZORN_RPC_DEFAULT_TIMEOUT_MS;
    atomic_init(&s->status, ZORN_HOST_RUNNING);
    atomic_init(&s->pending, 0u);
    pthread_condattr_t attr;
    REQUIRE(pthread_condattr_init(&attr) == 0);
    REQUIRE(pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0 && pthread_cond_init(&s->cv, &attr) == 0);
    pthread_condattr_destroy(&attr);
    REQUIRE(pthread_mutex_init(&s->mu, NULL) == 0);
    s->sync_ready = true;
    REQUIRE(pipe(s->wake) == 0 && pipe(s->cell_wake) == 0);
    for (int i = 0; i < 2; i++) REQUIRE(configure_fd(s->wake[i]) && configure_fd(s->cell_wake[i]));
    return s;
}

typedef struct {
    char *data;
    size_t len, cap;
} out_t;

static void drain(int fd, out_t *o)
{
    for (;;) {
        if (o->cap - o->len < 4096) {
            size_t cap = o->cap ? 2 * o->cap : 8192;
            char *p = realloc(o->data, cap);
            REQUIRE(p != NULL);
            o->data = p;
            o->cap = cap;
        }
        ssize_t n = recv(fd, o->data + o->len, o->cap - o->len, 0);
        if (n > 0) o->len += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else break; /* EAGAIN, end of stream or reset */
    }
}

/* Deterministic chunk sizes: tiny, line-sized and large writes. */
static size_t next_chunk(uint32_t *state)
{
    static const size_t sizes[] = {1, 2, 3, 7, 16, 61, 128, 509, 4096, 65536};
    *state = *state * 1103515245u + 12345u;
    return sizes[(*state >> 16) % (sizeof(sizes) / sizeof(sizes[0]))];
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    zorn_rpc_t *s = server_new();
    int sv[2];
    REQUIRE(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    REQUIRE(configure_fd(sv[0]) && configure_fd(sv[1]));
    REQUIRE(add_conn(s, sv[0]));
    conn_t *c = s->conns[0];

    uint32_t seed = 2166136261u;
    for (size_t i = 0; i < size; i++) seed = (seed ^ data[i]) * 16777619u;
    out_t out = {0};
    size_t sent = 0;
    bool shut = false, done = false;
    /* Every round sends at least one byte or ends the stream; then the server
     * must finish within a few rounds. */
    for (size_t round = 0; !done; round++) {
        REQUIRE(round <= size + 64);
        if (sent < size) {
            size_t want = next_chunk(&seed);
            if (want > size - sent) want = size - sent;
            ssize_t n = send(sv[1], data + sent, want, MSG_NOSIGNAL);
            if (n > 0) sent += (size_t)n;
            else REQUIRE(n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR ||
                                   errno == EPIPE || errno == ECONNRESET));
        }
        if (sent == size && !shut) {
            shutdown(sv[1], SHUT_WR);
            shut = true;
        }
        conn_read(c);
        deliver_done(s);
        /* process_lines stops at a queued request; the cell thread runs it at once. */
        for (bool more = true; more;) {
            process_lines(s, c);
            more = false;
            for (req_t *r; (r = claim(s));) {
                execute(s, r);
                more = true;
            }
            deliver_done(s);
        }
        for (size_t before = SIZE_MAX; before != out.len;) {
            before = out.len;
            conn_flush(c);
            drain(sv[1], &out);
        }
        bool idle = c->out_off == c->out_len;
        if (c->dead || (c->closing && idle) || (c->eof && !c->inflight && !c->in_len && idle)) {
            if (c->closing && !c->dead) shutdown(c->fd, SHUT_RDWR);
            done = true;
        }
    }
    drain(sv[1], &out);
    REQUIRE(!c->dead);
    REQUIRE(s->qhead == NULL && s->queued == 0 && s->outstanding == NULL && c->inflight == NULL);

    /* Compare the replies with the lines of the input. */
    size_t at = 0, pos = 0;
    while (pos < size) {
        const uint8_t *nl = memchr(data + pos, '\n', size - pos);
        size_t len = nl ? (size_t)(nl - (data + pos)) : size - pos;
        expect_t e = {.what = len > ZORN_RPC_MAX_REQUEST ? EXP_OVERSIZED : EXP_BAD};
        bool answer = true;
        if (e.what != EXP_OVERSIZED) {
            answer = !is_blank(data + pos, len);
            if (answer) classify(data + pos, len, &e);
        }
        if (answer) {
            const char *end = at < out.len ? memchr(out.data + at, '\n', out.len - at) : NULL;
            REQUIRE(end != NULL); /* a reply for this line */
            check_reply(&e, out.data + at, (size_t)(end - (out.data + at)));
            at = (size_t)(end - out.data) + 1;
        }
        zorn_json_doc_destroy(&e.doc);
        if (e.what == EXP_OVERSIZED) {
            REQUIRE(c->closing);
            break;
        }
        pos += len + 1;
    }
    REQUIRE(at == out.len); /* no reply without a request */
    free(out.data);
    close(sv[1]);
    release(s); /* frees the connection and closes sv[0] */
    return 0;
}
