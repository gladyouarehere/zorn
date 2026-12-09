#define _XOPEN_SOURCE 700
/* Durable generation store (DESIGN.md §7.8): layout and journal, the publication
 * failure table through the fault hook, torn and corrupt journals, result and
 * optional anchors, retention, restart with and without --restore (lineage
 * replay, fallback, broken lineage), exec and fault records, and the
 * zorn-host extension glue. */
#include "zorn_host.h"
#include "zorn_platform.h"
#include "zorn_store.h"
#include "zorn_unit.h"
#include "fixtures/unit_fixture.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <ftw.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

/* ---- Harness --------------------------------------------------------------- */

#define FAIL(...) do { fprintf(stderr, "%s:%d: ", __FILE__, __LINE__); \
    fprintf(stderr, __VA_ARGS__); fputc('\n', stderr); abort(); } while (0)
#define CHECK(cond) do { if (!(cond)) FAIL("check failed: %s", #cond); } while (0)
#define EXPECT(r, cond) do { if (!(cond)) FAIL("check failed: %s\nreply: %s", #cond, (r).text); } while (0)

typedef struct path {
    char p[600];
} path_t;

static const char *build_dir;
static char tmp_root[512];
static unsigned dir_counter;

static const char *fx(const char *name)
{
    static char paths[8][1024];
    static unsigned next;
    char *p = paths[next++ % 8];
    snprintf(p, sizeof(paths[0]), "%s/tests/fixtures/%s.so", build_dir, name);
    return p;
}

/* A formatted path in a small rotating pool: valid for the next 15 calls. */
static const char *P(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static const char *P(const char *fmt, ...)
{
    static char pool[16][1024];
    static unsigned next;
    char *p = pool[next++ % 16];
    va_list a;
    va_start(a, fmt);
    int n = vsnprintf(p, sizeof(pool[0]), fmt, a);
    va_end(a);
    CHECK(n > 0 && (size_t)n < sizeof(pool[0]));
    return p;
}

static path_t new_dir(const char *prefix)
{
    path_t d;
    snprintf(d.p, sizeof(d.p), "%s/%s-%u", tmp_root, prefix, ++dir_counter);
    CHECK(mkdir(d.p, 0700) == 0);
    return d;
}

static int remove_entry(const char *path, const struct stat *st, int flag, struct FTW *ftw)
{
    (void)st;
    (void)flag;
    (void)ftw;
    return remove(path);
}

static void remove_tree(const char *dir)
{
    CHECK(nftw(dir, remove_entry, 16, FTW_DEPTH | FTW_PHYS) == 0);
}

static char *slurp(const char *path, size_t *len)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) FAIL("cannot open %s: %s", path, strerror(errno));
    struct stat st;
    CHECK(fstat(fd, &st) == 0);
    size_t n = (size_t)st.st_size, got = 0;
    char *buf = malloc(n + 1);
    CHECK(buf);
    while (got < n) {
        ssize_t k = read(fd, buf + got, n - got);
        CHECK(k > 0);
        got += (size_t)k;
    }
    buf[n] = '\0';
    CHECK(close(fd) == 0);
    if (len) *len = n;
    return buf;
}

static void spit(const char *path, const char *data, size_t len)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0);
    CHECK(write(fd, data, len) == (ssize_t)len);
    CHECK(close(fd) == 0);
}

static void append_text(const char *path, const char *text)
{
    int fd = open(path, O_WRONLY | O_APPEND);
    CHECK(fd >= 0);
    CHECK(write(fd, text, strlen(text)) == (ssize_t)strlen(text));
    CHECK(close(fd) == 0);
}

static bool exists(const char *path)
{
    struct stat st;
    return lstat(path, &st) == 0;
}

static long long size_of(const char *path)
{
    struct stat st;
    CHECK(stat(path, &st) == 0);
    return (long long)st.st_size;
}

static unsigned mode_of(const char *path)
{
    struct stat st;
    CHECK(stat(path, &st) == 0);
    return (unsigned)(st.st_mode & 07777);
}

static size_t entries(const char *dir)
{
    DIR *d = opendir(dir);
    CHECK(d);
    size_t n = 0;
    for (struct dirent *e; (e = readdir(d));)
        if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) n++;
    closedir(d);
    return n;
}

static bool has_temporaries(const char *dir)
{
    DIR *d = opendir(dir);
    CHECK(d);
    bool found = false;
    for (struct dirent *e; (e = readdir(d));) found = found || strncmp(e->d_name, ".tmp-", 5) == 0;
    closedir(d);
    return found;
}

/* Flips one byte: offset >= 0 from the start, < 0 from the end. */
static void flip_byte(const char *path, long long offset)
{
    size_t n;
    char *b = slurp(path, &n);
    size_t at = offset >= 0 ? (size_t)offset : n - (size_t)-offset;
    CHECK(at < n);
    b[at] ^= 0x5a;
    spit(path, b, n);
    free(b);
}

static void sha_file(const char *path, char hex[65])
{
    size_t n;
    char *b = slurp(path, &n);
    zorn_sha256_t h;
    zorn_sha256_init(&h);
    zorn_sha256_update(&h, b, n);
    unsigned char d[32];
    zorn_sha256_final(&h, d);
    zorn_sha256_hex(d, hex);
    free(b);
}

static void quiet_log(void *user, const char *bytes, size_t len)
{
    (void)user;
    (void)bytes;
    (void)len;
}

static void count_destroy(void *user, const char *bytes, size_t len)
{
    if (len == 7 && memcmp(bytes, "destroy", 7) == 0) ++*(unsigned *)user;
}

/* ---- Replies ---------------------------------------------------------------- */

typedef struct reply {
    zorn_json_doc_t doc;
    const zorn_json_value_t *root;
    char *text;
} reply_t;

static reply_t parse_text(const char *text)
{
    reply_t r = {0};
    CHECK(text);
    r.text = strdup(text);
    CHECK(r.text);
    if (!zorn_json_parse(&r.doc, r.text, strlen(r.text), NULL)) FAIL("not JSON: %s", r.text);
    r.root = zorn_json_root(&r.doc);
    return r;
}

static void drop(reply_t *r)
{
    zorn_json_doc_destroy(&r->doc);
    free(r->text);
}

static const zorn_json_value_t *jpath(const zorn_json_doc_t *doc, const zorn_json_value_t *v, const char *path)
{
    while (v && *path) {
        if (*path == '[') {
            char *end;
            unsigned long index = strtoul(path + 1, &end, 10);
            CHECK(*end == ']');
            path = end + 1;
            const zorn_json_value_t *c = zorn_json_first(v);
            while (c && index--) c = zorn_json_next(v, c);
            v = c;
        } else {
            size_t n = strcspn(path, ".[");
            v = zorn_json_get_n(doc, v, path, n);
            path += n;
        }
        if (*path == '.') path++;
    }
    return v;
}

static const zorn_json_value_t *at(const reply_t *r, const char *path)
{
    return jpath(&r->doc, r->root, path);
}

static bool is_str(const reply_t *r, const char *path, const char *want)
{
    const char *s = zorn_json_get_string(&r->doc, at(r, path), NULL);
    return s && strcmp(s, want) == 0;
}

static int64_t num(const reply_t *r, const char *path)
{
    int64_t v;
    if (!zorn_json_get_i64(at(r, path), &v)) FAIL("%s is not an integer in %s", path, r->text);
    return v;
}

static bool flag(const reply_t *r, const char *path)
{
    bool v;
    if (!zorn_json_get_bool(at(r, path), &v)) FAIL("%s is not a boolean in %s", path, r->text);
    return v;
}

static bool is_null(const reply_t *r, const char *path)
{
    return zorn_json_kind(at(r, path)) == ZORN_JSON_NULL;
}

static size_t count(const reply_t *r, const char *path)
{
    const zorn_json_value_t *v = at(r, path);
    size_t n = 0;
    for (const zorn_json_value_t *c = zorn_json_first(v); c; c = zorn_json_next(v, c)) n++;
    return n;
}

static bool ok(const reply_t *r)
{
    return flag(r, "ok");
}

static void expect_ok(const reply_t *r)
{
    EXPECT(*r, ok(r));
}

static void expect_error(const reply_t *r, const char *code)
{
    EXPECT(*r, !ok(r) && is_str(r, "error.code", code));
}

/* ---- Requests ---------------------------------------------------------------- */

static reply_t call(zorn_host_t *h, const char *method, const char *fmt, ...)
{
    char params[2048], request[2400];
    va_list a;
    va_start(a, fmt);
    vsnprintf(params, sizeof(params), fmt ? fmt : "{}", a);
    va_end(a);
    snprintf(request, sizeof(request), "{\"v\":1,\"id\":\"t\",\"method\":\"%s\",\"params\":%s}", method, params);
    zorn_json_doc_t req = {0};
    CHECK(zorn_json_parse(&req, request, strlen(request), NULL));
    zorn_json_t out = {0};
    zorn_host_request(h, &req, zorn_json_root(&req), &out);
    zorn_json_doc_destroy(&req);
    reply_t r = parse_text(zorn_json_data(&out));
    zorn_json_destroy(&out);
    return r;
}

static reply_t patch(zorn_host_t *h, const char *fixture, const char *ir, const char *base, unsigned probation)
{
    return call(h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\",\"probation_ticks\":%u}",
                fx(fixture), ir, base, probation);
}

static uint64_t patch_ok(zorn_host_t *h, const char *fixture, const char *ir, const char *base, unsigned probation)
{
    reply_t r = patch(h, fixture, ir, base, probation);
    expect_ok(&r);
    uint64_t gen = (uint64_t)num(&r, "result.new_gen");
    drop(&r);
    return gen;
}

static reply_t rollback(zorn_host_t *h, uint64_t gen, const char *mode, unsigned probation)
{
    return call(h, "rollback", "{\"generation\":%llu,\"mode\":\"%s\",\"probation_ticks\":%u}",
                (unsigned long long)gen, mode, probation);
}

static uint64_t rollback_ok(zorn_host_t *h, uint64_t gen, const char *mode, unsigned probation)
{
    reply_t r = rollback(h, gen, mode, probation);
    expect_ok(&r);
    uint64_t g = (uint64_t)num(&r, "result.new_gen");
    drop(&r);
    return g;
}

static reply_t exec_unit(zorn_host_t *h, const char *unit)
{
    return call(h, "exec", "{\"so_path\":\"%s\",\"base_ir_hash\":\"%s\"}", fx(unit), UNIT_IR2);
}

static int64_t state_i64(zorn_host_t *h, const char *path)
{
    reply_t r = call(h, "state", "{\"path\":\"%s\"}", path);
    expect_ok(&r);
    int64_t v = num(&r, "result.value");
    drop(&r);
    return v;
}

static char *state_text(zorn_host_t *h)
{
    reply_t r = call(h, "state", NULL);
    expect_ok(&r);
    char *text = strdup(r.text);
    CHECK(text);
    drop(&r);
    return text;
}

static void ticks(zorn_host_t *h, unsigned n)
{
    while (n--) zorn_host_tick(h);
}

/* The checkpoint method; returns the seq its file is named after. */
static uint64_t checkpoint_ok(zorn_host_t *h, uint64_t tick)
{
    reply_t r = call(h, "checkpoint", NULL);
    EXPECT(r, ok(&r) && num(&r, "result.tick") == (int64_t)tick && num(&r, "result.bytes") > 0);
    const char *path = zorn_json_get_string(&r.doc, at(&r, "result.path"), NULL);
    CHECK(path && path[0] == '/' && strstr(path, "/checkpoints/"));
    uint64_t seq = strtoull(strrchr(path, '/') + 1, NULL, 10);
    CHECK(size_of(path) == num(&r, "result.bytes"));
    drop(&r);
    return seq;
}

/* ---- Store files --------------------------------------------------------------- */

static const char *journal_of(const char *store)
{
    return P("%s/journal.ndjson", store);
}

static const char *ckpt(const char *store, uint64_t seq)
{
    return P("%s/checkpoints/%llu.zornstate", store, (unsigned long long)seq);
}

static size_t journal_count(const char *store)
{
    size_t n, lines = 0;
    char *b = slurp(journal_of(store), &n);
    for (size_t i = 0; i < n; i++) lines += b[i] == '\n';
    free(b);
    return lines;
}

/* Journal line index (negative: from the end) as JSON. */
static reply_t journal_rec(const char *store, long index)
{
    size_t total = journal_count(store), n;
    size_t want = index < 0 ? total - (size_t)-index : (size_t)index;
    CHECK(want < total);
    char *b = slurp(journal_of(store), &n);
    for (size_t i = 0, line = 0, start = 0; i < n; i++) {
        if (b[i] != '\n') continue;
        if (line++ == want) {
            b[i] = '\0';
            reply_t r = parse_text(b + start);
            free(b);
            return r;
        }
        start = i + 1;
    }
    FAIL("no journal line %ld", index);
}

/* The first record of type whose integer key equals value (key NULL: the first of type). */
static reply_t record_where(const char *store, const char *type, const char *key, int64_t value)
{
    size_t total = journal_count(store);
    for (size_t i = 0; i < total; i++) {
        reply_t r = journal_rec(store, (long)i);
        if (is_str(&r, "type", type) &&
            (!key || (zorn_json_kind(at(&r, key)) != ZORN_JSON_NULL && num(&r, key) == value)))
            return r;
        drop(&r);
    }
    FAIL("no %s record with %s %lld in %s", type, key ? key : "-", (long long)value, store);
}

static reply_t commit_of(const char *store, uint64_t gen)
{
    return record_where(store, "commit", "gen", (int64_t)gen);
}

static size_t records_where(const char *store, const char *type, const char *key, int64_t value)
{
    size_t total = journal_count(store), found = 0;
    for (size_t i = 0; i < total; i++) {
        reply_t r = journal_rec(store, (long)i);
        if (is_str(&r, "type", type) &&
            (!key || (zorn_json_kind(at(&r, key)) != ZORN_JSON_NULL && num(&r, key) == value)))
            found++;
        drop(&r);
    }
    return found;
}

static int64_t commit_seq(const char *store, uint64_t gen)
{
    reply_t c = commit_of(store, gen);
    int64_t seq = num(&c, "seq");
    drop(&c);
    return seq;
}

static void commit_artifact(const char *store, uint64_t gen, char id[65])
{
    reply_t c = commit_of(store, gen);
    const char *a = zorn_json_get_string(&c.doc, at(&c, "artifact"), NULL);
    CHECK(a && strlen(a) == 64);
    memcpy(id, a, 65);
    drop(&c);
}

static void drop_last_line(const char *store)
{
    size_t n;
    char *b = slurp(journal_of(store), &n);
    CHECK(n > 0 && b[n - 1] == '\n');
    size_t end = n - 1;
    while (end > 0 && b[end - 1] != '\n') end--;
    spit(journal_of(store), b, end);
    free(b);
}

static void expect_head(const char *store, int64_t seq)
{
    char *b = slurp(P("%s/HEAD", store), NULL), want[32];
    snprintf(want, sizeof(want), "%lld\n", (long long)seq);
    if (strcmp(b, want) != 0) FAIL("HEAD is %s, expected %s", b, want);
    free(b);
}

/* ---- Failure injection ------------------------------------------------------------ */

typedef struct armed {
    const char *point;
    int mode;
    unsigned skip;
} armed_t;

static armed_t armed[4];

/* Each armed point fires once, after skipping its first `skip` consultations. */
static int hook(void *user, const char *point)
{
    (void)user;
    for (size_t i = 0; i < sizeof(armed) / sizeof(armed[0]); i++) {
        armed_t *a = &armed[i];
        if (!a->point || strcmp(a->point, point) != 0) continue;
        if (a->skip) {
            a->skip--;
            continue;
        }
        int mode = a->mode;
        a->point = NULL;
        return mode;
    }
    return ZORN_STORE_PROCEED;
}

static void arm(const char *point, int mode, unsigned skip)
{
    for (size_t i = 0; i < sizeof(armed) / sizeof(armed[0]); i++) {
        if (armed[i].point) continue;
        armed[i] = (armed_t){point, mode, skip};
        return;
    }
    FAIL("too many armed points");
}

static void disarm(void)
{
    memset(armed, 0, sizeof(armed));
}

static bool armed_left(void)
{
    for (size_t i = 0; i < sizeof(armed) / sizeof(armed[0]); i++)
        if (armed[i].point) return true;
    return false;
}

/* Linked with -Wl,--wrap=realloc,--wrap=strdup: an armed allocation fails once. */
void *__real_realloc(void *p, size_t n);
char *__real_strdup(const char *s);
void *__wrap_realloc(void *p, size_t n);
char *__wrap_strdup(const char *s);

static size_t fail_realloc_size; /* 0: disarmed */
static const char *fail_strdup_text;
static unsigned skip_strdup_matches;

void *__wrap_realloc(void *p, size_t n)
{
    if (fail_realloc_size && n == fail_realloc_size) {
        fail_realloc_size = 0;
        return NULL;
    }
    return __real_realloc(p, n);
}

char *__wrap_strdup(const char *s)
{
    if (fail_strdup_text && s && strcmp(s, fail_strdup_text) == 0) {
        if (skip_strdup_matches) { skip_strdup_matches--; return __real_strdup(s); }
        fail_strdup_text = NULL;
        return NULL;
    }
    return __real_strdup(s);
}

/* ---- Sessions: a store and its host, as zorn-host wires them --------------------- */

typedef struct launch {
    const char *cell; /* fixture name; NULL: the stored head */
    const char *name; /* the stored cell's expected name (run <cell-name> --store); NULL: unchecked */
    bool restore, unit, restore_on_fault, grants_set;
    uint32_t keep, grant_count, checkpoint_every;
    size_t mem_limit;
    const char *const *grants;
} launch_t;

typedef struct session {
    zorn_store_t *s;
    zorn_host_t *h;
    path_t store, gen_dir;
} session_t;

static void finish_gen_dir(session_t *se)
{
    /* Every private copy is unlinked when its image is unloaded. */
    CHECK(entries(se->gen_dir.p) == 0);
    CHECK(rmdir(se->gen_dir.p) == 0);
}

static bool try_open(session_t *se, const char *store, const launch_t *l, reply_t *error)
{
    memset(se, 0, sizeof(*se));
    snprintf(se->store.p, sizeof(se->store.p), "%s", store);
    se->gen_dir = new_dir("gen");
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.tick_ms = 16;
    cfg.gen_dir = se->gen_dir.p;
    cfg.so_path = l->cell ? fx(l->cell) : NULL;
    cfg.mem_limit = l->mem_limit;
    if (l->grants_set) {
        cfg.grants = l->grants;
        cfg.grant_count = l->grant_count;
        cfg.grants_set = true;
    }
    if (l->restore_on_fault) cfg.on_fault = ZORN_ON_FAULT_RESTORE;
    zorn_store_options_t o = {.dir = store, .cell = l->name, .restore = l->restore, .keep = l->keep,
                            .checkpoint_every = l->checkpoint_every, .fault_fn = hook};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_json_t j = {0};
    se->s = zorn_store_open(&o, &cfg, &err);
    if (se->s) {
        se->h = zorn_host_create(&cfg, &j);
        if (se->h && zorn_store_attach(se->s, se->h, &err)) {
            if (l->unit) CHECK(zorn_ext_unit.post_create(se->h, &err));
            zorn_json_destroy(&j);
            return true;
        }
        if (se->h) zorn_host_destroy(se->h);
        se->h = NULL;
    }
    if (!zorn_json_data(&j)) {
        zorn_json_destroy(&j);
        CHECK(zorn_json_object_begin(&j) && zorn_json_key(&j, "ok") && zorn_json_bool(&j, false) &&
              zorn_json_key(&j, "error") && zorn_host_error_write(&j, &err) && zorn_json_object_end(&j));
    }
    reply_t r = parse_text(zorn_json_data(&j));
    zorn_json_destroy(&j);
    zorn_store_close(se->s);
    se->s = NULL;
    finish_gen_dir(se);
    if (!error) FAIL("opening %s failed: %s", store, r.text);
    *error = r;
    return false;
}

static void open_ok(session_t *se, const char *store, const launch_t *l)
{
    CHECK(try_open(se, store, l, NULL));
}

static reply_t open_fail(const char *store, const launch_t *l, const char *code)
{
    session_t se;
    reply_t r;
    if (try_open(&se, store, l, &r)) FAIL("opening %s succeeded, expected %s", store, code);
    expect_error(&r, code);
    return r;
}

static void close_session(session_t *se)
{
    zorn_host_destroy(se->h);
    zorn_store_close(se->s);
    finish_gen_dir(se);
}

/* As after kill -9: the journal keeps what was durable before shutdown began. */
static void crash_session(session_t *se)
{
    long long before = size_of(journal_of(se->store.p));
    close_session(se);
    CHECK(truncate(journal_of(se->store.p), before) == 0);
}

static reply_t report(const session_t *se)
{
    zorn_json_t j = {0};
    CHECK(zorn_json_object_begin(&j) && zorn_store_report(se->s, &j) && zorn_json_object_end(&j));
    reply_t r = parse_text(zorn_json_data(&j));
    zorn_json_destroy(&j);
    return r;
}

/* ---- 1. Layout, journal, restart from the store alone -------------------------------- */

static void set_env(const char *key, const char *value)
{
    CHECK((value ? setenv(key, value, 1) : unsetenv(key)) == 0);
}

static void test_default_dir(void)
{
    path_t home = new_dir("home"), xdg = new_dir("xdg"), gen = new_dir("gen");
    const char *home_env = getenv("HOME"), *xdg_env = getenv("XDG_STATE_HOME");
    char *old_home = home_env ? strdup(home_env) : NULL, *old_xdg = xdg_env ? strdup(xdg_env) : NULL;
    CHECK((!home_env || old_home) && (!xdg_env || old_xdg));
    const struct { const char *xdg, *home, *dir; } cases[] = {
        {xdg.p, home.p, P("%s/zorn/cells/counter", xdg.p)},
        {"relative", home.p, P("%s/.local/state/zorn/cells/counter", home.p)},
        {NULL, home.p, P("%s/.local/state/zorn/cells/counter", home.p)},
        {"relative", "relative", NULL}, {NULL, NULL, NULL},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        set_env("XDG_STATE_HOME", cases[i].xdg);
        set_env("HOME", cases[i].home);
        zorn_host_config_t cfg;
        zorn_host_config_init(&cfg);
        cfg.gen_dir = gen.p;
        cfg.so_path = fx("cell_counter_v1");
        zorn_host_error_t err;
        zorn_host_error_init(&err);
        zorn_store_t *s = zorn_store_open(&(zorn_store_options_t){0}, &cfg, &err);
        if (cases[i].dir) {
            CHECK(s && strcmp(zorn_store_dir(s), cases[i].dir) == 0);
            CHECK(mode_of(cases[i].dir) == 0700 && mode_of(P("%s/artifacts", cases[i].dir)) == 0700 &&
                  mode_of(P("%s/checkpoints", cases[i].dir)) == 0700);
            zorn_store_close(s);
        } else {
            CHECK(!s && err.code && strcmp(err.code, "E_USAGE") == 0);
        }
    }
    set_env("HOME", old_home);
    set_env("XDG_STATE_HOME", old_xdg);
    free(old_home);
    free(old_xdg);
    CHECK(rmdir(gen.p) == 0);
}

static void test_create_and_reopen(void)
{
    path_t root = new_dir("create");
    path_t store;
    int n = snprintf(store.p, sizeof(store.p), "%.500s/a/b/store", root.p);
    CHECK(n > 0 && (size_t)n < sizeof(store.p));
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    reply_t r = report(&se);
    EXPECT(r, flag(&r, "store.new") && !flag(&r, "store.restored") && !flag(&r, "store.reinitialized"));
    EXPECT(r, is_str(&r, "store.dir", store.p) && num(&r, "store.commit_id") == 2 && num(&r, "store.gen") == 1);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.checkpoint.commit_id") == 2);
    EXPECT(r, num(&r, "store.checkpoint.tick") == 0 && is_str(&r, "store.checkpoint.path", ckpt(store.p, 2)));
    EXPECT(r, count(&r, "store.replayed") == 0 && count(&r, "store.warnings") == 0);
    drop(&r);
    CHECK(strcmp(zorn_store_dir(se.s), store.p) == 0);

    /* A reservation, then the root commit binding its result checkpoint; HEAD caches it. */
    CHECK(entries(store.p) == 5 && journal_count(store.p) == 2);
    r = journal_rec(store.p, 0);
    EXPECT(r, is_str(&r, "type", "reserve") && num(&r, "seq") == 1 && num(&r, "gen") == 1);
    drop(&r);
    char id[65];
    sha_file(fx("cell_counter_v1"), id);
    r = journal_rec(store.p, 1);
    EXPECT(r, is_str(&r, "type", "commit") && num(&r, "seq") == 2 && is_str(&r, "transition", "start"));
    EXPECT(r, is_null(&r, "parent") && is_null(&r, "target") && is_str(&r, "artifact", id));
    EXPECT(r, is_str(&r, "ir_hash", IR_C1) && is_null(&r, "base_ir_hash") &&
                  is_str(&r, "state_type_hash", HS_COUNTER));
    EXPECT(r, num(&r, "tick") == 0 && count(&r, "grants") == 0 && num(&r, "gen") == 1);
    EXPECT(r, size_of(ckpt(store.p, 2)) == num(&r, "checkpoint.bytes"));
    drop(&r);
    expect_head(store.p, 2);

    /* The exact private binary and its embedded manifest, IR and source. */
    const char *art = P("%s/artifacts/%s", store.p, id);
    CHECK(entries(art) == 4 && exists(P("%s/source.zorn", art)) && exists(P("%s/manifest.json", art)));
    char copy[65];
    sha_file(P("%s/cell.so", art), copy);
    CHECK(strcmp(copy, id) == 0);
    CHECK(mode_of(store.p) == 0700 && mode_of(art) == 0700 && mode_of(journal_of(store.p)) == 0600);
    CHECK(mode_of(ckpt(store.p, 2)) == 0600 && mode_of(P("%s/cell.so", art)) == 0600);

    /* Nothing changed since the root anchor: a clean stop writes no checkpoint. */
    close_session(&se);
    CHECK(journal_count(store.p) == 2);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, !flag(&r, "store.new") && flag(&r, "store.restored") && num(&r, "store.checkpoint.seq") == 2);
    EXPECT(r, num(&r, "store.gen") == 1 && num(&r, "store.tick") == 0 && count(&r, "store.replayed") == 0);
    drop(&r);
    r = call(se.h, "inspect", "{\"brief\":true}");
    EXPECT(r, ok(&r) && num(&r, "result.generation") == 1 && is_str(&r, "result.ir_hash", IR_C1));
    drop(&r);
    r = call(se.h, "history", NULL);
    EXPECT(r, ok(&r) && count(&r, "result.entries") == 1 && is_str(&r, "result.entries[0].kind", "start"));
    EXPECT(r, num(&r, "result.entries[0].commit_id") == 2 && is_null(&r, "result.entries[0].parent_commit"));
    EXPECT(r, is_str(&r, "result.entries[0].artifact_id", id) && is_str(&r, "result.entries[0].status", "active"));
    drop(&r);
    close_session(&se);
    CHECK(journal_count(store.p) == 2);
}

/* ---- 2. Result anchors: dirty and probation; only the newest bound file stays ---------- */

static void test_result_anchors(void)
{
    path_t store = new_dir("anchors");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});

    /* Clean: no step since the parent commit and no probation: no result checkpoint. */
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    reply_t c = commit_of(store.p, 2);
    EXPECT(c, num(&c, "seq") == 4 && num(&c, "parent") == 2 && is_null(&c, "checkpoint"));
    EXPECT(c, is_str(&c, "base_ir_hash", IR_C1) && !flag(&c, "migrated") && num(&c, "probation_ticks") == 0);
    drop(&c);
    expect_head(store.p, 4);

    /* Dirty: an ordinary step since the parent commit. */
    ticks(se.h, 2);
    CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 3);
    c = commit_of(store.p, 3);
    EXPECT(c, num(&c, "seq") == 6 && num(&c, "parent") == 4 && num(&c, "tick") == 2);
    EXPECT(c, num(&c, "checkpoint.bytes") == size_of(ckpt(store.p, 6)));
    drop(&c);

    /* Probation: a code rollback that ran one probation step. */
    CHECK(rollback_ok(se.h, 2, "code", 1) == 4);
    c = commit_of(store.p, 4);
    EXPECT(c, is_str(&c, "transition", "rollback-code") && num(&c, "target") == 4 && num(&c, "parent") == 6);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && num(&c, "probation_ticks") == 1 && num(&c, "tick") == 3);
    drop(&c);
    CHECK(state_i64(se.h, "count") == 6);
    /* Nothing older than the newest bound anchor is on a recovery path. */
    CHECK(entries(P("%s/checkpoints", store.p)) == 1 && exists(ckpt(store.p, 8)));

    crash_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 8 && count(&r, "store.replayed") == 0);
    EXPECT(r, num(&r, "store.gen") == 4 && num(&r, "store.tick") == 3 && num(&r, "store.commit_id") == 8);
    drop(&r);
    r = call(se.h, "inspect", "{\"brief\":true}");
    EXPECT(r, num(&r, "result.generation") == 4 && num(&r, "result.tick") == 3 && !flag(&r, "result.dirty"));
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C2));
    drop(&r);
    CHECK(state_i64(se.h, "count") == 6);
    close_session(&se);
}

/* ---- 3. Lineage replay: P -> P migrations run once each ---------------------------------- */

static void test_replay(void)
{
    path_t store = new_dir("replay");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "store_counter_two"});
    CHECK(state_i64(se.h, "count") == 2);
    CHECK(patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 0) == 2);
    CHECK(state_i64(se.h, "count") == 3);
    CHECK(patch_ok(se.h, "store_counter_times2", IR_S3, IR_S2, 0) == 3);
    CHECK(state_i64(se.h, "count") == 6);
    reply_t c = commit_of(store.p, 2);
    EXPECT(c, flag(&c, "migrated") && is_null(&c, "checkpoint") && num(&c, "seq") == 4);
    drop(&c);
    c = commit_of(store.p, 3);
    EXPECT(c, flag(&c, "migrated") && is_null(&c, "checkpoint") && num(&c, "seq") == 6 && num(&c, "parent") == 4);
    drop(&c);
    crash_session(&se);

    for (int round = 0; round < 2; round++) {
        open_ok(&se, store.p, &(launch_t){.restore = true});
        reply_t r = report(&se);
        EXPECT(r, flag(&r, "store.restored") && num(&r, "store.checkpoint.seq") == 2);
        EXPECT(r, count(&r, "store.replayed") == 2 && num(&r, "store.replayed[0]") == 4 &&
                      num(&r, "store.replayed[1]") == 6);
        drop(&r);
        CHECK(state_i64(se.h, "count") == 6 && zorn_host_generation(se.h) == 3);
        long long before = size_of(journal_of(store.p));
        close_session(&se);
        /* The journal reproduces this state exactly: no shutdown checkpoint. */
        CHECK(size_of(journal_of(store.p)) == before);
    }

    /* An optional checkpoint of the head: recovery starts there, and no migration runs twice. */
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(checkpoint_ok(se.h, 0) == 7);
    reply_t r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "type", "checkpoint") && num(&r, "commit") == 6 && num(&r, "gen") == 3);
    EXPECT(r, is_str(&r, "reason", "request") && num(&r, "tick") == 0);
    drop(&r);
    crash_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 7 && count(&r, "store.replayed") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 6);
    close_session(&se);
}

/* ---- 4. Rollbacks: code rollback carries state; A -> B -> A parentage --------------------- */

static void test_rollbacks(void)
{
    path_t store = new_dir("rollbacks");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "store_counter_two"});
    patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 0);
    patch_ok(se.h, "store_counter_times2", IR_S3, IR_S2, 0);
    /* To a migration-bearing artifact: its hook does not run. */
    CHECK(rollback_ok(se.h, 2, "code", 0) == 4);
    CHECK(state_i64(se.h, "count") == 6);
    /* Back to the root's program: the parent is the active commit, the target supplies the artifact. */
    CHECK(rollback_ok(se.h, 1, "code", 0) == 5);
    CHECK(state_i64(se.h, "count") == 6);

    char a1[65], a2[65], a4[65], a5[65];
    commit_artifact(store.p, 1, a1);
    commit_artifact(store.p, 2, a2);
    commit_artifact(store.p, 4, a4);
    commit_artifact(store.p, 5, a5);
    CHECK(strcmp(a4, a2) == 0 && strcmp(a5, a1) == 0 && entries(P("%s/artifacts", store.p)) == 3);
    reply_t c = commit_of(store.p, 4);
    EXPECT(c, is_str(&c, "transition", "rollback-code") && num(&c, "target") == 4 && num(&c, "parent") == 6);
    EXPECT(c, is_null(&c, "checkpoint") && !flag(&c, "migrated") && num(&c, "seq") == 8);
    drop(&c);
    c = commit_of(store.p, 5);
    EXPECT(c, num(&c, "target") == 2 && num(&c, "parent") == 8 && is_str(&c, "ir_hash", IR_S1));
    drop(&c);
    crash_session(&se);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && count(&r, "store.replayed") == 4);
    EXPECT(r, num(&r, "store.replayed[2]") == 8 && num(&r, "store.replayed[3]") == 10);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 6 && zorn_host_generation(se.h) == 5);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == 5 && is_str(&r, "result.entries[3].kind", "rollback"));
    EXPECT(r, is_str(&r, "result.entries[3].mode", "code") && num(&r, "result.entries[3].target_gen") == 2);
    EXPECT(r, is_str(&r, "result.entries[3].status", "superseded") && num(&r, "result.entries[4].target_gen") == 1);
    EXPECT(r, is_str(&r, "result.entries[4].status", "active") && num(&r, "result.entries[4].parent_commit") == 8);
    EXPECT(r, num(&r, "result.entries[4].parent_gen") == 4 && is_str(&r, "result.entries[4].artifact_id", a1));
    drop(&r);
    close_session(&se);
}

/* ---- 5. Snapshot rollback across schemas binds its state ---------------------------------- */

static void test_snapshot_rollback(void)
{
    path_t store = new_dir("snapshot");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_flock_v1"});
    ticks(se.h, 2);
    char *gen1 = state_text(se.h);
    CHECK(patch_ok(se.h, "cell_flock_v2", IR_F2, IR_F1, 0) == 2);
    ticks(se.h, 1);
    CHECK(rollback_ok(se.h, 1, "snapshot", 0) == 3);
    char *rolled = state_text(se.h);
    CHECK(strcmp(rolled, gen1) == 0);
    reply_t c = commit_of(store.p, 3);
    EXPECT(c, is_str(&c, "transition", "rollback-snapshot") && num(&c, "target") == 2 && num(&c, "seq") == 6);
    EXPECT(c, is_str(&c, "state_type_hash", HS_FLOCK1) && num(&c, "discarded_ticks") == 1 && num(&c, "tick") == 2);
    EXPECT(c, num(&c, "checkpoint.bytes") == size_of(ckpt(store.p, 6)));
    drop(&c);
    crash_session(&se);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 6 && count(&r, "store.replayed") == 0 && num(&r, "store.tick") == 2);
    drop(&r);
    char *restored = state_text(se.h);
    CHECK(strcmp(restored, gen1) == 0);
    r = call(se.h, "history", NULL);
    EXPECT(r, is_str(&r, "result.entries[2].mode", "snapshot") && num(&r, "result.entries[2].discarded_ticks") == 1);
    drop(&r);
    free(gen1);
    free(rolled);
    free(restored);
    close_session(&se);
}

/* ---- 6. exec: journaled, skipped on restore, and a mutation for the next commit ----------- */

static void test_exec(void)
{
    path_t store = new_dir("exec");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "unit_cell_next", .unit = true});
    ticks(se.h, 4);
    reply_t r = exec_unit(se.h, "unit_exec");
    expect_ok(&r);
    drop(&r);
    CHECK(state_i64(se.h, "amount") == 12);
    r = journal_rec(store.p, 2);
    EXPECT(r, is_str(&r, "type", "exec") && num(&r, "seq") == 3 && num(&r, "gen") == 1 && num(&r, "tick") == 4);
    EXPECT(r, is_str(&r, "kind", "exec") && is_str(&r, "status", "applied") && is_str(&r, "source", UNIT_EXEC_SOURCE));
    drop(&r);
    crash_session(&se);

    /* Recovery cannot reproduce the exec: it is reported, not repeated. */
    open_ok(&se, store.p, &(launch_t){.restore = true, .unit = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.tick") == 0);
    EXPECT(r, count(&r, "store.skipped_exec") == 1 && num(&r, "store.skipped_exec[0].seq") == 3);
    EXPECT(r, is_str(&r, "store.skipped_exec[0].source", UNIT_EXEC_SOURCE) && num(&r, "store.skipped_ticks") == 4);
    drop(&r);
    CHECK(state_i64(se.h, "amount") == 4);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == 2 && is_str(&r, "result.entries[1].kind", "exec"));
    EXPECT(r, num(&r, "result.entries[1].seq") == 3 && is_str(&r, "result.entries[1].source", UNIT_EXEC_SOURCE));
    drop(&r);
    close_session(&se);
    CHECK(journal_count(store.p) == 3);

    /* An exec since the parent commit makes the next code transition bind its result. */
    path_t store2 = new_dir("exec-anchor");
    open_ok(&se, store2.p, &(launch_t){.cell = "unit_cell", .unit = true});
    CHECK(patch_ok(se.h, "unit_cell_next", UNIT_IR2, UNIT_IR1, 0) == 2);
    r = exec_unit(se.h, "unit_exec");
    expect_ok(&r);
    drop(&r);
    CHECK(zorn_host_dirty_since_parent(se.h) && state_i64(se.h, "amount") == 8);
    CHECK(rollback_ok(se.h, 1, "code", 0) == 3);
    reply_t c = commit_of(store2.p, 2);
    EXPECT(c, is_null(&c, "checkpoint"));
    drop(&c);
    c = commit_of(store2.p, 3);
    EXPECT(c, num(&c, "seq") == 7 && num(&c, "checkpoint.bytes") > 0);
    drop(&c);
    crash_session(&se);
    open_ok(&se, store2.p, &(launch_t){.restore = true, .unit = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 7 && count(&r, "store.skipped_exec") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "amount") == 8);
    close_session(&se);
}

static void expect_history_summary(zorn_host_t *h, size_t entries, size_t retained)
{
    reply_t history = call(h, "history", NULL);
    EXPECT(history, ok(&history) && count(&history, "result.entries") == entries);
    int64_t last_seq = num(&history, P("result.entries[%zu].seq", entries - 1));
    drop(&history);

    reply_t inspect = call(h, "inspect", "{\"brief\":true}");
    EXPECT(inspect, ok(&inspect) && num(&inspect, "result.history.entries") == (int64_t)entries &&
                    num(&inspect, "result.history.last_seq") == last_seq &&
                    count(&inspect, "result.history.ring") == retained);
    drop(&inspect);
}

static void test_history_summary(void)
{
    path_t store = new_dir("history-summary");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "unit_cell", .unit = true});
    expect_history_summary(se.h, 1, 0);
    patch_ok(se.h, "unit_cell_next", UNIT_IR2, UNIT_IR1, 0);
    expect_history_summary(se.h, 2, 1);
    reply_t r = exec_unit(se.h, "unit_exec");
    expect_ok(&r);
    drop(&r);
    expect_history_summary(se.h, 3, 1);
    r = patch(se.h, "unit_cell_next", UNIT_IR2, UNIT_IR1, 0);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    expect_history_summary(se.h, 4, 1);
    checkpoint_ok(se.h, 0);
    expect_history_summary(se.h, 4, 1);
    crash_session(&se);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    expect_history_summary(se.h, 4, 0);
    close_session(&se);
}

/* ---- 7. The publication table (DESIGN.md §7.8) --------------------------------------- */

static void uncertain_commit(const char *point, int mode, bool survives)
{
    path_t store = new_dir("uncertain");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    disarm();
    arm(point, mode, 1); /* the reservation's append proceeds; the commit record's is uncertain */
    reply_t r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    EXPECT(r, !ok(&r) && is_str(&r, "error.code", "E_STORE_WRITE") && flag(&r, "error.details.indeterminate"));
    drop(&r);
    CHECK(!armed_left());
    int status = -1;
    CHECK(zorn_host_should_exit(se.h, &status) && status == ZORN_HOST_EXIT_FAULT);
    r = call(se.h, "inspect", NULL);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    close_session(&se); /* stopped: no shutdown checkpoint */
    CHECK(journal_count(store.p) == 4);
    if (survives) {
        arm("journal.reopen.sync", ZORN_STORE_FAIL, 0);
        r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_WRITE");
        drop(&r);
        CHECK(!armed_left() && journal_count(store.p) == 4);
        expect_head(store.p, 2);
    } else {
        drop_last_line(store.p);
    }

    /* On reopen the commit wins only if its complete line survived. */
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == (survives ? 2u : 1u));
    expect_head(store.p, survives ? 4 : 2);
    CHECK(journal_count(store.p) == (survives ? 4u : 3u));
    uint64_t next = survives ? patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0)
                             : patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    CHECK(next == 3); /* numbering resumes above everything that survived */
    close_session(&se);
}

/* The exec record gates the exec reply like a commit record gates a patch reply
 * (DESIGN.md §7.8: no reply before the journal sync; the same rule for other events). */
static void exec_vetoed(const char *point, const char *also, bool writer_stops)
{
    path_t store = new_dir("exec-veto");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "unit_cell_next", .unit = true});
    ticks(se.h, 4);
    disarm();
    arm(point, ZORN_STORE_FAIL, 0);
    if (also) arm(also, ZORN_STORE_FAIL, 0);
    reply_t r = exec_unit(se.h, "unit_exec");
    if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE") || !flag(&r, "error.details.restored") ||
        at(&r, "error.details.indeterminate") != NULL)
        FAIL("exec.veto(%s): %s", point, r.text);
    drop(&r);
    CHECK(!armed_left());
    disarm();
    /* The known failure vetoes the exec: the old state survives and the host serves on. */
    CHECK(!zorn_host_should_exit(se.h, NULL) && state_i64(se.h, "amount") == 8);
    CHECK(journal_count(store.p) == 2 && records_where(store.p, "exec", NULL, 0) == 0);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == 1);
    drop(&r);
    r = exec_unit(se.h, "unit_exec");
    if (writer_stops) {
        /* A failed repair stopped the writer: an exec is still never ok without its record. */
        EXPECT(r, !ok(&r) && flag(&r, "error.details.writer_stopped") && flag(&r, "error.details.restored"));
        drop(&r);
        CHECK(state_i64(se.h, "amount") == 8 && journal_count(store.p) == 2);
    } else {
        expect_ok(&r);
        drop(&r);
        CHECK(state_i64(se.h, "amount") == 12);
        r = journal_rec(store.p, -1);
        EXPECT(r, is_str(&r, "type", "exec") && num(&r, "seq") == 3);
        drop(&r);
    }
    close_session(&se);
}

static void exec_uncertain(const char *point, int mode, bool survives)
{
    path_t store = new_dir("exec-uncertain");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "unit_cell_next", .unit = true});
    ticks(se.h, 4);
    disarm();
    arm(point, mode, 0);
    reply_t r = exec_unit(se.h, "unit_exec");
    /* No success and no definite rollback reply. */
    if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE") || !flag(&r, "error.details.indeterminate") ||
        at(&r, "error.details.restored") != NULL)
        FAIL("exec.uncertain(%s, %d): %s", point, mode, r.text);
    drop(&r);
    CHECK(!armed_left());
    disarm();
    /* The writer and the service stop: no further request, tick or shutdown checkpoint. */
    int status = -1;
    CHECK(zorn_host_should_exit(se.h, &status) && status == ZORN_HOST_EXIT_FAULT);
    r = call(se.h, "inspect", NULL);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    ticks(se.h, 2);
    CHECK(zorn_host_tick_count(se.h) == 4);
    close_session(&se);
    CHECK(journal_count(store.p) == 3);
    if (!survives) drop_last_line(store.p);

    /* Reopen: the exec happened iff its complete line survived. */
    open_ok(&se, store.p, &(launch_t){.restore = true, .unit = true});
    r = report(&se);
    EXPECT(r, count(&r, "store.skipped_exec") == (survives ? 1u : 0u));
    drop(&r);
    close_session(&se);
}

static void test_exec_publication(void)
{
    exec_vetoed("journal.append", NULL, false);
    exec_vetoed("journal.torn", NULL, false);
    exec_vetoed("journal.torn", "journal.repair", true);
    exec_uncertain("journal.append", ZORN_STORE_FAIL_AFTER, true);
    exec_uncertain("journal.append", ZORN_STORE_FAIL_AFTER, false);
    exec_uncertain("journal.sync", ZORN_STORE_FAIL, true);
    exec_uncertain("journal.sync", ZORN_STORE_FAIL_AFTER, false);
}

static void test_publication_faults(void)
{
    static const char *const before_append[] = {
        "artifact.write", "artifact.sync", "artifact.dirsync", "artifact.rename", "artifacts.dirsync",
        "checkpoint.write", "checkpoint.sync", "checkpoint.rename", "checkpoint.dirsync",
    };
    path_t store = new_dir("faults");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    path_t ckp, artp;
    snprintf(ckp.p, sizeof(ckp.p), "%.500s/checkpoints", store.p);
    snprintf(artp.p, sizeof(artp.p), "%.500s/artifacts", store.p);
    const char *ckdir = ckp.p, *artdir = artp.p;

    /* A known failure of an object before the append vetoes the commit: the reserved
     * generation is consumed and nothing referenced becomes durable. */
    uint64_t vetoed = 0;
    for (size_t i = 0; i < sizeof(before_append) / sizeof(before_append[0]); i++) {
        for (int mode = ZORN_STORE_FAIL; mode <= ZORN_STORE_FAIL_AFTER; mode++) {
            disarm();
            arm(before_append[i], mode, 0);
            reply_t r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 1);
            if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE"))
                FAIL("%s (mode %d) did not veto: %s", before_append[i], mode, r.text);
            drop(&r);
            if (armed_left()) FAIL("%s (mode %d) was never reached", before_append[i], mode);
            vetoed++;
            CHECK(zorn_host_generation(se.h) == 1);
            r = journal_rec(store.p, -1);
            EXPECT(r, is_str(&r, "type", "attempt") && is_str(&r, "status", "rolled_back"));
            EXPECT(r, num(&r, "gen") == (int64_t)(1 + vetoed));
            drop(&r);
            CHECK(!has_temporaries(ckdir) && !has_temporaries(artdir));
            CHECK(entries(ckdir) == 1); /* only the root's result checkpoint */
        }
    }
    /* The commit append itself: a known failure, then a torn write repaired at once. */
    disarm();
    arm("journal.append", ZORN_STORE_FAIL, 1);
    reply_t r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 1);
    expect_error(&r, "E_STORE_WRITE");
    drop(&r);
    disarm();
    arm("journal.torn", ZORN_STORE_FAIL, 1);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 1);
    expect_error(&r, "E_STORE_WRITE");
    drop(&r);
    CHECK(!armed_left() && entries(ckdir) == 1);
    vetoed += 2;
    CHECK(records_where(store.p, "reserve", NULL, 0) == 1 + vetoed);
    CHECK(records_where(store.p, "commit", NULL, 0) == 1);

    /* The writer is healthy after a veto; numbering continues above every reservation. */
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 1) == 2 + vetoed);
    int64_t s22 = commit_seq(store.p, 2 + vetoed);
    expect_head(store.p, s22);

    /* HEAD is a cache: its failure cannot undo the commit, and reopening rebuilds it. */
    disarm();
    arm("head.rename", ZORN_STORE_FAIL, 0);
    CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 3 + vetoed);
    expect_head(store.p, s22);
    int64_t s23 = commit_seq(store.p, 3 + vetoed);
    disarm();
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, count(&r, "store.warnings") == 1 && is_str(&r, "store.warnings[0].kind", "head_rebuilt"));
    drop(&r);
    expect_head(store.p, s23);
    CHECK(zorn_host_generation(se.h) == 3 + vetoed);
    close_session(&se);

    /* An uncertain append or sync of the commit record: no reply, service stops; both
     * surviving prefixes recover consistently. */
    uncertain_commit("journal.append", ZORN_STORE_FAIL_AFTER, true);
    uncertain_commit("journal.append", ZORN_STORE_FAIL_AFTER, false);
    uncertain_commit("journal.sync", ZORN_STORE_FAIL, true);
    uncertain_commit("journal.sync", ZORN_STORE_FAIL, false);
    uncertain_commit("journal.sync", ZORN_STORE_FAIL_AFTER, true);

    /* An uncertain reservation: the attempt is refused, and the writer and the service
     * stop like after any uncertain record (DESIGN.md §7.8). */
    path_t s2 = new_dir("uncertain-reserve");
    open_ok(&se, s2.p, &(launch_t){.cell = "cell_counter_v1"});
    disarm();
    arm("journal.append", ZORN_STORE_FAIL_AFTER, 0);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    EXPECT(r, !ok(&r) && is_str(&r, "error.code", "E_STORE_WRITE") && flag(&r, "error.details.indeterminate"));
    drop(&r);
    int status = -1;
    CHECK(zorn_host_should_exit(se.h, &status) && status == ZORN_HOST_EXIT_FAULT);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    r = call(se.h, "checkpoint", NULL);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    CHECK(zorn_host_generation(se.h) == 1);
    close_session(&se);
    CHECK(journal_count(s2.p) == 3);
    open_ok(&se, s2.p, &(launch_t){.restore = true});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 3); /* the surviving reservation counts */
    close_session(&se);

    /* A torn append whose repair fails: veto, and the writer stops until the next open. */
    path_t s3 = new_dir("torn-repair");
    open_ok(&se, s3.p, &(launch_t){.cell = "cell_counter_v1"});
    disarm();
    arm("journal.torn", ZORN_STORE_FAIL, 1);
    arm("journal.repair", ZORN_STORE_FAIL, 0);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    EXPECT(r, !ok(&r) && is_str(&r, "error.code", "E_STORE_WRITE") && at(&r, "error.details.indeterminate") == NULL);
    drop(&r);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    EXPECT(r, !ok(&r) && flag(&r, "error.details.writer_stopped"));
    drop(&r);
    close_session(&se);
    open_ok(&se, s3.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, is_str(&r, "store.warnings[0].kind", "torn_tail") && num(&r, "store.gen") == 1);
    drop(&r);
    close_session(&se);
    size_t n;
    char *text = slurp(journal_of(s3.p), &n);
    CHECK(n > 0 && text[n - 1] == '\n');
    free(text);

    /* A vetoed root commit fails startup; the next start succeeds. */
    path_t s4 = new_dir("root-veto");
    disarm();
    arm("checkpoint.write", ZORN_STORE_FAIL, 0);
    session_t failed;
    reply_t e;
    CHECK(!try_open(&failed, s4.p, &(launch_t){.cell = "cell_counter_v1"}, &e));
    expect_error(&e, "E_STORE_WRITE");
    drop(&e);
    CHECK(records_where(s4.p, "commit", NULL, 0) == 0 && entries(P("%s/checkpoints", s4.p)) == 0);
    disarm();
    open_ok(&se, s4.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(records_where(s4.p, "commit", NULL, 0) == 1);
    close_session(&se);
    open_ok(&se, s4.p, &(launch_t){.restore = true});
    close_session(&se);

    /* A lost reply: the commit happened exactly once, and resending the request is stale. */
    path_t s5 = new_dir("lost-reply");
    open_ok(&se, s5.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    crash_session(&se);
    open_ok(&se, s5.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 2 && records_where(s5.p, "commit", "gen", 2) == 1);
    close_session(&se);
}

/* ---- 8. Torn and corrupt journals ------------------------------------------------------ */

/* An uncertain root commit of a new store: the start fails, and on restart the commit
 * wins only if its complete line survived; otherwise the fresh start begins above the
 * surviving reservation. */
static void uncertain_root(const char *point, int mode, bool survives)
{
    path_t store = new_dir("uncertain-root");
    arm(point, mode, 1); /* the reservation's append proceeds; the root commit's is uncertain */
    reply_t r = open_fail(store.p, &(launch_t){.cell = "cell_counter_v1"}, "E_STORE_WRITE");
    drop(&r);
    CHECK(!armed_left());
    CHECK(journal_count(store.p) == 2);
    if (!survives) drop_last_line(store.p);

    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    uint64_t root = survives ? 1 : 2;
    CHECK(zorn_host_generation(se.h) == root);
    CHECK(records_where(store.p, "reserve", "gen", 1) == 1);
    CHECK(records_where(store.p, "reserve", "gen", 2) == (survives ? 0u : 1u));
    CHECK(records_where(store.p, "commit", NULL, 0) == 1);
    r = commit_of(store.p, root);
    EXPECT(r, is_str(&r, "transition", "start") && is_null(&r, "parent"));
    drop(&r);
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == root + 1);
    close_session(&se);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == root + 1);
    close_session(&se);
}

/* A failed root commit of a new store leaves only its reservation: the next fresh
 * start begins above it (DESIGN.md §7.8), and its commit is still a root. */
static void test_root_commit_fault(void)
{
    path_t store = new_dir("root-fault");
    arm("journal.append", ZORN_STORE_FAIL, 1); /* skip the reservation, fail the commit */
    reply_t r = open_fail(store.p, &(launch_t){.cell = "cell_counter_v1"}, "E_STORE_WRITE");
    drop(&r);
    CHECK(!armed_left());
    CHECK(journal_count(store.p) == 1);
    CHECK(records_where(store.p, "reserve", "gen", 1) == 1);
    CHECK(records_where(store.p, "commit", NULL, 0) == 0);

    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(zorn_host_generation(se.h) == 2);
    CHECK(records_where(store.p, "reserve", "gen", 1) == 1);
    CHECK(records_where(store.p, "reserve", "gen", 2) == 1);
    r = commit_of(store.p, 2);
    EXPECT(r, is_str(&r, "transition", "start") && is_null(&r, "parent"));
    drop(&r);
    expect_head(store.p, commit_seq(store.p, 2));
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 3);
    close_session(&se);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 3);
    close_session(&se);

    uncertain_root("journal.append", ZORN_STORE_FAIL_AFTER, true);
    uncertain_root("journal.append", ZORN_STORE_FAIL_AFTER, false);
    uncertain_root("journal.sync", ZORN_STORE_FAIL, true);
    uncertain_root("journal.sync", ZORN_STORE_FAIL, false);
}

static void test_corrupt_journal(void)
{
    path_t store = new_dir("corrupt");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    close_session(&se); /* reserve, commit, reserve, commit, shutdown checkpoint */
    const char *journal = journal_of(store.p);
    size_t len;
    char *orig = slurp(journal, &len);
    CHECK(journal_count(store.p) == 5);

    /* An unterminated last line is ignored and repaired under the lock. */
    append_text(journal, "{\"seq\":6,\"ty");
    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, count(&r, "store.warnings") == 1 && is_str(&r, "store.warnings[0].kind", "torn_tail"));
    drop(&r);
    CHECK(size_of(journal) == (long long)len);
    close_session(&se);

    /* Malformed terminated records, non-increasing seq, broken parentage: E_STORE_CORRUPT. */
    static const char *const appended[] = {
        "{\"seq\":6}\n",
        "[1]\n",
        "not json\n",
        "\n",
        "{\"seq\":6,\"type\":\"bogus\",\"time\":1}\n",
        "{\"seq\":5,\"type\":\"reserve\",\"time\":1,\"gen\":3}\n",
        "{\"seq\":6,\"type\":\"reserve\",\"time\":1,\"gen\":2}\n",
        "{\"seq\":6,\"type\":\"reserve\",\"time\":1,\"gen\":1}\n",
        "{\"seq\":6,\"type\":\"fault\",\"time\":1,\"gen\":1,\"tick\":0,\"fault\":{\"kind\":\"trap\"}}\n",
        "{\"seq\":6,\"type\":\"checkpoint\",\"time\":1,\"commit\":2,\"gen\":1,\"tick\":0,\"bytes\":1,\"reason\":\"request\"}\n",
        "{\"seq\":6,\"type\":\"checkpoint\",\"time\":1,\"commit\":4,\"gen\":2,\"tick\":0,\"bytes\":1,\"reason\":\"why\"}\n",
    };
    for (size_t i = 0; i < sizeof(appended) / sizeof(appended[0]); i++) {
        spit(journal, orig, len);
        append_text(journal, appended[i]);
        r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
        EXPECT(r, num(&r, "error.details.line") == 6 && num(&r, "error.details.offset") == (int64_t)len);
        drop(&r);
    }
    const char *root = strchr(orig, '\n') + 1;
    spit(journal, root, len - (size_t)(root - orig));
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
    EXPECT(r, num(&r, "error.details.line") == 1 && num(&r, "error.details.offset") == 0);
    drop(&r);
    char *bad = strdup(orig), *p = strstr(bad, "\"parent\":2,");
    CHECK(bad && p && !strstr(p + 1, "\"parent\":2,"));
    p[9] = '1';
    spit(journal, bad, len);
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
    EXPECT(r, num(&r, "error.details.line") == 4);
    drop(&r);
    free(bad);
    bad = strdup(orig);
    p = strstr(bad, "\"transition\":\"patch\"");
    CHECK(bad && p);
    memcpy(p + 14, "start", 5); /* a second start commit */
    spit(journal, bad, len);
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
    drop(&r);
    free(bad);

    spit(journal, orig, len);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 2);
    close_session(&se);
    free(orig);
}

/* ---- 9. Open errors: lock, mismatch, empty store, damaged head artifact, stale HEAD ------ */

static void test_open_errors(void)
{
    path_t empty = new_dir("empty");
    reply_t r = open_fail(empty.p, &(launch_t){0}, "E_TARGET_NOT_FOUND");
    drop(&r);
    CHECK(!exists(journal_of(empty.p)));
    r = open_fail(empty.p, &(launch_t){.cell = "cell_counter_v1", .restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, is_str(&r, "error.details.missing", "root"));
    drop(&r);

    path_t store = new_dir("errors");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_LOCKED");
    EXPECT(r, is_str(&r, "error.details.store_dir", store.p));
    drop(&r);
    close_session(&se);

    r = open_fail(store.p, &(launch_t){.cell = "cell_counter_v2"}, "E_STORE_MISMATCH");
    EXPECT(r, is_str(&r, "error.details.store_ir_hash", IR_C1) && is_str(&r, "error.details.ir_hash", IR_C2));
    drop(&r);
    static const char *const clock[] = {"clock"};
    r = open_fail(store.p, &(launch_t){.cell = "cell_counter_v1", .grants = clock, .grant_count = 1, .grants_set = true},
                  "E_STORE_MISMATCH");
    drop(&r);
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1", .restore = true, .grants_set = true});
    close_session(&se);

    /* A garbage HEAD is rebuilt from the journal. */
    spit(P("%s/HEAD", store.p), "garbage", 7);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, is_str(&r, "store.warnings[0].kind", "head_rebuilt"));
    drop(&r);
    close_session(&se);
    expect_head(store.p, 2);

    /* The head artifact is verified against its digest before anything runs. */
    char id[65];
    commit_artifact(store.p, 1, id);
    const char *so = P("%s/artifacts/%s/cell.so", store.p, id);
    flip_byte(so, 100);
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, is_str(&r, "error.details.missing", "artifact") && is_str(&r, "error.details.artifact_id", id));
    drop(&r);
    CHECK(unlink(P("%s/artifacts/%s/cell.so", store.p, id)) == 0);
    r = open_fail(store.p, &(launch_t){0}, "E_CHECKPOINT_LINEAGE_BROKEN");
    drop(&r);
}

/* ---- 9b. run <cell-name> --store: the name must be the stored head's (tk-a881a9) --------- */

static void test_cell_name(void)
{
    path_t store = new_dir("named");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    for (int i = 0; i < 3; i++) zorn_host_tick(se.h);
    close_session(&se); /* the shutdown checkpoint holds count 3 at tick 3 */
    size_t records = journal_count(store.p);

    /* A torn tail and a garbage HEAD: a refused start must repair neither. */
    append_text(journal_of(store.p), "{\"seq\":");
    spit(P("%s/HEAD", store.p), "garbage", 7);
    size_t journal_len, head_len;
    char *journal = slurp(journal_of(store.p), &journal_len);
    char *head = slurp(P("%s/HEAD", store.p), &head_len);
    size_t files = entries(P("%s/checkpoints", store.p));
    for (int restore = 0; restore < 2; restore++) {
        reply_t r = open_fail(store.p, &(launch_t){.name = "countr", .restore = restore}, "E_STORE_MISMATCH");
        EXPECT(r, is_str(&r, "error.details.cell_name", "countr") && is_str(&r, "error.details.store_cell_name", "counter"));
        EXPECT(r, is_str(&r, "error.details.store_dir", store.p) && num(&r, "error.details.commit_id") == 2);
        drop(&r);
        size_t n;
        char *now = slurp(journal_of(store.p), &n);
        CHECK(n == journal_len && memcmp(now, journal, n) == 0);
        free(now);
        now = slurp(P("%s/HEAD", store.p), &n);
        CHECK(n == head_len && memcmp(now, head, n) == 0);
        free(now);
        CHECK(entries(P("%s/checkpoints", store.p)) == files);
    }
    free(journal);
    free(head);

    /* The matching name restores the state, and only then repairs the tail and the cache. */
    open_ok(&se, store.p, &(launch_t){.name = "counter", .restore = true});
    reply_t r = report(&se);
    EXPECT(r, flag(&r, "store.restored") && num(&r, "store.tick") == 3);
    EXPECT(r, is_str(&r, "store.warnings[0].kind", "torn_tail") && is_str(&r, "store.warnings[1].kind", "head_rebuilt"));
    drop(&r);
    r = call(se.h, "state", "{\"path\":\"count\"}");
    EXPECT(r, ok(&r) && num(&r, "result.value") == 3);
    drop(&r);
    close_session(&se);
    CHECK(journal_count(store.p) == records);

    /* Without --restore the matching name reinitializes the stored cell. */
    open_ok(&se, store.p, &(launch_t){.name = "counter"});
    r = report(&se);
    EXPECT(r, flag(&r, "store.reinitialized") && num(&r, "store.tick") == 0);
    drop(&r);
    r = call(se.h, "state", "{\"path\":\"count\"}");
    EXPECT(r, ok(&r) && num(&r, "result.value") == 0);
    drop(&r);
    close_session(&se);

    /* A store without a committed generation holds no named cell. */
    path_t empty = new_dir("named-empty");
    spit(journal_of(empty.p), "", 0);
    r = open_fail(empty.p, &(launch_t){.name = "counter"}, "E_TARGET_NOT_FOUND");
    EXPECT(r, is_str(&r, "error.details.cell_name", "counter") && is_str(&r, "error.details.store_dir", empty.p));
    drop(&r);
    CHECK(size_of(journal_of(empty.p)) == 0);
}

static void test_restart_anchor_veto(void)
{
    path_t store = new_dir("restart-veto");
    session_t se;
    unsigned destroys = 0;
    zorn_platform_set_log_sink(count_destroy, &destroys);
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_log"});
    ticks(se.h, 3);
    close_session(&se);
    CHECK(destroys == 1);

    char before[65], after[65];
    sha_file(journal_of(store.p), before);
    arm("journal.append", ZORN_STORE_FAIL, 0);
    reply_t r = open_fail(store.p, &(launch_t){0}, "E_STORE_WRITE");
    drop(&r);
    sha_file(journal_of(store.p), after);
    CHECK(!armed_left() && destroys == 1 && strcmp(before, after) == 0);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_tick_count(se.h) == 3 && state_i64(se.h, "count") == 3);
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){0});
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "restart") && num(&r, "tick") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 0);
    close_session(&se);
    zorn_platform_set_log_sink(quiet_log, NULL);
}

/* ---- 10. Broken lineage, and restart without --restore ---------------------------------- */

static void test_lineage_broken(void)
{
    path_t store = new_dir("broken");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "store_counter_two"});
    patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 0);
    patch_ok(se.h, "store_counter_times2", IR_S3, IR_S2, 0);
    crash_session(&se);
    char id[65];
    commit_artifact(store.p, 2, id);
    remove_tree(P("%s/artifacts/%s", store.p, id));
    reply_t r = open_fail(store.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, num(&r, "error.details.commit_id") == 4 && is_str(&r, "error.details.missing", "artifact"));
    drop(&r);

    /* Without --restore only the head artifact is needed: init runs on the same commit and
     * its state is anchored before any work. */
    open_ok(&se, store.p, &(launch_t){0});
    r = report(&se);
    EXPECT(r, flag(&r, "store.reinitialized") && !flag(&r, "store.restored") && num(&r, "store.gen") == 3);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 7 && num(&r, "store.tick") == 0);
    drop(&r);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "restart") && num(&r, "commit") == 6 && num(&r, "tick") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 2 && zorn_host_dirty_since_parent(se.h));
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 7 && count(&r, "store.replayed") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 2);
    close_session(&se);
}

/* ---- 11. A bad optional checkpoint falls back; a bad required anchor is fatal ----------- */

static void test_checkpoint_fallback(void)
{
    path_t store = new_dir("fallback");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 1) == 3);
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 2) == 4);
    crash_session(&se);

    flip_byte(ckpt(store.p, 4), -1); /* payload/CRC */
    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 3 && num(&r, "store.tick") == 1);
    EXPECT(r, count(&r, "store.warnings") == 1 && is_str(&r, "store.warnings[0].kind", "checkpoint_skipped"));
    EXPECT(r, is_str(&r, "store.warnings[0].code", "E_CHECKPOINT_INVALID") && num(&r, "store.warnings[0].seq") == 4);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 1);
    close_session(&se);
    CHECK(journal_count(store.p) == 4);

    flip_byte(ckpt(store.p, 3), 0); /* header */
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.tick") == 0 && count(&r, "store.warnings") == 2);
    EXPECT(r, num(&r, "store.warnings[0].seq") == 4 && num(&r, "store.warnings[1].seq") == 3);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 0);
    close_session(&se);

    CHECK(truncate(ckpt(store.p, 2), 10) == 0); /* the root's required anchor */
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, is_str(&r, "error.details.missing", "checkpoint") && num(&r, "error.details.checkpoint") == 2);
    drop(&r);

    open_ok(&se, store.p, &(launch_t){0});
    r = report(&se);
    EXPECT(r, flag(&r, "store.reinitialized") && num(&r, "store.checkpoint.seq") == 5);
    drop(&r);
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 5 && count(&r, "store.warnings") == 0);
    drop(&r);
    close_session(&se);
}

/* ---- 12. Retention: newest bound anchor, restart anchors, newest K optional ones -------- */

static void expect_files(const char *store, const uint64_t *seqs, size_t n)
{
    CHECK(entries(P("%s/checkpoints", store)) == n);
    for (size_t i = 0; i < n; i++)
        if (!exists(ckpt(store, seqs[i]))) FAIL("checkpoint %llu is missing", (unsigned long long)seqs[i]);
}

static void test_retention(void)
{
    path_t store = new_dir("retention");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1", .keep = 2});
    for (uint64_t t = 1; t <= 4; t++) {
        ticks(se.h, 1);
        CHECK(checkpoint_ok(se.h, t) == t + 2);
    }
    expect_files(store.p, (const uint64_t[]){2, 5, 6}, 3);
    close_session(&se);

    open_ok(&se, store.p, &(launch_t){.keep = 2}); /* restart anchor 7, kept regardless of K */
    expect_files(store.p, (const uint64_t[]){2, 5, 6, 7}, 4);
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 1) == 8);
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 2) == 9);
    expect_files(store.p, (const uint64_t[]){2, 7, 8, 9}, 4);
    reply_t r = journal_rec(store.p, 2);
    EXPECT(r, num(&r, "seq") == 3); /* retired files keep their records */
    drop(&r);

    /* A bound result checkpoint makes every older anchor unnecessary. */
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    expect_files(store.p, (const uint64_t[]){11}, 1);
    crash_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 11 && num(&r, "store.tick") == 2);
    drop(&r);
    close_session(&se);
}

/* ---- 13. Restore twice: same state, generations, seq and grants; then one more commit ---- */

static void test_restore_twice(void)
{
    static const char *const clock[] = {"clock"};
    path_t store = new_dir("twice");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1", .grants = clock, .grant_count = 1, .grants_set = true});
    ticks(se.h, 2);
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    /* A failed attempt after its reservation consumes generation 3. */
    disarm();
    arm("journal.append", ZORN_STORE_FAIL, 1);
    reply_t r = patch(se.h, "cell_counter_v3", IR_C3, IR_C2, 0);
    expect_error(&r, "E_STORE_WRITE");
    drop(&r);
    ticks(se.h, 1);
    close_session(&se); /* shutdown checkpoint at tick 3 */
    size_t len0;
    char *j0 = slurp(journal_of(store.p), &len0);

    for (int round = 0; round < 2; round++) {
        /* The stored grants apply; an equal launch set is accepted. */
        if (round == 0) open_ok(&se, store.p, &(launch_t){.restore = true});
        else open_ok(&se, store.p, &(launch_t){.restore = true, .grants = clock, .grant_count = 1, .grants_set = true});
        r = report(&se);
        EXPECT(r, num(&r, "store.gen") == 2 && num(&r, "store.tick") == 3 && num(&r, "store.checkpoint.seq") == 7);
        drop(&r);
        r = call(se.h, "inspect", "{\"brief\":true}");
        EXPECT(r, num(&r, "result.generation") == 2 && num(&r, "result.tick") == 3);
        EXPECT(r, count(&r, "result.caps.granted") == 1 && is_str(&r, "result.caps.granted[0]", "clock"));
        drop(&r);
        CHECK(state_i64(se.h, "count") == 4);
        close_session(&se);
        size_t len;
        char *j = slurp(journal_of(store.p), &len);
        CHECK(len == len0 && memcmp(j, j0, len) == 0);
        free(j);
    }

    /* One later commit: numbering skips the consumed reservation, the parent is the active
     * commit, and restoring from a standalone anchor counts as a mutation since the parent. */
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 4);
    reply_t c = commit_of(store.p, 4);
    EXPECT(c, num(&c, "seq") == 9 && num(&c, "parent") == 4 && num(&c, "tick") == 3);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && count(&c, "grants") == 1 && is_str(&c, "grants[0]", "clock"));
    drop(&c);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == 4 && is_str(&r, "result.entries[2].status", "rolled_back"));
    EXPECT(r, num(&r, "result.entries[2].gen") == 3 && is_str(&r, "result.entries[3].status", "active"));
    EXPECT(r, num(&r, "result.entries[3].parent_gen") == 2);
    drop(&r);
    /* Older generations are not retained across a restart (DESIGN.md §7.6). */
    r = rollback(se.h, 1, "code", 0);
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    close_session(&se);
    free(j0);
}

/* ---- 14. On-fault restore without a retained snapshot ---------------------------------- */

static void expect_original_step_fault(zorn_host_t *h)
{
    reply_t r = call(h, "inspect", "{\"brief\":true}");
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_ASSERT") &&
              is_str(&r, "result.last_fault.function", "unit_cell.step") && num(&r, "result.last_fault.tick") == 13);
    drop(&r);
}

static void fault_restore_at_tick_13(session_t *se, const char *store)
{
    open_ok(se, store, &(launch_t){.cell = "unit_cell", .restore_on_fault = true});
    ticks(se->h, 5);
    CHECK(checkpoint_ok(se->h, 5) == 3);
    ticks(se->h, 8);
    CHECK(state_i64(se->h, "amount") == 17 && zorn_host_tick_count(se->h) == 13);
}

static void test_fault_restore(void)
{
    path_t store = new_dir("fault-restore");
    session_t se;
    fault_restore_at_tick_13(&se, store.p);
    ticks(se.h, 1); /* the step traps at 17 */
    CHECK(zorn_host_status(se.h) == ZORN_HOST_RUNNING && state_i64(se.h, "amount") == 9);
    CHECK(zorn_host_tick_count(se.h) == 13);
    expect_original_step_fault(se.h);
    reply_t r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "fault-restore") && num(&r, "tick") == 13 && num(&r, "seq") == 4);
    EXPECT(r, num(&r, "commit") == commit_seq(store.p, 1));
    drop(&r);
    crash_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 4 && num(&r, "store.tick") == 13);
    drop(&r);
    CHECK(state_i64(se.h, "amount") == 9);
    close_session(&se);

    /* Parking on a fault journals it (not as history), and the parked state is anchored at
     * shutdown. */
    path_t parked = new_dir("fault-park");
    open_ok(&se, parked.p, &(launch_t){.cell = "unit_cell"});
    ticks(se.h, 14);
    CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED && zorn_host_tick_count(se.h) == 13);
    r = journal_rec(parked.p, -1);
    EXPECT(r, is_str(&r, "type", "fault") && num(&r, "seq") == 3 && num(&r, "gen") == 1 && num(&r, "tick") == 13);
    EXPECT(r, zorn_json_kind(at(&r, "fault")) == ZORN_JSON_OBJECT);
    drop(&r);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == 1);
    drop(&r);
    close_session(&se);
    r = journal_rec(parked.p, -1);
    EXPECT(r, is_str(&r, "reason", "shutdown") && num(&r, "tick") == 13 && num(&r, "seq") == 4);
    drop(&r);
}

static void test_fault_restore_publication(void)
{
    const struct {
        const char *point;
        int mode;
        uint64_t restart_tick; /* zero for a definite veto */
    } cases[] = {
        {"checkpoint.write", ZORN_STORE_FAIL, 0},
        {"journal.append", ZORN_STORE_FAIL, 0},
        {"journal.append", ZORN_STORE_FAIL_AFTER, 13},
        {"journal.sync", ZORN_STORE_FAIL, 13},
        {"journal.sync", ZORN_STORE_FAIL, 5},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        path_t store = new_dir("fault-restore-publication");
        session_t se;
        fault_restore_at_tick_13(&se, store.p);
        arm(cases[i].point, cases[i].mode, 0);
        ticks(se.h, 1);
        CHECK(!armed_left() && zorn_host_tick_count(se.h) == 13 && zorn_host_generation(se.h) == 1);

        if (!cases[i].restart_tick) {
            CHECK(!zorn_host_should_exit(se.h, NULL) && zorn_host_status(se.h) == ZORN_HOST_PARKED);
            CHECK(state_i64(se.h, "amount") == 17);
            expect_original_step_fault(se.h);
            CHECK(records_where(store.p, "checkpoint", NULL, 0) == 1 && !exists(ckpt(store.p, 4)));
            close_session(&se);
            continue;
        }

        int status = -1;
        CHECK(zorn_host_should_exit(se.h, &status) && status == ZORN_HOST_EXIT_FAULT);
        reply_t r = call(se.h, "checkpoint", NULL);
        expect_error(&r, "E_SHUTTING_DOWN");
        drop(&r);
        ticks(se.h, 1);
        CHECK(zorn_host_tick_count(se.h) == 13);
        close_session(&se);
        CHECK(journal_count(store.p) == 4 && exists(ckpt(store.p, 4)));
        if (cases[i].restart_tick == 5) drop_last_line(store.p);
        open_ok(&se, store.p, &(launch_t){.restore = true});
        CHECK(state_i64(se.h, "amount") == 9);
        CHECK(zorn_host_tick_count(se.h) == cases[i].restart_tick);
        close_session(&se);
    }
}

/* ---- 15. The zorn-host extension (last: its options are process-wide) -------------- */

static void test_extension(void)
{
    path_t gen = new_dir("gen");
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.tick_ms = 16;
    cfg.so_path = fx("cell_counter_v1");
    cfg.gen_dir = gen.p;
    zorn_host_error_t err;
    zorn_host_error_init(&err);

    /* Without --store the checkpoint method exists and refuses. */
    CHECK(zorn_ext_store.pre_create(&cfg, &err));
    zorn_json_t j = {0};
    zorn_host_t *h = zorn_host_create(&cfg, &j);
    CHECK(h);
    zorn_json_destroy(&j);
    CHECK(zorn_ext_store.post_create(h, &err));
    reply_t r = call(h, "checkpoint", NULL);
    expect_error(&r, "E_NO_STORE");
    drop(&r);
    zorn_json_t ready = {0};
    CHECK(zorn_json_object_begin(&ready) && zorn_ext_store.ready(&ready) && zorn_json_object_end(&ready));
    CHECK(strcmp(zorn_json_data(&ready), "{}") == 0);
    zorn_json_destroy(&ready);
    zorn_host_destroy(h);

    CHECK(zorn_ext_store.parse_flag("--store=", NULL) == -1);
    CHECK(zorn_ext_store.parse_flag("--checkpoint-every", "x") == -1);
    CHECK(zorn_ext_store.parse_flag("--checkpoint-every", NULL) == -1);
    CHECK(zorn_ext_store.parse_flag("--paused", NULL) == 0);
    CHECK(zorn_ext_store.parse_flag("--expect-cell", NULL) == -1);
    CHECK(zorn_ext_store.parse_flag("--expect-cell", "9x") == -1);
    CHECK(zorn_ext_store.parse_flag("--expect-cell", "../x") == -1);
    CHECK(zorn_ext_store.parse_flag("--checkpoint-every", "3") == 2);
    zorn_host_error_init(&err);
    CHECK(!zorn_ext_store.pre_create(&cfg, &err) && strcmp(err.code, "E_USAGE") == 0);

    path_t store = new_dir("ext");
    CHECK(zorn_ext_store.parse_flag("--store", fx("cell_counter_v1")) == 1); /* the cell, not a directory */
    CHECK(zorn_ext_store.parse_flag("--store", "--paused") == 1);
    CHECK(zorn_ext_store.parse_flag(P("--store=%s/elsewhere", store.p), NULL) == 1);
    CHECK(zorn_ext_store.parse_flag("--store", store.p) == 2);
    zorn_host_error_init(&err);
    CHECK(zorn_ext_store.pre_create(&cfg, &err));
    CHECK(cfg.store.commit && cfg.store_dir && strcmp(cfg.store_dir, store.p) == 0);
    j = (zorn_json_t){0};
    h = zorn_host_create(&cfg, &j);
    CHECK(h);
    zorn_json_destroy(&j);
    CHECK(zorn_ext_store.post_create(h, &err));
    ready = (zorn_json_t){0};
    CHECK(zorn_json_object_begin(&ready) && zorn_ext_store.ready(&ready) && zorn_json_object_end(&ready));
    r = parse_text(zorn_json_data(&ready));
    EXPECT(r, flag(&r, "store.new") && is_str(&r, "store.dir", store.p));
    drop(&r);
    zorn_json_destroy(&ready);

    /* --checkpoint-every 3: anchors at ticks 3 and 6, then the shutdown checkpoint. */
    ticks(h, 7);
    r = journal_rec(store.p, 2);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 3);
    drop(&r);
    r = journal_rec(store.p, 3);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 6);
    drop(&r);
    zorn_host_destroy(h);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "shutdown") && num(&r, "tick") == 7 && num(&r, "seq") == 5);
    drop(&r);
    CHECK(entries(gen.p) == 0);
    /* The store stays open (and locked) until the process exits. */
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_LOCKED");
    drop(&r);
}

/* ---- 16. Coverage gaps of tk-02f360 (DESIGN.md §§7.5, 7.8; A29, A30) ------------------- */

extern char **environ; /* posix_spawn of the cadence child */

static int64_t now_ms(void)
{
    struct timespec ts;
    CHECK(clock_gettime(CLOCK_REALTIME, &ts) == 0);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static char *head_bytes(const char *store)
{
    return slurp(P("%s/HEAD", store), NULL);
}

static void expect_head_bytes(const char *store, const char *want, const char *after)
{
    char *b = head_bytes(store);
    if (strcmp(b, want) != 0) FAIL("HEAD changed after %s: %s, expected %s", after, b, want);
    free(b);
}

static void expect_record_time(const reply_t *r, int64_t lo, int64_t hi)
{
    int64_t t = num(r, "time");
    if (t < lo || t > hi) FAIL("time %lld outside [%lld, %lld] in %s", (long long)t, (long long)lo, (long long)hi, r->text);
}

/* Rewrites the little-endian i64 at byte offset off of a ZRSTATE1 payload and
 * recomputes the CRC trailer: a well-formed checkpoint with another value. */
static void ckpt_set_i64(const char *path, size_t off, int64_t value)
{
    size_t n;
    unsigned char *b = (unsigned char *)slurp(path, &n);
    CHECK(n > 8 + 2 && memcmp(b, ZORN_ZORNSTATE_MAGIC, ZORN_ZORNSTATE_MAGIC_LEN) == 0);
    size_t triple = (size_t)b[8] | (size_t)b[9] << 8;
    size_t payload = 8 + 2 + triple + 3 * 8 + 128 + 8;
    CHECK(payload + off + 8 + 4 <= n);
    uint64_t u = (uint64_t)value;
    for (int i = 0; i < 8; i++) b[payload + off + (size_t)i] = (unsigned char)(u >> (8 * i));
    uint32_t crc = zorn_crc32_update(0, b, n - 4);
    for (int i = 0; i < 4; i++) b[n - 4 + (size_t)i] = (unsigned char)(crc >> (8 * i));
    spit(path, (const char *)b, n);
    free(b);
}

/* The journal line by line, as bytes, for unchanged-journal checks. */
static void expect_journal_bytes(const char *store, const char *want, size_t len, const char *after)
{
    size_t n;
    char *j = slurp(journal_of(store), &n);
    if (n != len || memcmp(j, want, n) != 0) FAIL("the journal changed after %s", after);
    free(j);
}

/* Replaces the only occurrence of from in the journal line of seq by to. */
static void journal_replace(const char *store, int64_t seq, const char *from, const char *to)
{
    size_t n;
    char *b = slurp(journal_of(store), &n), key[40];
    snprintf(key, sizeof(key), "{\"seq\":%lld,", (long long)seq);
    char *line = strstr(b, key);
    CHECK(line);
    char *end = strchr(line, '\n');
    CHECK(end);
    *end = '\0';
    char *at = strstr(line, from);
    CHECK(at && !strstr(at + 1, from));
    *end = '\n';
    size_t fl = strlen(from), tl = strlen(to);
    char *out = malloc(n - fl + tl);
    CHECK(out);
    size_t pre = (size_t)(at - b);
    memcpy(out, b, pre);
    memcpy(out + pre, to, tl);
    memcpy(out + pre + tl, at + fl, n - pre - fl);
    spit(journal_of(store), out, n - fl + tl);
    free(out);
    free(b);
}

static size_t checkpoints_with_reason(const char *store, const char *reason)
{
    size_t total = journal_count(store), found = 0;
    for (size_t i = 0; i < total; i++) {
        reply_t r = journal_rec(store, (long)i);
        if (is_str(&r, "type", "checkpoint") && is_str(&r, "reason", reason)) found++;
        drop(&r);
    }
    return found;
}

/* store.records-grants: note and time of commits; a reservation consumed by a failed
 * probation and one left by a crash before the commit append; HEAD moves only on a
 * commit, never on a rejection, an exec or a fault; restart numbers above both. */
static void test_records_grants(void)
{
    static const char *const log_grant[] = {"log"};
    path_t store = new_dir("records");
    session_t se;
    int64_t t0 = now_ms();
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_log", .grants = log_grant, .grant_count = 1,
                                      .grants_set = true});
    int64_t t1 = now_ms();
    /* (a) The root commit: time within the call, empty note, the full granted set. */
    reply_t c = commit_of(store.p, 1);
    EXPECT(c, num(&c, "seq") == 2 && is_str(&c, "note", "") && count(&c, "grants") == 1 && is_str(&c, "grants[0]", "log"));
    expect_record_time(&c, t0, t1);
    drop(&c);
    c = journal_rec(store.p, 0);
    EXPECT(c, is_str(&c, "type", "reserve") && num(&c, "gen") == 1);
    expect_record_time(&c, t0, t1);
    drop(&c);
    char *head = head_bytes(store.p);
    CHECK(strcmp(head, "2\n") == 0);

    /* (b) Reserve generation 2, then fail its probation: the reservation stays, no commit. */
    reply_t r = call(se.h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                     "\"probation_ticks\":1,\"note\":\"trial\"}", fx("cell_counter_logtrap"), IR_CL2, IR_CL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    r = journal_rec(store.p, 2);
    EXPECT(r, is_str(&r, "type", "reserve") && num(&r, "seq") == 3 && num(&r, "gen") == 2);
    drop(&r);
    r = journal_rec(store.p, 3);
    EXPECT(r, is_str(&r, "type", "attempt") && num(&r, "seq") == 4 && num(&r, "gen") == 2);
    EXPECT(r, is_str(&r, "status", "rolled_back") && is_str(&r, "note", "trial") && is_str(&r, "kind", "patch"));
    drop(&r);
    CHECK(records_where(store.p, "commit", "gen", 2) == 0 && zorn_host_generation(se.h) == 1);
    CHECK(state_i64(se.h, "count") == 0 && state_i64(se.h, "ticks") == 0); /* the pre-patch state */
    expect_head_bytes(store.p, head, "a failed probation");

    /* (c) A rejection reserves nothing and does not move HEAD. */
    size_t before = journal_count(store.p);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    CHECK(records_where(store.p, "reserve", NULL, 0) == 2);
    CHECK(journal_count(store.p) == before + 1);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "type", "attempt") && is_str(&r, "status", "rejected") && is_null(&r, "gen"));
    drop(&r);
    expect_head_bytes(store.p, head, "a rejection");

    /* (d) Crash after the reservation of generation 3, before its commit record is durable. */
    CHECK(patch_ok(se.h, "cell_counter_logtrap", IR_CL2, IR_CL, 0) == 3);
    crash_session(&se);
    drop_last_line(store.p);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "type", "reserve") && num(&r, "gen") == 3);
    int64_t last_seq = num(&r, "seq");
    drop(&r);
    CHECK(records_where(store.p, "commit", NULL, 0) == 1);

    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.gen") == 1 && num(&r, "store.commit_id") == 2);
    EXPECT(r, count(&r, "store.warnings") == 1 && is_str(&r, "store.warnings[0].kind", "head_rebuilt"));
    drop(&r);
    expect_head_bytes(store.p, head, "a restart that rebuilt HEAD");
    CHECK(zorn_host_generation(se.h) == 1);
    /* Numbering resumes above the surviving reservations and records. */
    int64_t t2 = now_ms();
    r = call(se.h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
             "\"probation_ticks\":0,\"note\":\"after the crash\"}", fx("cell_counter_logtrap"), IR_CL2, IR_CL);
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 4);
    drop(&r);
    int64_t t3 = now_ms();
    r = journal_rec(store.p, -2);
    EXPECT(r, is_str(&r, "type", "reserve") && num(&r, "gen") == 4 && num(&r, "seq") == last_seq + 1);
    drop(&r);
    c = commit_of(store.p, 4);
    EXPECT(c, num(&c, "seq") == last_seq + 2 && num(&c, "parent") == 2 && is_str(&c, "note", "after the crash"));
    EXPECT(c, is_str(&c, "transition", "patch") && is_str(&c, "ir_hash", IR_CL2) && is_str(&c, "base_ir_hash", IR_CL));
    EXPECT(c, count(&c, "grants") == 1 && is_str(&c, "grants[0]", "log"));
    expect_record_time(&c, t2, t3);
    drop(&c);
    expect_head(store.p, last_seq + 2);
    free(head);
    head = head_bytes(store.p);

    /* (e) A fault parks the cell: a fault record, not history, and HEAD stays. */
    size_t hist;
    r = call(se.h, "history", NULL);
    hist = count(&r, "result.entries");
    drop(&r);
    ticks(se.h, 1);
    CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "type", "fault") && num(&r, "gen") == 4);
    drop(&r);
    r = call(se.h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == hist);
    drop(&r);
    expect_head_bytes(store.p, head, "a fault");
    close_session(&se);
    free(head);

    /* (f) An exec is history, not a commit: HEAD stays. */
    path_t ex = new_dir("records-exec");
    open_ok(&se, ex.p, &(launch_t){.cell = "unit_cell_next", .unit = true});
    head = head_bytes(ex.p);
    r = exec_unit(se.h, "unit_exec");
    expect_ok(&r);
    drop(&r);
    r = journal_rec(ex.p, -1);
    EXPECT(r, is_str(&r, "type", "exec") && is_str(&r, "note", ""));
    drop(&r);
    CHECK(records_where(ex.p, "commit", NULL, 0) == 1);
    expect_head_bytes(ex.p, head, "an exec");
    free(head);
    close_session(&se);
}

/* The child half of test_checkpoint: the zorn-host extension with
 * --checkpoint-every 2 (its state is process-wide, so it runs in a fresh process). */
static void checkpoint_cadence_child(void)
{
    path_t gen = new_dir("gen");
    path_t store = new_dir("cadence");
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.tick_ms = 16;
    cfg.max_ticks = 9;
    cfg.so_path = fx("cell_counter_v1");
    cfg.gen_dir = gen.p;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_ext_store.parse_flag("--store", store.p) == 2);
    CHECK(zorn_ext_store.parse_flag("--checkpoint-every", "2") == 2);
    CHECK(zorn_ext_store.pre_create(&cfg, &err));
    zorn_json_t j = {0};
    zorn_host_t *h = zorn_host_create(&cfg, &j);
    CHECK(h);
    zorn_json_destroy(&j);
    CHECK(zorn_ext_store.post_create(h, &err));
    reply_t batch = call(h, "pause", NULL);
    expect_ok(&batch);
    drop(&batch);
    batch = call(h, "tick", "{\"count\":5}");
    EXPECT(batch, ok(&batch) && num(&batch, "result.ticks_run") == 5 && num(&batch, "result.tick") == 5);
    drop(&batch);
    /* reserve, root commit, then periodic anchors at ticks 2 and 4 only. */
    CHECK(journal_count(store.p) == 4);
    reply_t r = journal_rec(store.p, 2);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 2 && num(&r, "commit") == 2);
    EXPECT(r, num(&r, "bytes") == size_of(ckpt(store.p, 3)));
    drop(&r);
    r = journal_rec(store.p, 3);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 4 && num(&r, "seq") == 4);
    drop(&r);
    /* The next due tick is 2 after the newest anchor, including a requested one. */
    reply_t c = call(h, "checkpoint", NULL);
    EXPECT(c, ok(&c) && num(&c, "result.tick") == 5);
    drop(&c);
    batch = call(h, "resume", NULL);
    expect_ok(&batch);
    drop(&batch);
    zorn_host_tick(h); /* 6 */
    CHECK(journal_count(store.p) == 5);
    zorn_host_tick(h); /* 7 */
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 7 && num(&r, "seq") == 6);
    drop(&r);
    /* The last permitted step is due for a checkpoint, even in an oversized batch. */
    batch = call(h, "pause", NULL);
    expect_ok(&batch);
    drop(&batch);
    batch = call(h, "tick", "{\"count\":5}");
    EXPECT(batch, ok(&batch) && num(&batch, "result.ticks_run") == 2 && num(&batch, "result.tick") == 9);
    drop(&batch);
    int status;
    CHECK(zorn_host_should_exit(h, &status) && status == 0);
    r = journal_rec(store.p, -1);
    EXPECT(r, is_str(&r, "reason", "periodic") && num(&r, "tick") == 9 && num(&r, "seq") == 7);
    drop(&r);
    zorn_host_destroy(h);
    r = journal_rec(store.p, -1);
    EXPECT(r, num(&r, "seq") == 7); /* the periodic anchor already holds this state */
    drop(&r);
    CHECK(entries(gen.p) == 0);
}

/* store.checkpoint: --checkpoint-every 2 cadence; default retention K = 3. */
static void test_checkpoint(void)
{
    if (getenv("ZORN_TEST_STORE_CADENCE")) {
        checkpoint_cadence_child();
        return;
    }
    for (int uncertain = 0; uncertain <= 1; uncertain++) {
        path_t failed = new_dir("cadence-fail");
        session_t se;
        open_ok(&se, failed.p, &(launch_t){.cell = "cell_counter_v1", .checkpoint_every = 2});
        reply_t r = call(se.h, "pause", NULL);
        expect_ok(&r);
        drop(&r);
        arm(uncertain ? "journal.sync" : "checkpoint.write", ZORN_STORE_FAIL, 1);
        r = call(se.h, "tick", "{\"count\":5}");
        expect_error(&r, "E_STORE_WRITE");
        EXPECT(r, num(&r, "error.details.ticks_run") == 4);
        if (uncertain) EXPECT(r, flag(&r, "error.details.indeterminate"));
        drop(&r);
        CHECK(zorn_host_tick_count(se.h) == 4 && zorn_host_should_exit(se.h, NULL) == (uncertain != 0));
        CHECK(!armed_left());
        disarm();
        crash_session(&se);
        open_ok(&se, failed.p, &(launch_t){.restore = true});
        CHECK(zorn_host_tick_count(se.h) == (uncertain ? 4u : 2u));
        close_session(&se);
    }
    /* keep = 0: the newest ZORN_STORE_DEFAULT_KEEP optional checkpoints, plus the bound root. */
    CHECK(ZORN_STORE_DEFAULT_KEEP == 3);
    path_t store = new_dir("keep-default");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    for (uint64_t t = 1; t <= 5; t++) {
        ticks(se.h, 1);
        CHECK(checkpoint_ok(se.h, t) == t + 2);
    }
    expect_files(store.p, (const uint64_t[]){2, 5, 6, 7}, 4);
    reply_t r = journal_rec(store.p, 2);
    EXPECT(r, num(&r, "seq") == 3 && is_str(&r, "reason", "request")); /* retired, still recorded */
    drop(&r);
    ticks(se.h, 1);
    close_session(&se); /* the shutdown checkpoint (seq 8) counts as optional */
    expect_files(store.p, (const uint64_t[]){2, 6, 7, 8}, 4);

    /* --checkpoint-every 2 through the extension, in a fresh process. */
    size_t n = 0;
    while (environ[n]) n++;
    char **env = calloc(n + 3, sizeof(*env));
    CHECK(env);
    size_t k = 0;
    for (size_t i = 0; i < n; i++)
        if (strncmp(environ[i], "ZORN_TEST_STORE_ONLY=", 19) != 0) env[k++] = environ[i];
    env[k++] = "ZORN_TEST_STORE_ONLY=checkpoint";
    env[k++] = "ZORN_TEST_STORE_CADENCE=1";
    env[k] = NULL;
    char *argv[] = {"test_store", NULL};
    pid_t pid;
    CHECK(posix_spawn(&pid, "/proc/self/exe", NULL, NULL, argv, env) == 0);
    free(env);
    int status = 0;
    CHECK(waitpid(pid, &status, 0) == pid);
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) FAIL("the --checkpoint-every 2 child failed (status %d)", status);
}

/* store.required-anchor: a trap after a live write, reinitialization and a state
 * replacement make the next code transition bind its result; an optional checkpoint
 * does not clear that; recovery never migrates an approximation nor replays probation. */
static void test_required_anchor(void)
{
    static const char *const log_grant[] = {"log"};
    session_t se;

    /* (a) A step that writes, then traps: the parked state differs from the parent. */
    path_t trap = new_dir("req-trap");
    open_ok(&se, trap.p, &(launch_t){.cell = "cell_counter_log", .grants = log_grant, .grant_count = 1,
                                     .grants_set = true});
    CHECK(patch_ok(se.h, "cell_counter_logtrap", IR_CL2, IR_CL, 0) == 2);
    reply_t c = commit_of(trap.p, 2);
    EXPECT(c, is_null(&c, "checkpoint")); /* clean parent, no probation */
    drop(&c);
    CHECK(!zorn_host_dirty_since_parent(se.h));
    ticks(se.h, 1);
    CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED && zorn_host_dirty_since_parent(se.h));
    CHECK(state_i64(se.h, "count") == 1 && state_i64(se.h, "ticks") == 1 && zorn_host_tick_count(se.h) == 0);
    CHECK(rollback_ok(se.h, 1, "code", 0) == 3);
    c = commit_of(trap.p, 3);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && num(&c, "probation_ticks") == 0);
    int64_t s3 = num(&c, "seq");
    drop(&c);
    crash_session(&se);
    open_ok(&se, trap.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == s3 && count(&r, "store.replayed") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 1 && state_i64(se.h, "ticks") == 1); /* not the root's zero */
    close_session(&se);

    /* (b) Reinitialization on a restart without --restore. */
    path_t reinit = new_dir("req-reinit");
    open_ok(&se, reinit.p, &(launch_t){.cell = "store_counter_two"});
    ticks(se.h, 3);
    crash_session(&se);
    open_ok(&se, reinit.p, &(launch_t){0});
    CHECK(state_i64(se.h, "count") == 2 && zorn_host_dirty_since_parent(se.h));
    CHECK(patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 0) == 2);
    c = commit_of(reinit.p, 2);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && flag(&c, "migrated") && num(&c, "tick") == 0);
    drop(&c);
    close_session(&se);

    /* (c) A state replacement (on-fault restore from a checkpoint). */
    path_t repl = new_dir("req-replace");
    open_ok(&se, repl.p, &(launch_t){.cell = "unit_cell", .restore_on_fault = true});
    ticks(se.h, 5);
    CHECK(checkpoint_ok(se.h, 5) == 3);
    ticks(se.h, 9); /* the 14th step traps; the checkpoint replaces the live state */
    CHECK(zorn_host_status(se.h) == ZORN_HOST_RUNNING && state_i64(se.h, "amount") == 9);
    CHECK(zorn_host_dirty_since_parent(se.h));
    CHECK(patch_ok(se.h, "unit_cell_next", UNIT_IR2, UNIT_IR1, 0) == 2);
    c = commit_of(repl.p, 2);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && num(&c, "tick") == 13);
    drop(&c);
    close_session(&se);

    /* (d) An optional checkpoint does not clear dirty-since-parent. */
    path_t opt = new_dir("req-optional");
    open_ok(&se, opt.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 2);
    CHECK(checkpoint_ok(se.h, 2) == 3);
    CHECK(zorn_host_dirty_since_parent(se.h));
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    c = commit_of(opt.p, 2);
    EXPECT(c, num(&c, "seq") == 5 && num(&c, "checkpoint.bytes") > 0 && num(&c, "tick") == 2);
    drop(&c);
    close_session(&se);

    /* (e) A dirty migration input: once its result anchor is unusable, recovery fails;
     * it never migrates the root's state (count 2) into an approximation. */
    path_t mig = new_dir("req-migration");
    open_ok(&se, mig.p, &(launch_t){.cell = "store_counter_two"});
    ticks(se.h, 3);
    CHECK(patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 0) == 2);
    CHECK(state_i64(se.h, "count") == 6);
    int64_t s = commit_seq(mig.p, 2);
    crash_session(&se);
    open_ok(&se, mig.p, &(launch_t){.restore = true});
    CHECK(state_i64(se.h, "count") == 6 && zorn_host_tick_count(se.h) == 3);
    crash_session(&se);
    size_t jlen;
    char *journal = slurp(journal_of(mig.p), &jlen);
    flip_byte(ckpt(mig.p, (uint64_t)s), -1);
    r = open_fail(mig.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, num(&r, "error.details.commit_id") == s && is_str(&r, "error.details.missing", "checkpoint"));
    EXPECT(r, num(&r, "error.details.checkpoint") == s);
    drop(&r);
    expect_journal_bytes(mig.p, journal, jlen, "a failed recovery");
    free(journal);

    /* (f) Probation steps are anchored, never replayed. */
    path_t prob = new_dir("req-probation");
    open_ok(&se, prob.p, &(launch_t){.cell = "store_counter_two", .checkpoint_every = 1});
    CHECK(patch_ok(se.h, "store_counter_plus1", IR_S2, IR_S1, 2) == 2);
    CHECK(records_where(prob.p, "checkpoint", NULL, 0) == 0);
    CHECK(state_i64(se.h, "count") == 5 && zorn_host_tick_count(se.h) == 2);
    c = commit_of(prob.p, 2);
    EXPECT(c, num(&c, "checkpoint.bytes") > 0 && num(&c, "probation_ticks") == 2 && num(&c, "tick") == 2);
    s = num(&c, "seq");
    drop(&c);
    crash_session(&se);
    open_ok(&se, prob.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == s && count(&r, "store.replayed") == 0 && num(&r, "store.tick") == 2);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 5);
    crash_session(&se);
    flip_byte(ckpt(prob.p, (uint64_t)s), -1);
    r = open_fail(prob.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, num(&r, "error.details.commit_id") == s);
    drop(&r);
}

/* store.restart-selection: another binary with the same program hash selects the
 * stored artifact; replay validates the descriptor and the recorded grants/imports. */
static void test_restart_selection(void)
{
    path_t store = new_dir("selection");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 2);
    close_session(&se);
    char stored[65], other[65];
    commit_artifact(store.p, 1, stored);
    sha_file(fx("cell_counter_repair"), other);
    CHECK(strcmp(stored, other) != 0); /* a distinct binary of program IR_C1 */

    for (int round = 0; round < 2; round++) {
        bool restore = round == 0; /* then a reinitializing restart */
        open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_repair", .restore = restore});
        const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(se.h);
        /* The stored v1 binary: no base and no migration, unlike the given repair. */
        CHECK(strcmp(d->ir_hash, IR_C1) == 0 && d->base_ir_hash == NULL && d->migrate == NULL);
        reply_t r = call(se.h, "history", NULL);
        EXPECT(r, is_str(&r, "result.entries[0].artifact_id", stored));
        drop(&r);
        CHECK(state_i64(se.h, "count") == (restore ? 2 : 0));
        close_session(&se);
        CHECK(entries(P("%s/artifacts", store.p)) == 1 && !exists(P("%s/artifacts/%s", store.p, other)));
    }

    /* Descriptor validation on replay: a commit whose recorded artifact (intact digest)
     * runs another program. */
    path_t desc = new_dir("selection-desc");
    open_ok(&se, desc.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 3);
    crash_session(&se);
    char a2[65], a3[65];
    commit_artifact(desc.p, 2, a2);
    commit_artifact(desc.p, 3, a3);
    int64_t s2 = commit_seq(desc.p, 2);
    size_t jlen;
    char *orig = slurp(journal_of(desc.p), &jlen);
    journal_replace(desc.p, s2, a2, a3);
    reply_t r = open_fail(desc.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, num(&r, "error.details.commit_id") == s2 && is_str(&r, "error.details.missing", "artifact"));
    EXPECT(r, is_str(&r, "error.details.gate", "E_BUNDLE_MISMATCH"));
    drop(&r);
    spit(journal_of(desc.p), orig, jlen);
    free(orig);
    open_ok(&se, desc.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 3);
    close_session(&se);

    /* Recorded-import validation on replay: the intermediate commit's recorded grants
     * no longer cover its import. */
    static const char *const clock[] = {"clock"};
    path_t imp = new_dir("selection-imports");
    open_ok(&se, imp.p, &(launch_t){.cell = "cell_counter_v1", .grants = clock, .grant_count = 1, .grants_set = true});
    CHECK(patch_ok(se.h, "cell_counter_clock", IR_CK, IR_C1, 0) == 2);
    crash_session(&se);
    int64_t sk = commit_seq(imp.p, 2);
    orig = slurp(journal_of(imp.p), &jlen);
    journal_replace(imp.p, sk, "\"grants\":[\"clock\"]", "\"grants\":[]");
    r = open_fail(imp.p, &(launch_t){.restore = true}, "E_CHECKPOINT_LINEAGE_BROKEN");
    EXPECT(r, num(&r, "error.details.commit_id") == sk && is_str(&r, "error.details.missing", "artifact"));
    EXPECT(r, is_str(&r, "error.details.gate", "E_CAP_NOT_GRANTED"));
    drop(&r);
    spit(journal_of(imp.p), orig, jlen);
    free(orig);
    open_ok(&se, imp.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 2);
    close_session(&se);
}

/* store.new-anchor: a store-backed on-fault restore with no usable checkpoint parks the
 * cell with its state intact and fabricates neither state nor history. */
static void test_new_anchor_park(void)
{
    for (int corrupt = 0; corrupt < 2; corrupt++) {
        path_t store = new_dir("new-anchor-park");
        session_t se;
        open_ok(&se, store.p, &(launch_t){.cell = "unit_cell", .restore_on_fault = true});
        ticks(se.h, 5);
        CHECK(checkpoint_ok(se.h, 5) == 3);
        ticks(se.h, 8);
        CHECK(state_i64(se.h, "amount") == 17);
        for (uint64_t seq = 2; seq <= 3; seq++) {
            if (corrupt) flip_byte(ckpt(store.p, seq), -1);
            else CHECK(unlink(ckpt(store.p, seq)) == 0);
        }
        char *head = head_bytes(store.p);
        size_t records = journal_count(store.p);
        ticks(se.h, 1); /* the step traps at 17; no checkpoint is usable */
        CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED);
        CHECK(state_i64(se.h, "amount") == 17 && zorn_host_tick_count(se.h) == 13);
        CHECK(journal_count(store.p) == records + 1);
        expect_original_step_fault(se.h);
        reply_t r = journal_rec(store.p, -1);
        EXPECT(r, is_str(&r, "type", "fault") && num(&r, "tick") == 13);
        drop(&r);
        CHECK(checkpoints_with_reason(store.p, "fault-restore") == 0);
        r = call(se.h, "history", NULL);
        EXPECT(r, count(&r, "result.entries") == 1);
        drop(&r);
        expect_head_bytes(store.p, head, "a parked fault");
        free(head);
        r = call(se.h, "inspect", "{\"brief\":true}");
        EXPECT(r, ok(&r) && is_str(&r, "result.status", "parked") && num(&r, "result.generation") == 1);
        drop(&r);
        close_session(&se);
    }
}

/* codec.allocate-gate (store side): a structurally valid checkpoint whose state fails
 * or traps in the invariant is never published: restart fails without touching HEAD
 * or the journal, and an on-fault restore parks instead. */
static void test_restore_invariant(void)
{
    session_t se;
    /* (a) False invariant (step_size 0 at payload offset 8) on a restart. */
    path_t store = new_dir("restore-invariant");
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 1) == 3);
    crash_session(&se);
    size_t clen, jlen;
    char *good = slurp(ckpt(store.p, 3), &clen);
    ckpt_set_i64(ckpt(store.p, 3), 8, 0);
    char *journal = slurp(journal_of(store.p), &jlen), *head = head_bytes(store.p);
    reply_t r = open_fail(store.p, &(launch_t){.restore = true}, "E_INIT_FAILED");
    EXPECT(r, is_str(&r, "error.details.fault.kind", "invariant") && num(&r, "error.details.fault.invariant_index") == 0);
    drop(&r);
    expect_journal_bytes(store.p, journal, jlen, "a recovered state violating its invariant");
    expect_head_bytes(store.p, head, "a recovered state violating its invariant");
    free(journal);
    free(head);
    spit(ckpt(store.p, 3), good, clen);
    free(good);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(state_i64(se.h, "count") == 1 && state_i64(se.h, "step_size") == 1);
    close_session(&se);

    /* (b) Trapping invariant (100 / (step_size - 1) with step_size 1) on a restart. The
     * root anchor holds step_size 2 while the invariant-trapping program commits. */
    path_t trap = new_dir("restore-invtrap");
    open_ok(&se, trap.p, &(launch_t){.cell = "cell_counter_v1"});
    crash_session(&se);
    char *root = slurp(ckpt(trap.p, 2), &clen);
    ckpt_set_i64(ckpt(trap.p, 2), 8, 2);
    open_ok(&se, trap.p, &(launch_t){.restore = true});
    CHECK(state_i64(se.h, "step_size") == 2);
    CHECK(patch_ok(se.h, "cell_counter_invtrap", IR_C6, IR_C1, 0) == 2);
    reply_t c = commit_of(trap.p, 2);
    EXPECT(c, is_null(&c, "checkpoint")); /* replayed from the root anchor */
    drop(&c);
    crash_session(&se);
    spit(ckpt(trap.p, 2), root, clen); /* the original root: step_size 1 */
    free(root);
    journal = slurp(journal_of(trap.p), &jlen);
    head = head_bytes(trap.p);
    r = open_fail(trap.p, &(launch_t){.restore = true}, "E_INIT_FAILED");
    EXPECT(r, is_str(&r, "error.details.fault.kind", "invariant") && is_str(&r, "error.details.fault.trap", "TRAP_DIV_ZERO"));
    drop(&r);
    expect_journal_bytes(trap.p, journal, jlen, "a recovered state whose invariant traps");
    expect_head_bytes(trap.p, head, "a recovered state whose invariant traps");
    free(journal);
    free(head);

    /* (c) On-fault restore from a checkpoint violating the invariant (amount 0): park. */
    path_t fr = new_dir("restore-invariant-fault");
    open_ok(&se, fr.p, &(launch_t){.cell = "unit_cell", .restore_on_fault = true});
    ticks(se.h, 5);
    CHECK(checkpoint_ok(se.h, 5) == 3);
    ticks(se.h, 8);
    ckpt_set_i64(ckpt(fr.p, 3), 0, 0);
    head = head_bytes(fr.p);
    ticks(se.h, 1);
    CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED && state_i64(se.h, "amount") == 17);
    CHECK(checkpoints_with_reason(fr.p, "fault-restore") == 0);
    r = journal_rec(fr.p, -1);
    EXPECT(r, is_str(&r, "type", "fault"));
    drop(&r);
    expect_head_bytes(fr.p, head, "a refused on-fault restore");
    free(head);
    close_session(&se);
}

/* ---- Main ------------------------------------------------------------------------- */

/* ---- Coverage gaps of DESIGN.md §7.8, part A (store.identity, store.preappend,
 *          store.torn-corrupt, store.uncertain, store.after-sync) ---------------------- */

/* A copy of a pooled path that outlives the P() rotation. */
static path_t keep_path(const char *p)
{
    path_t k;
    int n = snprintf(k.p, sizeof(k.p), "%s", p);
    CHECK(n > 0 && (size_t)n < sizeof(k.p));
    return k;
}

static bool same_bytes(const char *path, const char *data, size_t len)
{
    size_t n;
    char *b = slurp(path, &n);
    bool same = n == len && memcmp(b, data, len) == 0;
    free(b);
    return same;
}

static void copy_path(const char *from, const char *to)
{
    size_t n;
    char *b = slurp(from, &n);
    spit(to, b, n);
    free(b);
}

static bool has_warning(const reply_t *r, const char *kind)
{
    const zorn_json_value_t *w = at(r, "store.warnings");
    for (const zorn_json_value_t *c = zorn_json_first(w); c; c = zorn_json_next(w, c)) {
        const char *k = zorn_json_get_string(&r->doc, jpath(&r->doc, c, "kind"), NULL);
        if (k && strcmp(k, kind) == 0) return true;
    }
    return false;
}

static size_t granted_count(zorn_host_t *h, const char *want)
{
    reply_t r = call(h, "inspect", NULL);
    expect_ok(&r);
    size_t n = count(&r, "result.caps.granted");
    if (want) EXPECT(r, n == 1 && is_str(&r, "result.caps.granted[0]", want));
    drop(&r);
    return n;
}

static void expect_clock_and_log(const reply_t *r, const char *path)
{
    const char *a = P("%s[0]", path), *b = P("%s[1]", path);
    EXPECT(*r, count(r, path) == 2 && ((is_str(r, a, "clock") && is_str(r, b, "log")) ||
                                       (is_str(r, a, "log") && is_str(r, b, "clock"))));
}

static void test_committed_patch_grants(void)
{
    path_t store = new_dir("patch-grants");
    session_t se;
    const char *const grants[] = {"log"};
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1", .grants = grants, .grant_count = 1, .grants_set = true});
    granted_count(se.h, "log");
    reply_t r = call(se.h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                     "\"grant\":[\"clock\"],\"probation_ticks\":0}", fx("cell_counter_clock"), IR_CK, IR_C1);
    expect_ok(&r);
    drop(&r);
    r = commit_of(store.p, 2);
    expect_clock_and_log(&r, "grants");
    drop(&r);
    close_session(&se);
    for (int restore = 1; restore >= 0; restore--) {
        open_ok(&se, store.p, &(launch_t){.restore = restore != 0});
        r = call(se.h, "inspect", NULL);
        EXPECT(r, ok(&r) && is_str(&r, "result.ir_hash", IR_CK));
        expect_clock_and_log(&r, "result.caps.granted");
        drop(&r);
        close_session(&se);
    }
}

static void test_replay_oom(void)
{
    path_t store = new_dir("replay-oom");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_flock_empty"});
    CHECK(patch_ok(se.h, "cell_flock_v2", IR_F2, IR_F1, 0) == 2);
    reply_t c = commit_of(store.p, 2);
    EXPECT(c, flag(&c, "migrated") && is_null(&c, "checkpoint"));
    int64_t commit = num(&c, "seq");
    drop(&c);
    crash_session(&se);

    size_t journal_len, anchor_len;
    char *journal = slurp(journal_of(store.p), &journal_len);
    char *anchor = slurp(ckpt(store.p, 2), &anchor_len);
    /* With no arena buffers, 56 bytes fit the anchor but not the 64-byte migration root. */
    reply_t r = open_fail(store.p, &(launch_t){.restore = true, .mem_limit = 56}, "E_OOM");
    EXPECT(r, num(&r, "error.details.commit_id") == commit);
    drop(&r);
    expect_journal_bytes(store.p, journal, journal_len, "replay allocation failure");
    CHECK(same_bytes(ckpt(store.p, 2), anchor, anchor_len));
    expect_head(store.p, commit);
    free(anchor);
    free(journal);

    open_ok(&se, store.p, &(launch_t){.restore = true, .mem_limit = 64});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.replayed[0]") == commit);
    drop(&r);
    CHECK(zorn_host_generation(se.h) == 2 && state_i64(se.h, "total") == 0);
    close_session(&se);
}

/* store.identity: (a) a damaged referenced object is neither replaced nor accepted;
 * an unreferenced leftover is replaced by a correct copy. (b) Two P -> P repairs under
 * one program hash are distinct artifacts. */
static void test_store_identity(void)
{
    /* (a.1) The referenced root artifact is damaged before a code rollback would reuse it. */
    path_t store = new_dir("identity");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    char a1[65];
    commit_artifact(store.p, 1, a1);
    static const char *const damaged[] = {"cell.so", "manifest.json"};
    for (size_t i = 0; i < sizeof(damaged) / sizeof(damaged[0]); i++) {
        path_t f = keep_path(P("%s/artifacts/%s/%s", store.p, a1, damaged[i]));
        flip_byte(f.p, 10);
        size_t n;
        char *before = slurp(f.p, &n);
        size_t commits = records_where(store.p, "commit", NULL, 0);
        reply_t r = rollback(se.h, 1, "code", 0);
        if (ok(&r) || !is_str(&r, "error.code", "E_STORE_CORRUPT"))
            FAIL("identity.referenced(%s): damaged artifact accepted: %s", damaged[i], r.text);
        drop(&r);
        CHECK(zorn_host_generation(se.h) == 2 && state_i64(se.h, "count") == 0);
        if (!same_bytes(f.p, before, n)) FAIL("identity.referenced(%s): the stored object was rewritten", damaged[i]);
        CHECK(records_where(store.p, "commit", NULL, 0) == commits);
        CHECK(entries(P("%s/artifacts", store.p)) == 2 && !has_temporaries(P("%s/artifacts", store.p)));
        free(before);
        flip_byte(f.p, 10); /* undo */
    }
    /* Intact again: the rollback reuses the same object. */
    uint64_t g = rollback_ok(se.h, 1, "code", 0);
    char ag[65];
    commit_artifact(store.p, g, ag);
    CHECK(strcmp(ag, a1) == 0 && entries(P("%s/artifacts", store.p)) == 2);
    close_session(&se);

    /* (a.2) An unreferenced leftover under the digest of the next artifact is replaced. */
    path_t s2 = new_dir("identity-leftover");
    open_ok(&se, s2.p, &(launch_t){.cell = "cell_counter_v1"});
    char id2[65];
    sha_file(fx("cell_counter_v2"), id2);
    path_t left = keep_path(P("%s/artifacts/%s", s2.p, id2));
    CHECK(mkdir(left.p, 0700) == 0);
    spit(P("%s/cell.so", left.p), "not an elf", 10);
    spit(P("%s/stray", left.p), "x", 1);
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    char got[65], stored[65];
    commit_artifact(s2.p, 2, got);
    sha_file(P("%s/cell.so", left.p), stored);
    if (strcmp(got, id2) != 0 || strcmp(stored, id2) != 0) FAIL("identity.leftover: not replaced by a correct copy");
    CHECK(!exists(P("%s/stray", left.p)) && entries(left.p) == 4);
    close_session(&se);
    open_ok(&se, s2.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 2);
    close_session(&se);

    /* (b) Two distinct P -> P repairs (same ir_hash and base_ir_hash, different bytes),
     * then the first repair again: three commits, two repair artifacts, one reused. */
    path_t s3 = new_dir("identity-repairs");
    open_ok(&se, s3.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_repair", IR_C1, IR_C1, 0) == 2);
    CHECK(patch_ok(se.h, "store_counter_repair_x2", IR_C1, IR_C1, 0) == 3);
    CHECK(patch_ok(se.h, "cell_counter_repair", IR_C1, IR_C1, 0) == 4);
    CHECK(state_i64(se.h, "count") == 300);
    char r1[65], r2[65], r3[65], r4[65], want2[65], want3[65];
    commit_artifact(s3.p, 1, r1);
    commit_artifact(s3.p, 2, r2);
    commit_artifact(s3.p, 3, r3);
    commit_artifact(s3.p, 4, r4);
    sha_file(fx("cell_counter_repair"), want2);
    sha_file(fx("store_counter_repair_x2"), want3);
    if (strcmp(r2, r3) == 0) FAIL("identity.repairs: two P -> P repairs share an artifact id");
    CHECK(strcmp(r2, want2) == 0 && strcmp(r3, want3) == 0 && strcmp(r1, r2) != 0 && strcmp(r1, r3) != 0);
    CHECK(strcmp(r4, r2) == 0 && entries(P("%s/artifacts", s3.p)) == 3);
    for (uint64_t gen = 2; gen <= 4; gen++) {
        reply_t c = commit_of(s3.p, gen);
        EXPECT(c, is_str(&c, "ir_hash", IR_C1) && is_str(&c, "base_ir_hash", IR_C1) && flag(&c, "migrated"));
        EXPECT(c, num(&c, "parent") == commit_seq(s3.p, gen - 1));
        drop(&c);
    }
    crash_session(&se);
    open_ok(&se, s3.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, count(&r, "store.replayed") == 3 && num(&r, "store.checkpoint.seq") == 2);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 300 && zorn_host_generation(se.h) == 4);
    r = call(se.h, "history", NULL);
    EXPECT(r, is_str(&r, "result.entries[1].artifact_id", r2) && is_str(&r, "result.entries[2].artifact_id", r3));
    EXPECT(r, is_str(&r, "result.entries[3].artifact_id", r2));
    EXPECT(r, num(&r, "result.entries[1].commit_id") != num(&r, "result.entries[3].commit_id"));
    drop(&r);
    close_session(&se);
}

/* Store-only opens with a hook installed before any directory exists. */
typedef struct dirsyncs {
    unsigned mkdir, subdir, entry;
} dirsyncs_t;

static int dirsync_hook(void *user, const char *point)
{
    dirsyncs_t *c = user;
    if (strcmp(point, "store.mkdir.dirsync") == 0) c->mkdir++;
    if (strcmp(point, "store.subdir.dirsync") == 0) c->subdir++;
    if (strcmp(point, "store.entry.dirsync") == 0) c->entry++;
    return hook(NULL, point);
}

static bool open_store_only(const char *store, dirsyncs_t *c, const char **code)
{
    path_t gen = new_dir("gen");
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.gen_dir = gen.p;
    cfg.so_path = fx("cell_counter_v1");
    zorn_store_options_t o = {.dir = store, .fault_fn = dirsync_hook, .fault_user = c};
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_store_t *s = zorn_store_open(&o, &cfg, &err);
    static char last[64];
    snprintf(last, sizeof(last), "%s", s ? "" : err.code ? err.code : "?");
    if (code) *code = last;
    zorn_store_close(s);
    CHECK(rmdir(gen.p) == 0);
    return s != NULL;
}

/* The directories whose entries a store at dir may have left unsynced: the store
 * itself, then the parent of dir and of each ancestor this user owns. */
static unsigned owned_chain(const char *dir)
{
    path_t p;
    snprintf(p.p, sizeof(p.p), "%s", dir);
    unsigned n = 1;
    struct stat st;
    while (p.p[1] && lstat(p.p, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == geteuid()) {
        char *slash = strrchr(p.p, '/');
        if (slash == p.p) slash[1] = '\0';
        else *slash = '\0';
        n++;
    }
    return n;
}

/* store.preappend: (a) staged but unreferenced objects are ignored; (b) the sync of a
 * newly created directory entry fails the open and a retry syncs it; (c) a known
 * pre-append failure leaves the live state and grants untouched. */
static void test_store_preappend(void)
{
    /* (a) An orphan checkpoint (its record lost) and a later vetoed commit's artifact. */
    path_t store = new_dir("preappend");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 1);
    CHECK(checkpoint_ok(se.h, 1) == 3);
    crash_session(&se);
    drop_last_line(store.p); /* 3.zornstate is complete, synced and unreferenced */
    copy_path(ckpt(store.p, 3), ckpt(store.p, 50));
    open_ok(&se, store.p, &(launch_t){.restore = true});
    reply_t r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.tick") == 0 && num(&r, "store.gen") == 1);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 0);
    disarm();
    arm("journal.append", ZORN_STORE_FAIL, 1); /* the reservation proceeds; the commit fails */
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 1);
    expect_error(&r, "E_STORE_WRITE");
    drop(&r);
    CHECK(!armed_left());
    char id2[65];
    sha_file(fx("cell_counter_v2"), id2);
    path_t art2 = keep_path(P("%s/artifacts/%s", store.p, id2));
    if (!exists(art2.p)) FAIL("preappend.unreferenced: the vetoed commit's artifact was not staged");
    CHECK(records_where(store.p, "commit", NULL, 0) == 1);
    crash_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && num(&r, "store.gen") == 1 && num(&r, "store.commit_id") == 2);
    drop(&r);
    expect_head(store.p, 2);
    CHECK(state_i64(se.h, "count") == 0 && zorn_host_generation(se.h) == 1);
    /* The unreferenced artifact is verified, then reused; numbering skips the reservation. */
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 3);
    char got[65];
    commit_artifact(store.p, 3, got);
    CHECK(strcmp(got, id2) == 0);
    close_session(&se);

    /* (b.1) store.mkdir.dirsync: the parent of each created store directory. */
    for (int mode = ZORN_STORE_FAIL; mode <= ZORN_STORE_FAIL_AFTER; mode++) {
        for (unsigned skip = 0; skip < 3; skip++) {
            path_t root = new_dir("preappend-mkdir");
            path_t dir = keep_path(P("%s/a/b/store", root.p));
            static const char *const level[] = {"a", "a/b", "a/b/store"};
            disarm();
            arm("store.mkdir.dirsync", mode, skip);
            dirsyncs_t c = {0};
            const char *code;
            if (open_store_only(dir.p, &c, &code) || strcmp(code, "E_STORE_WRITE") != 0)
                FAIL("preappend.mkdir(mode %d, skip %u): open did not fail with E_STORE_WRITE (%s)", mode, skip, code);
            CHECK(!armed_left() && c.mkdir == skip + 1 && c.subdir == 0);
            CHECK(!exists(P("%s/%s", root.p, level[skip])));
            disarm();
            c = (dirsyncs_t){0};
            if (!open_store_only(dir.p, &c, &code)) FAIL("preappend.mkdir retry failed: %s", code);
            /* The retry recreates and syncs the directory whose parent sync failed. */
            if (c.mkdir != 3 - skip || c.subdir != 2)
                FAIL("preappend.mkdir(mode %d, skip %u) retry synced %u/%u", mode, skip, c.mkdir, c.subdir);
            open_ok(&se, dir.p, &(launch_t){.cell = "cell_counter_v1"});
            CHECK(zorn_host_generation(se.h) == 1 && records_where(dir.p, "commit", NULL, 0) == 1);
            close_session(&se);
        }
    }
    /* (b.2) store.subdir.dirsync: artifacts/ then checkpoints/ in an existing store. */
    for (int mode = ZORN_STORE_FAIL; mode <= ZORN_STORE_FAIL_AFTER; mode++) {
        for (unsigned skip = 0; skip < 2; skip++) {
            path_t dir = new_dir("preappend-subdir");
            disarm();
            arm("store.subdir.dirsync", mode, skip);
            dirsyncs_t c = {0};
            const char *code;
            if (open_store_only(dir.p, &c, &code) || strcmp(code, "E_STORE_WRITE") != 0)
                FAIL("preappend.subdir(mode %d, skip %u): open did not fail with E_STORE_WRITE (%s)", mode, skip,
                     code);
            CHECK(!armed_left() && c.mkdir == 0 && c.subdir == skip + 1);
            CHECK(exists(P("%s/artifacts", dir.p)) == (skip == 1) && !exists(P("%s/checkpoints", dir.p)));
            CHECK(!exists(journal_of(dir.p)));
            disarm();
            c = (dirsyncs_t){0};
            if (!open_store_only(dir.p, &c, &code)) FAIL("preappend.subdir retry failed: %s", code);
            if (c.subdir != 2 - skip || c.mkdir != 0)
                FAIL("preappend.subdir(mode %d, skip %u) retry synced %u/%u", mode, skip, c.mkdir, c.subdir);
            open_ok(&se, dir.p, &(launch_t){.cell = "cell_counter_v1"});
            CHECK(zorn_host_generation(se.h) == 1);
            close_session(&se);
        }
    }
    /* (b.3) store.entry.dirsync: the leftovers of an open killed after creating an entry
     * but before syncing its parent (EEXIST on the retry) are synced before the root
     * commit: the store (artifacts/, checkpoints/, the journal), then the parent of the
     * store and of every owned ancestor, here at least b, a, the test root and its
     * parent. Once a commit exists, an open syncs nothing more. */
    for (unsigned stage = 0; stage < 4; stage++) {
        path_t root = new_dir("preappend-entry");
        path_t dir = keep_path(P("%s/a/b/store", root.p));
        CHECK(mkdir(P("%s/a", root.p), 0700) == 0);
        if (stage >= 1) CHECK(mkdir(P("%s/a/b", root.p), 0700) == 0 && mkdir(dir.p, 0700) == 0);
        if (stage >= 2)
            CHECK(mkdir(P("%s/artifacts", dir.p), 0700) == 0 && mkdir(P("%s/checkpoints", dir.p), 0700) == 0);
        if (stage >= 3) {
            int fd = open(journal_of(dir.p), O_WRONLY | O_CREAT | O_EXCL, 0600);
            CHECK(fd >= 0 && close(fd) == 0);
        }
        unsigned want = 3 + owned_chain(root.p); /* the store, b, a, then from the test root */
        CHECK(want >= 5 && (stage == 0 || want == owned_chain(dir.p)));
        const char *code;
        dirsyncs_t c;
        /* A failing barrier sync fails the open before anything is journaled; the
         * retry syncs the whole chain again. */
        for (int mode = ZORN_STORE_FAIL; stage == 3 && mode <= ZORN_STORE_FAIL_AFTER; mode++) {
            for (unsigned skip = 0; skip < want; skip++) {
                disarm();
                arm("store.entry.dirsync", mode, skip);
                c = (dirsyncs_t){0};
                if (open_store_only(dir.p, &c, &code) || strcmp(code, "E_STORE_WRITE") != 0)
                    FAIL("preappend.entry(mode %d, skip %u): open did not fail with E_STORE_WRITE (%s)", mode, skip,
                         code);
                CHECK(!armed_left() && c.entry == skip + 1 && c.mkdir == 0 && c.subdir == 0);
                CHECK(size_of(journal_of(dir.p)) == 0);
            }
        }
        disarm();
        c = (dirsyncs_t){0};
        if (!open_store_only(dir.p, &c, &code)) FAIL("preappend.entry(stage %u) failed: %s", stage, code);
        if (c.entry != want || c.mkdir != (stage == 0 ? 2 : 0) || c.subdir != (stage < 2 ? 2 : 0))
            FAIL("preappend.entry(stage %u) synced %u/%u/%u, want %u entries", stage, c.mkdir, c.subdir, c.entry,
                 want);
        open_ok(&se, dir.p, &(launch_t){.cell = "cell_counter_v1"});
        CHECK(zorn_host_generation(se.h) == 1 && records_where(dir.p, "commit", NULL, 0) == 1);
        close_session(&se);
        c = (dirsyncs_t){0};
        if (!open_store_only(dir.p, &c, &code)) FAIL("preappend.entry(stage %u) reopen failed: %s", stage, code);
        CHECK(c.entry == 0 && c.mkdir == 0 && c.subdir == 0);
    }

    /* (c) Live state and grants after known pre-append failures of a widening patch. */
    static const char *const log_grant[] = {"log"};
    static const char *const two[] = {"log", "clock"};
    static const struct {
        const char *point;
        int mode;
        unsigned skip;
    } known[] = {
        {"artifact.write", ZORN_STORE_FAIL, 0},       {"artifacts.dirsync", ZORN_STORE_FAIL_AFTER, 0},
        {"checkpoint.sync", ZORN_STORE_FAIL, 0},      {"checkpoint.rename", ZORN_STORE_FAIL_AFTER, 0},
        {"checkpoint.dirsync", ZORN_STORE_FAIL, 0},   {"journal.append", ZORN_STORE_FAIL, 1},
        {"journal.torn", ZORN_STORE_FAIL, 1},
    };
    path_t s4 = new_dir("preappend-live");
    open_ok(&se, s4.p, &(launch_t){.cell = "cell_counter_v1", .grants = log_grant, .grant_count = 1, .grants_set = true});
    ticks(se.h, 3);
    char *before = state_text(se.h);
    CHECK(granted_count(se.h, "log") == 1);
    for (size_t i = 0; i < sizeof(known) / sizeof(known[0]); i++) {
        disarm();
        arm(known[i].point, known[i].mode, known[i].skip);
        r = call(se.h, "patch",
                 "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\",\"grant\":[\"clock\"],"
                 "\"probation_ticks\":1}",
                 fx("cell_counter_clock"), IR_CK, IR_C1);
        if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE"))
            FAIL("preappend.live(%s): not vetoed: %s", known[i].point, r.text);
        drop(&r);
        CHECK(!armed_left());
        char *now = state_text(se.h);
        if (strcmp(now, before) != 0) FAIL("preappend.live(%s): live state changed:\n%s\n%s", known[i].point, before, now);
        free(now);
        CHECK(zorn_host_generation(se.h) == 1 && zorn_host_status(se.h) == ZORN_HOST_RUNNING);
        if (granted_count(se.h, NULL) != 1) FAIL("preappend.live(%s): grants changed", known[i].point);
        granted_count(se.h, "log");
    }
    disarm();
    crash_session(&se);
    /* The stored grants are the committed ones: widening at launch is a mismatch. */
    r = open_fail(s4.p, &(launch_t){.restore = true, .grants = two, .grant_count = 2, .grants_set = true},
                  "E_STORE_MISMATCH");
    drop(&r);
    open_ok(&se, s4.p, &(launch_t){.restore = true});
    CHECK(granted_count(se.h, "log") == 1 && zorn_host_generation(se.h) == 1);
    close_session(&se);
    free(before);
}

/* store.torn-corrupt: (a) a last line cut at every offset; (b) duplicate seq;
 * (c) checkpoint files that no record names. */
static void test_store_torn_corrupt(void)
{
    path_t store = new_dir("torn");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    crash_session(&se); /* reserve 1, commit 2, reserve 3, commit 4 */
    const char *journal = journal_of(store.p);
    path_t jp = keep_path(journal);
    size_t len;
    char *orig = slurp(jp.p, &len);
    CHECK(journal_count(store.p) == 4 && len > 0 && orig[len - 1] == '\n');
    size_t prefix = len - 1;
    while (prefix > 0 && orig[prefix - 1] != '\n') prefix--;

    /* (a) Cut the commit line after k of its bytes, k = 0 .. its length without the newline. */
    for (size_t k = 0; prefix + k < len; k++) {
        spit(jp.p, orig, prefix + k);
        open_ok(&se, store.p, &(launch_t){.restore = true});
        reply_t r = report(&se);
        if (num(&r, "store.gen") != 1 || has_warning(&r, "torn_tail") != (k > 0))
            FAIL("torn.offset %zu: %s", k, r.text);
        drop(&r);
        /* Trimmed under the lock before the next append, which then lands cleanly. */
        if (size_of(jp.p) != (long long)prefix) FAIL("torn.offset %zu: tail not trimmed", k);
        ticks(se.h, 1);
        CHECK(checkpoint_ok(se.h, 1) == 4);
        crash_session(&se);
        CHECK(journal_count(store.p) == 4);
        size_t n;
        char *now = slurp(jp.p, &n);
        CHECK(n > prefix && memcmp(now, orig, prefix) == 0 && now[n - 1] == '\n');
        free(now);
        reply_t last = journal_rec(store.p, -1);
        EXPECT(last, is_str(&last, "type", "checkpoint") && num(&last, "seq") == 4 && num(&last, "commit") == 2);
        drop(&last);
    }

    /* (b) A duplicate seq is corruption, never a torn tail: the journal is left as it was. */
    size_t line2 = 0; /* offset of the second line */
    while (orig[line2] != '\n') line2++;
    line2++;
    size_t line3 = line2;
    while (orig[line3] != '\n') line3++;
    line3++;
    char *dup = malloc(2 * len);
    CHECK(dup);
    /* b.1: the last record repeated verbatim */
    memcpy(dup, orig, len);
    memcpy(dup + len, orig + prefix, len - prefix);
    size_t dlen = len + (len - prefix);
    spit(jp.p, dup, dlen);
    reply_t r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
    EXPECT(r, num(&r, "error.details.line") == 5 && num(&r, "error.details.offset") == (int64_t)len);
    drop(&r);
    if (!same_bytes(jp.p, dup, dlen)) FAIL("torn.duplicate_last: the journal was modified");
    /* b.2: the second record repeated in the middle */
    memcpy(dup, orig, line3);
    memcpy(dup + line3, orig + line2, line3 - line2);
    memcpy(dup + line3 + (line3 - line2), orig + line3, len - line3);
    dlen = len + (line3 - line2);
    spit(jp.p, dup, dlen);
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_STORE_CORRUPT");
    EXPECT(r, num(&r, "error.details.line") == 3 && num(&r, "error.details.offset") == (int64_t)line3);
    drop(&r);
    if (!same_bytes(jp.p, dup, dlen)) FAIL("torn.duplicate_middle: the journal was modified");
    /* b.3: the same duplicate without its newline is only a torn tail */
    memcpy(dup, orig, len);
    memcpy(dup + len, orig + prefix, len - prefix - 1);
    spit(jp.p, dup, len + (len - prefix - 1));
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, is_str(&r, "store.warnings[0].kind", "torn_tail") && num(&r, "store.gen") == 2);
    drop(&r);
    CHECK(size_of(jp.p) == (long long)len);
    crash_session(&se);
    free(dup);

    /* (c) Files no record names: the orphan 4.zornstate left by (a) shares the seq of the
     * commit without a checkpoint; plus a copy of a valid file and garbage. */
    spit(jp.p, orig, len);
    CHECK(exists(ckpt(store.p, 4)));
    copy_path(ckpt(store.p, 2), ckpt(store.p, 900));
    spit(ckpt(store.p, 901), "garbage", 7);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    r = report(&se);
    EXPECT(r, num(&r, "store.checkpoint.seq") == 2 && count(&r, "store.replayed") == 1 &&
                  num(&r, "store.replayed[0]") == 4);
    EXPECT(r, count(&r, "store.warnings") == 0 && num(&r, "store.gen") == 2 && num(&r, "store.tick") == 0);
    drop(&r);
    CHECK(state_i64(se.h, "count") == 0);
    close_session(&se);
    free(orig);
}

/* store.uncertain: an uncertain append of a record that is not a commit. */
typedef enum { EV_EXEC, EV_FAULT, EV_CHECKPOINT, EV_SHUTDOWN, EV_ATTEMPT } event_kind_t;

static void uncertain_event(event_kind_t kind, const char *point, int mode, bool survives)
{
    static const char *const names[] = {"exec", "fault", "checkpoint", "checkpoint", "attempt"};
    path_t store = new_dir("uncertain-event");
    session_t se;
    bool unit = kind == EV_EXEC;
    const char *cell = kind == EV_EXEC ? "unit_cell_next" : kind == EV_FAULT ? "unit_cell" : "cell_counter_v1";
    open_ok(&se, store.p, &(launch_t){.cell = cell, .unit = unit});
    disarm();
    reply_t r;
    if (kind == EV_EXEC) {
        ticks(se.h, 4);
        arm(point, mode, 0);
        r = exec_unit(se.h, "unit_exec");
        /* The exec ran; its record is uncertain: no success and no rollback reply. */
        if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE") || !flag(&r, "error.details.indeterminate") ||
            at(&r, "error.details.restored") != NULL)
            FAIL("uncertain.exec(%s, %d): %s", point, mode, r.text);
        drop(&r);
    } else if (kind == EV_FAULT) {
        ticks(se.h, 13);
        arm(point, mode, 0);
        ticks(se.h, 1);
        CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED);
    } else if (kind == EV_ATTEMPT) {
        arm(point, mode, 0);
        r = patch(se.h, "cell_counter_v3", IR_C3, IR_C2, 0); /* stale base, no reservation */
        EXPECT(r, !ok(&r));
        drop(&r);
    } else {
        ticks(se.h, 3);
        arm(point, mode, 0);
        r = call(se.h, kind == EV_SHUTDOWN ? "shutdown" : "checkpoint", NULL);
        if (ok(&r) || !is_str(&r, "error.code", "E_STORE_WRITE") || !flag(&r, "error.details.indeterminate"))
            FAIL("uncertain.%s(%s, %d): %s", names[kind], point, mode, r.text);
        drop(&r);
        CHECK(exists(ckpt(store.p, 3)));
    }
    if (armed_left()) FAIL("uncertain.%s(%s, %d): point not reached", names[kind], point, mode);
    /* The writer and the service stop (DESIGN.md §7.8): no further request or tick. */
    int status = -1;
    if (!zorn_host_should_exit(se.h, &status) || status != ZORN_HOST_EXIT_FAULT)
        FAIL("uncertain.%s(%s, %d): the service did not stop", names[kind], point, mode);
    uint64_t stopped_at = zorn_host_tick_count(se.h);
    r = call(se.h, "checkpoint", NULL);
    if (!is_str(&r, "error.code", "E_SHUTTING_DOWN"))
        FAIL("uncertain.%s(%s, %d): still serving: %s", names[kind], point, mode, r.text);
    drop(&r);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    ticks(se.h, 2);
    CHECK(zorn_host_tick_count(se.h) == stopped_at && zorn_host_generation(se.h) == 1);
    close_session(&se); /* the stopped service writes no shutdown checkpoint */
    CHECK(journal_count(store.p) == 3);
    reply_t last = journal_rec(store.p, -1);
    EXPECT(last, is_str(&last, "type", names[kind]) && num(&last, "seq") == 3);
    drop(&last);
    if (!survives && kind == EV_ATTEMPT) {
        const char *journal = journal_of(store.p);
        CHECK(truncate(journal, size_of(journal) - 1) == 0); /* torn: no final newline */
    } else if (!survives) drop_last_line(store.p);

    /* Reopen: the record exists iff its complete line survived. */
    open_ok(&se, store.p, &(launch_t){.restore = true, .unit = unit});
    r = report(&se);
    if (kind == EV_ATTEMPT) EXPECT(r, has_warning(&r, "torn_tail") == !survives);
    if (kind == EV_EXEC) {
        EXPECT(r, count(&r, "store.skipped_exec") == (survives ? 1u : 0u) && num(&r, "store.checkpoint.seq") == 2);
    } else if (kind == EV_CHECKPOINT || kind == EV_SHUTDOWN) {
        EXPECT(r, num(&r, "store.checkpoint.seq") == (survives ? 3 : 2) && num(&r, "store.tick") == (survives ? 3 : 0));
        EXPECT(r, count(&r, "store.warnings") == 0);
    }
    drop(&r);
    if (kind == EV_CHECKPOINT || kind == EV_SHUTDOWN) CHECK(state_i64(se.h, "count") == (survives ? 3 : 0));
    if (kind == EV_EXEC || kind == EV_ATTEMPT) {
        r = call(se.h, "history", NULL);
        EXPECT(r, count(&r, "result.entries") == (survives ? 2u : 1u));
        drop(&r);
    }
    CHECK(records_where(store.p, names[kind], NULL, 0) == (survives ? 1u : 0u));
    /* The writer works again and numbers above every surviving record. */
    uint64_t tick = zorn_host_tick_count(se.h);
    CHECK(checkpoint_ok(se.h, tick) == (survives ? 4u : 3u));
    close_session(&se);
}

static void test_shutdown_veto(void)
{
    path_t store = new_dir("shutdown-veto");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 3);
    const char *points[] = {"checkpoint.write", "journal.append"};
    for (size_t i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
        arm(points[i], ZORN_STORE_FAIL, 0);
        reply_t r = call(se.h, "shutdown", NULL);
        expect_error(&r, "E_STORE_WRITE");
        EXPECT(r, !at(&r, "error.details.indeterminate"));
        drop(&r);
        CHECK(zorn_host_status(se.h) == ZORN_HOST_PAUSED && !zorn_host_should_exit(se.h, NULL));
        ticks(se.h, 1);
        CHECK(state_i64(se.h, "count") == 3 && journal_count(store.p) == 2);
    }
    reply_t r = call(se.h, "shutdown", NULL);
    EXPECT(r, ok(&r));
    drop(&r);
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(state_i64(se.h, "count") == 3 && zorn_host_tick_count(se.h) == 3);
    close_session(&se);
}

static void test_store_uncertain(void)
{
    for (event_kind_t kind = EV_EXEC; kind <= EV_ATTEMPT; kind++) {
        uncertain_event(kind, "journal.append", ZORN_STORE_FAIL_AFTER, true);
        uncertain_event(kind, "journal.append", ZORN_STORE_FAIL_AFTER, false);
        uncertain_event(kind, "journal.sync", ZORN_STORE_FAIL, true);
        uncertain_event(kind, "journal.sync", ZORN_STORE_FAIL_AFTER, true);
        uncertain_event(kind, "journal.sync", ZORN_STORE_FAIL_AFTER, false);
    }
}

/* store.after-sync: HEAD failures after the journal sync, and a missing or stale HEAD. */
static void test_store_after_sync(void)
{
    static const char *const points[] = {"head.write", "head.sync", "head.dirsync"};
    for (size_t i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
        for (int mode = ZORN_STORE_FAIL; mode <= ZORN_STORE_FAIL_AFTER; mode++) {
            path_t store = new_dir("after-sync");
            session_t se;
            open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
            disarm();
            arm(points[i], mode, 0);
            reply_t r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
            if (!ok(&r)) FAIL("after_sync(%s, %d): the commit did not stand: %s", points[i], mode, r.text);
            drop(&r);
            CHECK(!armed_left() && zorn_host_generation(se.h) == 2);
            CHECK(records_where(store.p, "commit", "gen", 2) == 1 && !exists(P("%s/HEAD.tmp", store.p)));
            bool renamed = strcmp(points[i], "head.dirsync") == 0;
            expect_head(store.p, renamed ? 4 : 2);
            crash_session(&se);
            open_ok(&se, store.p, &(launch_t){.restore = true});
            r = report(&se);
            EXPECT(r, num(&r, "store.gen") == 2 && num(&r, "store.commit_id") == 4);
            EXPECT(r, count(&r, "store.warnings") == (renamed ? 0u : 1u));
            if (!renamed) EXPECT(r, is_str(&r, "store.warnings[0].kind", "head_rebuilt"));
            drop(&r);
            expect_head(store.p, 4);
            CHECK(zorn_host_generation(se.h) == 2 && records_where(store.p, "commit", "gen", 2) == 1);
            CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 3); /* the writer was never stopped */
            close_session(&se);
        }
    }

    /* Missing, stale (an older commit) and unknown HEAD are rebuilt from the journal. */
    path_t store = new_dir("after-sync-head");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    CHECK(patch_ok(se.h, "cell_counter_v3", IR_C3, IR_C2, 0) == 3);
    crash_session(&se);
    expect_head(store.p, 6);
    static const char *const heads[] = {NULL, "2\n", "4\n", "5\n", "99\n"};
    for (size_t i = 0; i < sizeof(heads) / sizeof(heads[0]); i++) {
        if (heads[i]) spit(P("%s/HEAD", store.p), heads[i], strlen(heads[i]));
        else CHECK(unlink(P("%s/HEAD", store.p)) == 0);
        open_ok(&se, store.p, &(launch_t){.restore = true});
        reply_t r = report(&se);
        if (count(&r, "store.warnings") != 1 || !is_str(&r, "store.warnings[0].kind", "head_rebuilt"))
            FAIL("after_sync.head(%s): %s", heads[i] ? heads[i] : "missing", r.text);
        EXPECT(r, num(&r, "store.commit_id") == 6 && num(&r, "store.gen") == 3);
        drop(&r);
        CHECK(zorn_host_generation(se.h) == 3);
        crash_session(&se);
        expect_head(store.p, 6);
    }
}

/* Appends entries the store does not journal until the history holds exactly n. */
static void fill_history(zorn_host_t *h, size_t n)
{
    size_t have;
    (void)zorn_host_history(h, &have);
    CHECK(have <= n);
    for (; have < n; have++) {
        zorn_host_history_entry_t e = {.kind = "filler", .status = "noted"};
        e.fault.invariant_index = -1;
        CHECK(zorn_host_history_append(h, &e) != 0);
    }
}

/* history.reserve (§7.3, §7.6): a commit's history entry is reserved before the store
 * sees it; a failure leaves the store, state and generation untouched. */
static void test_history_reserve(void)
{
    const size_t slot = sizeof(zorn_host_history_entry_t);
    path_t store = new_dir("history-reserve");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    ticks(se.h, 2);
    for (int note = 0; note < 2; note++) {
        if (!note) fill_history(se.h, 32); /* the next entry needs a new history slot */
        size_t before_records = journal_count(store.p);
        char *before = state_text(se.h);
        if (note) fail_strdup_text = "reserve-note";
        else fail_realloc_size = 64 * slot;
        reply_t r = call(se.h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                         "\"probation_ticks\":0,\"note\":\"reserve-note\"}", fx("cell_counter_v2"), IR_C2, IR_C1);
        expect_error(&r, "E_OOM");
        EXPECT(r, !flag(&r, "error.details.rolled_back"));
        drop(&r);
        CHECK(fail_realloc_size == 0 && fail_strdup_text == NULL);
        /* Only the rejected attempt is journaled: no reservation, no commit, HEAD unchanged. */
        CHECK(journal_count(store.p) == before_records + 1);
        r = journal_rec(store.p, -1);
        EXPECT(r, is_str(&r, "type", "attempt") && is_str(&r, "status", "rejected") &&
                      is_str(&r, "error", "E_OOM"));
        drop(&r);
        CHECK(records_where(store.p, "reserve", "gen", 2) == 0 && records_where(store.p, "commit", "gen", 2) == 0);
        expect_head(store.p, 2);
        char *now = state_text(se.h);
        CHECK(strcmp(before, now) == 0);
        free(now);
        free(before);
        CHECK(zorn_host_generation(se.h) == 1 && zorn_host_status(se.h) == ZORN_HOST_RUNNING);
    }
    /* The refusal consumed no generation; the commit is journaled and survives restart. */
    CHECK(patch_ok(se.h, "cell_counter_v2", IR_C2, IR_C1, 0) == 2);
    CHECK(records_where(store.p, "commit", "gen", 2) == 1);
    close_session(&se);

    /* Recovery: without its history entry the recovered generation is not started. */
    size_t records = journal_count(store.p);
    fail_realloc_size = 32 * slot;
    reply_t r = open_fail(store.p, &(launch_t){.restore = true}, "E_OOM");
    drop(&r);
    CHECK(fail_realloc_size == 0 && journal_count(store.p) == records);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 2);
    r = call(se.h, "inspect", "{\"brief\":true}");
    EXPECT(r, ok(&r) && is_str(&r, "result.ir_hash", IR_C2));
    drop(&r);
    close_session(&se);
}

static void test_journal_stage_oom(void)
{
    path_t store = new_dir("journal-stage-oom");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_v1"});
    /* History takes the first copy. Fail the journal's own copy, not its I/O. */
    fail_strdup_text = "journal-note";
    skip_strdup_matches = 1;
    const char *params = "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                         "\"probation_ticks\":0,\"note\":\"journal-note\"}";
    reply_t r = call(se.h, "patch", params, fx("cell_counter_v2"), IR_C2, IR_C1);
    expect_error(&r, "E_OOM");
    EXPECT(r, flag(&r, "error.details.rolled_back"));
    drop(&r);
    CHECK(fail_strdup_text == NULL && zorn_host_generation(se.h) == 1);
    CHECK(records_where(store.p, "commit", "gen", 2) == 0);
    expect_head(store.p, 2);
    r = call(se.h, "patch", params, fx("cell_counter_v2"), IR_C2, IR_C1);
    EXPECT(r, ok(&r) && zorn_host_generation(se.h) == 3);
    drop(&r);
    close_session(&se);

    size_t records = journal_count(store.p);
    fail_strdup_text = "journal-note";
    r = open_fail(store.p, &(launch_t){.restore = true}, "E_OOM");
    drop(&r);
    CHECK(fail_strdup_text == NULL && journal_count(store.p) == records);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 3);
    close_session(&se);
}

/* ---- Complete event records (DESIGN.md §§7.6, 7.8): attempt, exec, fault ---------------- */

/* The end of the JSON value at line[i]: a string, a nested container or a scalar. */
static size_t value_end(const char *line, size_t i)
{
    int depth = 0;
    bool str = false, esc = false;
    for (; line[i]; i++) {
        char c = line[i];
        if (str) {
            if (esc) esc = false;
            else if (c == '\\') esc = true;
            else if (c == '"') str = false;
            if (!str && !depth) return i + 1;
            continue;
        }
        if (c == '"') str = true;
        else if (c == '{' || c == '[') depth++;
        else if (c == '}' || c == ']') {
            if (!depth) return i;
            if (!--depth) return i + 1;
        } else if (c == ',' && !depth) return i;
    }
    return i;
}

/* A copy of a one-line JSON object with the top-level member key replaced by the raw
 * JSON text value (NULL: removed). */
static char *edit_member(const char *line, const char *key, const char *value)
{
    char pat[64];
    snprintf(pat, sizeof(pat), "\"%s\":", key);
    size_t n = strlen(line), plen = strlen(pat);
    CHECK(n > 1 && line[0] == '{');
    for (size_t i = 1; i < n;) {
        size_t vstart = i, kend = value_end(line, i); /* the key string */
        CHECK(line[kend] == ':');
        size_t vend = value_end(line, kend + 1);
        bool hit = kend + 1 - vstart == plen && memcmp(line + vstart, pat, plen) == 0;
        if (hit) {
            size_t from = value ? kend + 1 : vstart, to = vend;
            if (!value && line[to] == ',') to++;
            else if (!value && from > 1) from--; /* the last member: drop the comma before it */
            const char *v = value ? value : "";
            size_t vl = strlen(v);
            char *out = malloc(n - (to - from) + vl + 1);
            CHECK(out);
            memcpy(out, line, from);
            memcpy(out + from, v, vl);
            memcpy(out + from + vl, line + to, n - to + 1);
            return out;
        }
        CHECK(line[vend] == ',' || line[vend] == '}');
        i = vend + 1;
    }
    FAIL("no member %s in %s", key, line);
}

/* The 0-based index of the first journal line containing both needles (b may be NULL). */
static size_t line_with(const char *journal, const char *a, const char *b)
{
    size_t idx = 0;
    for (const char *p = journal; *p; idx++) {
        const char *e = strchr(p, '\n');
        CHECK(e);
        size_t len = (size_t)(e - p);
        char *l = strndup(p, len);
        bool found = strstr(l, a) && (!b || strstr(l, b));
        free(l);
        if (found) return idx;
        p = e + 1;
    }
    FAIL("no journal line with %s %s", a, b ? b : "");
}

/* The journal is lines [0, k) of orig followed by text (a complete line or a torn tail). */
static void journal_through(const char *store, const char *orig, size_t k, const char *text, size_t *prefix_out)
{
    size_t prefix = 0;
    for (size_t i = 0; i < k; i++) prefix = (size_t)(strchr(orig + prefix, '\n') - orig) + 1;
    spit(journal_of(store), orig, prefix);
    append_text(journal_of(store), text);
    if (prefix_out) *prefix_out = prefix;
}

static char *line_at(const char *orig, size_t k)
{
    const char *p = orig;
    for (size_t i = 0; i < k; i++) p = strchr(p, '\n') + 1;
    return strndup(p, (size_t)(strchr(p, '\n') - p));
}

typedef struct {
    const char *key, *value; /* value NULL: remove the member */
} member_edit_t;

/* The record at line k edited as given: valid, it reopens; otherwise E_STORE_CORRUPT
 * names line k + 1 and its offset. The torn copy of an invalid line is only a tail. */
static void expect_event(const char *store, const char *orig, size_t k, const launch_t *l,
                         const member_edit_t *edits, size_t n, bool valid)
{
    char *line = line_at(orig, k);
    for (size_t i = 0; i < n; i++) {
        char *next = edit_member(line, edits[i].key, edits[i].value);
        free(line);
        line = next;
    }
    size_t ll = strlen(line);
    char *full = malloc(ll + 2);
    CHECK(full);
    memcpy(full, line, ll);
    memcpy(full + ll, "\n", 2);
    size_t prefix;
    journal_through(store, orig, k, full, &prefix);
    session_t se;
    if (valid) {
        open_ok(&se, store, l);
        reply_t r = report(&se);
        if (has_warning(&r, "torn_tail")) FAIL("valid event %s: %s", line, r.text);
        drop(&r);
        crash_session(&se);
    } else {
        reply_t r = open_fail(store, l, "E_STORE_CORRUPT");
        if (num(&r, "error.details.line") != (int64_t)k + 1 || num(&r, "error.details.offset") != (int64_t)prefix)
            FAIL("invalid event %s: %s", line, r.text);
        drop(&r);
        CHECK(size_of(journal_of(store)) == (long long)(prefix + strlen(full))); /* left as it was */
        /* Without its newline the same bytes are an unterminated tail, not corruption. */
        journal_through(store, orig, k, line, NULL);
        open_ok(&se, store, l);
        r = report(&se);
        if (!has_warning(&r, "torn_tail")) FAIL("torn event %s: %s", line, r.text);
        drop(&r);
        CHECK(size_of(journal_of(store)) == (long long)prefix);
        crash_session(&se);
    }
    free(full);
    free(line);
}

#define EDIT(...) ((const member_edit_t[]){__VA_ARGS__}), (sizeof((const member_edit_t[]){__VA_ARGS__}) / sizeof(member_edit_t))
#define BAD(k, v) expect_event(st, orig, idx, &l, EDIT({k, v}), false)

static void test_event_records(void)
{
    static const char *const log_grant[] = {"log"};
    path_t store = new_dir("events");
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_log", .grants = log_grant, .grant_count = 1,
                                      .grants_set = true});
    reply_t r = call(se.h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                     "\"probation_ticks\":1,\"note\":\"trial\"}", fx("cell_counter_logtrap"), IR_CL2, IR_CL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    r = patch(se.h, "cell_counter_v2", IR_C2, IR_C1, 0);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    CHECK(patch_ok(se.h, "cell_counter_logtrap", IR_CL2, IR_CL, 0) == 3);
    ticks(se.h, 1);
    CHECK(zorn_host_status(se.h) == ZORN_HOST_PARKED);
    crash_session(&se);
    size_t len;
    char *orig = slurp(journal_of(store.p), &len);
    launch_t l = {.restore = true};

    /* A rolled-back attempt names its reserved generation and carries every history field. */
    size_t idx = line_with(orig, "\"type\":\"attempt\"", "\"rolled_back\"");
    expect_event(store.p, orig, idx, &l, EDIT({"note", "\"trial\""}), true);
    static const member_edit_t rolled_back[] = {
        {"gen", NULL}, {"gen", "null"}, {"gen", "0"}, {"gen", "\"2\""}, {"gen", "99"},
        {"ir_hash", NULL}, {"ir_hash", "null"}, {"ir_hash", "\"client\""},
        {"state_type_hash", NULL}, {"state_type_hash", "null"},
        {"kind", NULL}, {"kind", "\"exec\""}, {"kind", "\"start\""},
        {"parent_gen", NULL}, {"parent_gen", "null"}, {"parent_gen", "0"},
        {"status", NULL}, {"status", "\"applied\""}, {"status", "\"active\""},
        {"note", NULL}, {"note", "null"},
        {"probation_ticks", NULL}, {"probation_ticks", "4294967296"}, {"migrated", NULL}, {"migrated", "0"},
        {"tick", NULL}, {"tick", "-1"},
        {"fault", "null"}, {"fault", "{}"}, {"error", "1"},
        {"note", "\"\",\"source\":\"x\""}, {"note", "\"\",\"mode\":\"code\""},
        {"note", "\"\",\"grant\":\"log\""}, {"note", "\"\",\"grant\":[1]"},
    };
    for (size_t i = 0; i < sizeof(rolled_back) / sizeof(rolled_back[0]); i++)
        expect_event(store.p, orig, idx, &l, &rolled_back[i], 1, false);
    /* As a rollback it names its mode and target; a snapshot rollback its discarded ticks. */
    expect_event(store.p, orig, idx, &l, EDIT({"kind", "\"rollback\""}), false);
    expect_event(store.p, orig, idx, &l,
                 EDIT({"kind", "\"rollback\""}, {"note", "\"\",\"mode\":\"code\",\"target_gen\":1"}), true);
    expect_event(store.p, orig, idx, &l, EDIT({"kind", "\"rollback\""}, {"note", "\"\",\"mode\":\"code\""}), false);
    expect_event(store.p, orig, idx, &l,
                 EDIT({"kind", "\"rollback\""}, {"note", "\"\",\"mode\":\"back\",\"target_gen\":1"}), false);
    expect_event(store.p, orig, idx, &l,
                 EDIT({"kind", "\"rollback\""}, {"note", "\"\",\"mode\":\"snapshot\",\"target_gen\":1"}), false);
    expect_event(store.p, orig, idx, &l,
                 EDIT({"kind", "\"rollback\""},
                      {"note", "\"\",\"mode\":\"snapshot\",\"target_gen\":1,\"discarded_ticks\":0"}), true);

    /* A genuinely rejected attempt never reached a generation: null gen, and its ir_hash is
     * the client's claim; it must not name a generation. */
    idx = line_with(orig, "\"type\":\"attempt\"", "\"rejected\"");
    char *rej = line_at(orig, idx);
    CHECK(strstr(rej, "\"gen\":null"));
    free(rej);
    expect_event(store.p, orig, idx, &l, EDIT({"ir_hash", "\"client\""}, {"state_type_hash", "null"}), true);
    static const member_edit_t rejected[] = {
        {"gen", NULL}, {"gen", "2"}, {"ir_hash", NULL}, {"ir_hash", "7"}, {"state_type_hash", NULL},
        {"state_type_hash", "\"short\""}, {"parent_gen", "null"}, {"note", NULL}, {"tick", NULL},
        {"probation_ticks", NULL}, {"migrated", NULL}, {"status", "\"applied\""},
    };
    for (size_t i = 0; i < sizeof(rejected) / sizeof(rejected[0]); i++)
        expect_event(store.p, orig, idx, &l, &rejected[i], 1, false);

    /* A fault names its generation and tick and carries the fault. */
    idx = line_with(orig, "\"type\":\"fault\"", NULL);
    expect_event(store.p, orig, idx, &l, EDIT({"tick", "1"}), true);
    static const member_edit_t faults[] = {
        {"gen", NULL}, {"gen", "null"}, {"gen", "0"}, {"gen", "99"}, {"tick", NULL}, {"tick", "null"},
        {"fault", NULL}, {"fault", "null"}, {"fault", "{}"}, {"fault", "\"trap\""},
    };
    for (size_t i = 0; i < sizeof(faults) / sizeof(faults[0]); i++)
        expect_event(store.p, orig, idx, &l, &faults[i], 1, false);
    free(orig);

    /* An applied exec names the generation it ran on and its source. */
    path_t ex = new_dir("events-exec");
    open_ok(&se, ex.p, &(launch_t){.cell = "unit_cell_next", .unit = true});
    ticks(se.h, 4);
    r = exec_unit(se.h, "unit_exec");
    expect_ok(&r);
    drop(&r);
    crash_session(&se);
    orig = slurp(journal_of(ex.p), &len);
    l = (launch_t){.restore = true, .unit = true};
    idx = line_with(orig, "\"type\":\"exec\"", NULL);
    {
        const char *st = ex.p;
        expect_event(st, orig, idx, &l, EDIT({"note", "\"\""}), true);
        BAD("gen", NULL); BAD("gen", "null"); BAD("gen", "0"); BAD("gen", "99");
        BAD("source", NULL); BAD("source", "null"); BAD("source", "5");
        BAD("ir_hash", NULL); BAD("ir_hash", "\"client\""); BAD("state_type_hash", NULL);
        BAD("state_type_hash", "null"); BAD("kind", NULL); BAD("kind", "\"patch\"");
        BAD("status", NULL); BAD("status", "\"rejected\""); BAD("note", NULL); BAD("tick", NULL);
        BAD("parent_gen", "0"); BAD("note", "\"\",\"source_truncated\":1");
        expect_event(st, orig, idx, &l, EDIT({"note", "\"\",\"source_truncated\":true"}), true);
        expect_event(st, orig, idx, &l, EDIT({"parent_gen", "1"}), true);
    }
    free(orig);
}

#undef BAD
#undef EDIT

static void test_legacy_descriptor(void)
{
    path_t root = new_dir("legacy"), store;
    CHECK(snprintf(store.p, sizeof(store.p), "%s/store", root.p) > 0);
    session_t se;
    open_ok(&se, store.p, &(launch_t){.cell = "cell_counter_legacy"});
    close_session(&se);
    open_ok(&se, store.p, &(launch_t){.restore = true});
    CHECK(zorn_host_generation(se.h) == 1);
    close_session(&se);
}

static void *cell_main(void *arg)
{
    (void)arg;
    static const struct {
        const char *name;
        void (*fn)(void);
    } tests[] = {
        {"default_dir", test_default_dir}, {"committed_patch_grants", test_committed_patch_grants},
        {"legacy_descriptor", test_legacy_descriptor},
        {"create_and_reopen", test_create_and_reopen}, {"result_anchors", test_result_anchors},
        {"replay", test_replay}, {"rollbacks", test_rollbacks}, {"snapshot_rollback", test_snapshot_rollback},
        {"replay_oom", test_replay_oom},
        {"exec", test_exec}, {"exec_publication", test_exec_publication},
        {"history_summary", test_history_summary},
        {"publication_faults", test_publication_faults},
        {"root_commit_fault", test_root_commit_fault},
        {"corrupt_journal", test_corrupt_journal}, {"event_records", test_event_records}, {"open_errors", test_open_errors},
        {"cell_name", test_cell_name}, {"restart_anchor_veto", test_restart_anchor_veto},
        {"lineage_broken", test_lineage_broken}, {"checkpoint_fallback", test_checkpoint_fallback},
        {"retention", test_retention}, {"restore_twice", test_restore_twice},
        {"fault_restore", test_fault_restore},
        {"fault_restore_publication", test_fault_restore_publication},
        {"store_identity", test_store_identity}, {"store_preappend", test_store_preappend},
        {"store_torn_corrupt", test_store_torn_corrupt}, {"store_uncertain", test_store_uncertain},
        {"shutdown_veto", test_shutdown_veto},
        {"store_after_sync", test_store_after_sync},
        {"records_grants", test_records_grants}, {"checkpoint", test_checkpoint},
        {"required_anchor", test_required_anchor}, {"restart_selection", test_restart_selection},
        {"new_anchor_park", test_new_anchor_park}, {"restore_invariant", test_restore_invariant},
        {"history_reserve", test_history_reserve},
        {"journal_stage_oom", test_journal_stage_oom},
        {"extension", test_extension}, /* last: process-wide extension state */
    };
    const char *only = getenv("ZORN_TEST_STORE_ONLY");
    for (size_t i = 0; i < sizeof(tests) / sizeof(tests[0]); i++) {
        if (only && strcmp(only, tests[i].name) != 0) continue;
        disarm();
        tests[i].fn();
        fprintf(stderr, "  store: %s ok\n", tests[i].name);
    }
    return NULL;
}

int main(void)
{
    const struct rlimit no_core = {0, 0};
    CHECK(setrlimit(RLIMIT_CORE, &no_core) == 0);
    alarm(300);
    build_dir = getenv("ZORN_BUILD_DIR");
    if (!build_dir) build_dir = "build";
    const char *tmp = getenv("TMPDIR");
    snprintf(tmp_root, sizeof(tmp_root), "%s/zorn-test-store-XXXXXX", tmp && *tmp ? tmp : "/tmp");
    CHECK(mkdtemp(tmp_root));
    zorn_platform_set_log_sink(quiet_log, NULL);
    CHECK(zorn_host_run_cell_thread(0, cell_main, NULL, NULL) == 0);
    zorn_platform_set_log_sink(NULL, NULL);
    remove_tree(tmp_root);
    return 0;
}
