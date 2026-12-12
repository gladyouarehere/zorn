#define _XOPEN_SOURCE 700
#include "zorn_host.h"
#include "zorn_platform.h"
#include "zorn_reflect.h"
#include "fixtures/cell_fixture.h"
#include "fixtures/cell_tm_counter.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

/* ---- Harness --------------------------------------------------------------- */

#define FAIL(...) do { fprintf(stderr, "%s:%d: ", __FILE__, __LINE__); \
    fprintf(stderr, __VA_ARGS__); fputc('\n', stderr); abort(); } while (0)
#define CHECK(cond) do { if (!(cond)) FAIL("check failed: %s", #cond); } while (0)
#define EXPECT(r, cond) do { if (!(cond)) FAIL("check failed: %s\nreply: %s", #cond, (r).text); } while (0)

static const char *build_dir;
static char tmp_root[512];
static unsigned dir_counter;

/* Linked with -Wl,--wrap=realloc,--wrap=strdup (allocation failure injection). */
static _Thread_local bool deny_realloc;
static size_t fail_realloc_size; /* 0: disarmed; otherwise the one request of this size fails once */
void *__real_realloc(void *ptr, size_t size);
void *__wrap_realloc(void *ptr, size_t size)
{
    if (deny_realloc || (fail_realloc_size && size == fail_realloc_size)) {
        if (!deny_realloc) fail_realloc_size = 0;
        errno = ENOMEM;
        return NULL;
    }
    return __real_realloc(ptr, size);
}

static _Thread_local unsigned fail_domain_alloc_in;
void *__real_zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align);

void *__wrap_zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align)
{
    if (fail_domain_alloc_in && --fail_domain_alloc_in == 0) return NULL;
    return __real_zorn_domain_alloc(domain, size, align);
}

static const char *fx(const char *name)
{
    static char paths[8][1024];
    static unsigned next;
    char *p = paths[next++ % 8];
    snprintf(p, sizeof(paths[0]), "%s/tests/fixtures/%s.so", build_dir, name);
    return p;
}

static void sleep_ms(unsigned ms)
{
    struct timespec t = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) != 0 && errno == EINTR) {}
}

static char *new_dir(const char *prefix)
{
    char *p = malloc(600);
    CHECK(p);
    snprintf(p, 600, "%s/%s-%u", tmp_root, prefix, ++dir_counter);
    CHECK(mkdir(p, 0700) == 0);
    return p;
}

static size_t dir_entries(const char *dir)
{
    DIR *d = opendir(dir);
    CHECK(d);
    size_t n = 0;
    for (struct dirent *e; (e = readdir(d));)
        if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) n++;
    closedir(d);
    return n;
}

static void copy_bytes(const char *src, const char *dst, bool in_place)
{
    FILE *in = fopen(src, "rb");
    CHECK(in);
    /* In place: truncate and rewrite the same inode, as cp does. */
    int fd = open(dst, O_WRONLY | O_CREAT | O_TRUNC | (in_place ? 0 : O_EXCL), 0600);
    CHECK(fd >= 0);
    char buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof(buf), in)) > 0) CHECK(write(fd, buf, n) == (ssize_t)n);
    fclose(in);
    CHECK(close(fd) == 0);
}

/* ---- Allocation failure injection ------------------------------------------ */

/* The armed text's next copy fails once (see __wrap_realloc for the link flags). */
char *__real_strdup(const char *s);
char *__wrap_strdup(const char *s);

static const char *fail_strdup_text;

char *__wrap_strdup(const char *s)
{
    if (fail_strdup_text && s && strcmp(s, fail_strdup_text) == 0) {
        fail_strdup_text = NULL;
        return NULL;
    }
    return __real_strdup(s);
}

/* ---- Event recorder (observers, store, log sink) -------------------------- */

static char events[1024][160];
static size_t nevents;

static void rec(const char *fmt, ...)
{
    if (nevents == sizeof(events) / sizeof(events[0])) FAIL("event log full");
    va_list a;
    va_start(a, fmt);
    vsnprintf(events[nevents++], sizeof(events[0]), fmt, a);
    va_end(a);
}

static long rec_find(const char *prefix, size_t from)
{
    for (size_t i = from; i < nevents; i++)
        if (strncmp(events[i], prefix, strlen(prefix)) == 0) return (long)i;
    return -1;
}

static size_t rec_count(const char *prefix)
{
    size_t n = 0;
    for (long i = rec_find(prefix, 0); i >= 0; i = rec_find(prefix, (size_t)i + 1)) n++;
    return n;
}

static void dump_events(void)
{
    for (size_t i = 0; i < nevents; i++) fprintf(stderr, "  [%zu] %s\n", i, events[i]);
}

static _Atomic size_t log_lines; /* sink calls, readable from other threads */

static void log_sink(void *user, const char *bytes, size_t len)
{
    (void)user;
    rec("log:%.*s", (int)len, bytes);
    atomic_fetch_add(&log_lines, 1);
}

static void obs_event(void *user, zorn_host_t *host, const zorn_host_event_t *ev)
{
    (void)user;
    (void)host;
    switch (ev->kind) {
    case ZORN_HOST_EV_HISTORY:
        rec("ev:hist:%s:%s:%llu", ev->entry->kind, ev->entry->status, (unsigned long long)ev->entry->gen);
        break;
    case ZORN_HOST_EV_ACTIVATE: rec("ev:activate:%llu", (unsigned long long)ev->gen); break;
    case ZORN_HOST_EV_STATUS:
        rec("ev:status:%s", ev->status == ZORN_HOST_RUNNING ? "running" :
                            ev->status == ZORN_HOST_PAUSED ? "paused" : "parked");
        break;
    }
}

static bool veto_next;
static bool obs_commit(void *user, zorn_host_t *host, const zorn_host_commit_t *c, zorn_host_error_t *veto)
{
    (void)user;
    (void)host;
    rec("oncommit:%s:%llu", zorn_host_transition_name(c->transition), (unsigned long long)c->gen);
    if (!veto_next) return true;
    zorn_host_error_set(veto, "E_STORE_WRITE", "vetoed by the test observer");
    return false;
}

static const zorn_host_observer_t recorder = {obs_event, obs_commit, NULL};

static zorn_host_store_outcome_t store_outcome = ZORN_HOST_STORE_COMMITTED;
static bool reserve_fails;
static bool arm_in_commit; /* st_commit arms the next history growth and the note "reserve-note" */
static zorn_host_commit_t last_commit;

static bool st_reserve(void *user, zorn_host_t *host, uint64_t gen, zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    rec("reserve:%llu", (unsigned long long)gen);
    if (!reserve_fails) return true;
    zorn_host_error_set(err, "E_STORE_WRITE", "reservation failed (test)");
    return false;
}

static zorn_host_store_outcome_t st_commit(void *user, zorn_host_t *host, const zorn_host_commit_t *c,
                                         zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    last_commit = *c;
    last_commit.state = NULL;
    rec("store:%s:gen%llu:seq%llu:parent%llu:target%llu:dirty%d:prob%u:grants%u",
        zorn_host_transition_name(c->transition), (unsigned long long)c->gen,
        (unsigned long long)c->seq, (unsigned long long)c->parent_gen,
        (unsigned long long)c->target_gen, c->dirty_since_parent, c->probation_ticks, c->grant_count);
    CHECK(c->artifact_path && access(c->artifact_path, R_OK) == 0);
    CHECK(c->desc && c->state);
    if (arm_in_commit) {
        size_t n;
        (void)zorn_host_history(host, &n);
        size_t cap = 32;
        while (cap <= n) cap *= 2;
        fail_realloc_size = cap * sizeof(zorn_host_history_entry_t);
        fail_strdup_text = "reserve-note";
    }
    if (store_outcome == ZORN_HOST_STORE_VETO) zorn_host_error_set(err, "E_STORE_WRITE", "pre-append failure (test)");
    return store_outcome;
}

static bool st_before_destroy(void *user, zorn_host_t *host, zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    (void)err;
    rec("checkpoint");
    return true;
}

static bool st_fault_restore(void *user, zorn_host_t *host)
{
    (void)user;
    (void)host;
    rec("fault_restore");
    return false;
}

static bool st_publish_fault_restore(void *user, zorn_host_t *host, const void *state, zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    (void)state;
    rec("publish_fault_restore");
    if (store_outcome == ZORN_HOST_STORE_COMMITTED) return true;
    zorn_host_error_set(err, "E_STORE_WRITE", "fault restore failed (test)");
    return false;
}

static void reset_recorder(void)
{
    nevents = 0;
    veto_next = reserve_fails = arm_in_commit = false;
    fail_realloc_size = 0;
    fail_strdup_text = NULL;
    store_outcome = ZORN_HOST_STORE_COMMITTED;
}

/* ---- Host and request helpers --------------------------------------------- */

typedef struct reply {
    zorn_json_doc_t doc;
    const zorn_json_value_t *root;
    char *text;
} reply_t;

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

static const char *str(const reply_t *r, const char *path)
{
    return zorn_json_get_string(&r->doc, at(r, path), NULL);
}

static bool is_str(const reply_t *r, const char *path, const char *want)
{
    const char *s = str(r, path);
    return s && strcmp(s, want) == 0;
}

static int64_t num(const reply_t *r, const char *path)
{
    int64_t v;
    if (!zorn_json_get_i64(at(r, path), &v)) FAIL("%s is not an integer in %s", path, r->text);
    return v;
}

static double real(const reply_t *r, const char *path)
{
    double v;
    if (!zorn_json_get_f64(at(r, path), &v)) FAIL("%s is not a number in %s", path, r->text);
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

static void drop(reply_t *r)
{
    zorn_json_doc_destroy(&r->doc);
    free(r->text);
}

static reply_t raw(zorn_host_t *h, const char *request)
{
    zorn_json_doc_t req = {0};
    CHECK(zorn_json_parse(&req, request, strlen(request), NULL));
    zorn_json_t out = {0};
    zorn_host_request(h, &req, zorn_json_root(&req), &out);
    zorn_json_doc_destroy(&req);
    reply_t r = {0};
    CHECK(zorn_json_data(&out));
    r.text = strdup(zorn_json_data(&out));
    CHECK(r.text && zorn_json_parse(&r.doc, r.text, strlen(r.text), NULL));
    zorn_json_destroy(&out);
    r.root = zorn_json_root(&r.doc);
    CHECK(num(&r, "v") == 1);
    return r;
}

static reply_t call(zorn_host_t *h, const char *method, const char *fmt, ...)
{
    char params[4096], request[4400];
    va_list a;
    va_start(a, fmt);
    vsnprintf(params, sizeof(params), fmt ? fmt : "{}", a);
    va_end(a);
    snprintf(request, sizeof(request), "{\"v\":1,\"id\":\"t\",\"method\":\"%s\",\"params\":%s}", method, params);
    return raw(h, request);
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

static void call_ok(zorn_host_t *h, const char *method, const char *params)
{
    reply_t r = call(h, method, params);
    expect_ok(&r);
    drop(&r);
}

static reply_t patch_at(zorn_host_t *h, const char *path, const char *ir, const char *base, const char *extra)
{
    return call(h, "patch", "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\"%s%s}", path,
                ir, base, extra ? "," : "", extra ? extra : "");
}

static reply_t patch(zorn_host_t *h, const char *fixture, const char *ir, const char *base, const char *extra)
{
    return patch_at(h, fx(fixture), ir, base, extra);
}

static void patch_ok(zorn_host_t *h, const char *fixture, const char *ir, const char *base, const char *extra)
{
    reply_t r = patch(h, fixture, ir, base, extra);
    expect_ok(&r);
    drop(&r);
}

static int64_t state_i64(zorn_host_t *h, const char *path)
{
    reply_t r = call(h, "state", "{\"path\":\"%s\"}", path);
    expect_ok(&r);
    int64_t v = num(&r, "result.value");
    drop(&r);
    return v;
}

static double state_f64(zorn_host_t *h, const char *path)
{
    reply_t r = call(h, "state", "{\"path\":\"%s\"}", path);
    expect_ok(&r);
    double v = real(&r, "result.value");
    drop(&r);
    return v;
}

static char *state_text(zorn_host_t *h)
{
    reply_t r = call(h, "state", NULL);
    expect_ok(&r);
    char *text = strdup(r.text);
    drop(&r);
    return text;
}

static reply_t inspect(zorn_host_t *h)
{
    reply_t r = call(h, "inspect", "{\"brief\":true}");
    expect_ok(&r);
    return r;
}

static const char *last_history(zorn_host_t *h, char *buf, size_t cap)
{
    reply_t r = call(h, "history", NULL);
    expect_ok(&r);
    size_t n = count(&r, "result.entries");
    char path[64];
    snprintf(path, sizeof(path), "result.entries[%zu]", n - 1);
    const zorn_json_value_t *e = at(&r, path);
    char gen[24] = "null";
    int64_t g;
    if (zorn_json_get_i64(jpath(&r.doc, e, "gen"), &g)) snprintf(gen, sizeof(gen), "%lld", (long long)g);
    const char *error = zorn_json_get_string(&r.doc, jpath(&r.doc, e, "error"), NULL);
    snprintf(buf, cap, "%s:%s:%s:%s", zorn_json_get_string(&r.doc, jpath(&r.doc, e, "kind"), NULL),
             zorn_json_get_string(&r.doc, jpath(&r.doc, e, "status"), NULL), gen, error ? error : "-");
    drop(&r);
    return buf;
}

#define EXPECT_LAST(h, want) do { char b_[256]; const char *g_ = last_history((h), b_, sizeof(b_)); \
    if (strcmp(g_, (want)) != 0) FAIL("last history entry %s, expected %s", g_, (want)); } while (0)

typedef struct live_host {
    zorn_host_t *h;
    char *gen_dir;
} live_host_t;

static void config(zorn_host_config_t *cfg)
{
    zorn_host_config_init(cfg);
    cfg->tick_ms = 16;
}

static live_host_t start_at(zorn_host_config_t *cfg, const char *so_path)
{
    live_host_t l = {NULL, new_dir("gen")};
    cfg->so_path = so_path;
    cfg->gen_dir = l.gen_dir;
    zorn_json_t err = {0};
    l.h = zorn_host_create(cfg, &err);
    if (!l.h) FAIL("zorn_host_create failed: %s", zorn_json_data(&err) ? zorn_json_data(&err) : "?");
    zorn_json_destroy(&err);
    return l;
}

static live_host_t start(zorn_host_config_t *cfg, const char *fixture)
{
    return start_at(cfg, fx(fixture));
}

static live_host_t start_default(const char *fixture)
{
    zorn_host_config_t cfg;
    config(&cfg);
    return start(&cfg, fixture);
}

static void stop(live_host_t *l)
{
    zorn_host_destroy(l->h);
    /* Every private copy is unlinked when its image is unloaded. */
    CHECK(dir_entries(l->gen_dir) == 0);
    CHECK(rmdir(l->gen_dir) == 0);
    free(l->gen_dir);
}

static void ticks(zorn_host_t *h, unsigned n)
{
    while (n--) zorn_host_tick(h);
}

static reply_t create_fails(zorn_host_config_t *cfg, const char *fixture)
{
    char *dir = new_dir("gen");
    cfg->so_path = fixture ? fx(fixture) : "/nonexistent/cell.so";
    if (!cfg->gen_dir) cfg->gen_dir = dir;
    zorn_json_t err = {0};
    CHECK(zorn_host_create(cfg, &err) == NULL);
    reply_t r = {0};
    CHECK(zorn_json_data(&err));
    r.text = strdup(zorn_json_data(&err));
    CHECK(zorn_json_parse(&r.doc, r.text, strlen(r.text), NULL));
    r.root = zorn_json_root(&r.doc);
    zorn_json_destroy(&err);
    CHECK(dir_entries(dir) == 0 && rmdir(dir) == 0);
    free(dir);
    return r;
}

/* ---- 1. Start, ticks, inspect, source, state, pause/tick/resume ------------ */

static void test_basics(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    CHECK(strcmp(zorn_host_cell_name(h), "flock") == 0);
    CHECK(zorn_host_step_started_ns(h) == 0 && !zorn_host_should_exit(h, NULL));
    ticks(h, 3);

    reply_t r = call(h, "inspect", NULL);
    expect_ok(&r);
    EXPECT(r, is_str(&r, "id", "t") && is_str(&r, "result.status", "running"));
    EXPECT(r, num(&r, "result.generation") == 1 && num(&r, "result.tick") == 3);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && is_str(&r, "result.state_type_hash", HS_FLOCK1));
    EXPECT(r, is_str(&r, "result.state_type", "FlockState") && is_null(&r, "result.base_ir_hash"));
    EXPECT(r, num(&r, "result.memory.live.blocks") == 3 && num(&r, "result.memory.live.bytes") > 0);
    EXPECT(r, count(&r, "result.memory.snapshots") == 0 && !flag(&r, "result.tainted"));
    EXPECT(r, at(&r, "result.restart_advice") && is_null(&r, "result.restart_advice"));
    EXPECT(r, num(&r, "result.timing.steps") == 3 && num(&r, "result.timing.max_step_ns") > 0);
    EXPECT(r, is_str(&r, "result.timing.dt", "nominal") && is_null(&r, "result.last_fault"));
    EXPECT(r, num(&r, "result.history.entries") == 1 && count(&r, "result.caps.declared") == 0);
    EXPECT(r, is_str(&r, "result.invariants[0]", "state.count >= 0"));
    EXPECT(r, is_str(&r, "result.manifest.cell_name", "flock"));
    drop(&r);
    r = inspect(h);
    EXPECT(r, at(&r, "result.manifest") == NULL);
    drop(&r);

    r = call(h, "source", NULL);
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.format", "zorn") && strstr(str(&r, "result.text"), "cell flock"));
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1));
    drop(&r);
    r = call(h, "source", "{\"format\":\"ir\"}");
    EXPECT(r, ok(&r) && strstr(str(&r, "result.text"), IR_F1));
    drop(&r);
    r = call(h, "source", "{\"format\":\"c\"}");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);

    /* state: root, paths, pagination, depth, errors */
    r = call(h, "state", NULL);
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.type", "FlockState") && is_str(&r, "result.type_hash", HS_FLOCK1));
    EXPECT(r, num(&r, "result.value.count") == 3 && num(&r, "result.value.items.len") == 5);
    EXPECT(r, num(&r, "result.value.items.slots") == 6 && !flag(&r, "result.truncated"));
    EXPECT(r, num(&r, "result.value.focus.index") == 2 && num(&r, "result.value.focus.gen") == 1);
    drop(&r);
    r = call(h, "state", "{\"path\":\"items\",\"offset\":1,\"limit\":2}");
    expect_ok(&r);
    EXPECT(r, flag(&r, "result.truncated") && num(&r, "result.total") == 5);
    EXPECT(r, count(&r, "result.value.items") == 2 && num(&r, "result.value.items[0].handle.index") == 2);
    EXPECT(r, num(&r, "result.value.items[0].value.x") == 6 && is_str(&r, "result.type", "Arena<Point>"));
    drop(&r);
    CHECK(state_i64(h, "items[2].x") == 6 && state_i64(h, "focus.index") == 2);
    r = call(h, "state", "{\"path\":\"items[2].x\"}");
    EXPECT(r, ok(&r) && is_str(&r, "result.type", "i64") && is_str(&r, "result.type_hash", HASH_I64));
    drop(&r);
    r = call(h, "state", "{\"depth\":1}");
    EXPECT(r, ok(&r) && is_null(&r, "result.value.items") && flag(&r, "result.truncated"));
    drop(&r);
    r = call(h, "state", "{\"path\":\"nope\"}");
    expect_error(&r, "E_PATH_INVALID");
    EXPECT(r, is_str(&r, "error.details.segment", "nope") && count(&r, "error.details.fields") == 3);
    drop(&r);
    r = call(h, "state", "{\"path\":\"items[1]\"}");
    expect_error(&r, "E_PATH_INVALID");
    drop(&r);
    r = call(h, "state", "{\"limit\":\"x\"}");
    expect_error(&r, "E_BAD_REQUEST");
    EXPECT(r, is_str(&r, "error.details.param", "limit"));
    drop(&r);

    /* pause, tick 3, resume */
    r = call(h, "pause", NULL);
    EXPECT(r, ok(&r) && is_str(&r, "result.status", "paused") && num(&r, "result.tick") == 3);
    drop(&r);
    ticks(h, 2);
    CHECK(zorn_host_tick_count(h) == 3);
    r = call(h, "tick", "{\"count\":3}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 3 && num(&r, "result.tick") == 6);
    EXPECT(r, is_str(&r, "result.status", "paused"));
    drop(&r);
    r = call(h, "resume", NULL);
    EXPECT(r, ok(&r) && is_str(&r, "result.status", "running"));
    drop(&r);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_NOT_PAUSED");
    drop(&r);
    r = call(h, "resume", NULL);
    expect_error(&r, "E_NOT_PARKED");
    drop(&r);

    /* envelope errors */
    r = raw(h, "{\"v\":1,\"id\":7,\"method\":\"frobnicate\"}");
    expect_error(&r, "E_UNKNOWN_METHOD");
    EXPECT(r, num(&r, "id") == 7);
    drop(&r);
    const char *nul_methods[] = {"shutdown\\u0000x", "\\u0000shutdown", "inspect\\u0000", "unknown\\u0000name"};
    for (size_t i = 0; i < sizeof(nul_methods) / sizeof(nul_methods[0]); i++) {
        char request[128];
        snprintf(request, sizeof(request), "{\"v\":1,\"id\":9,\"method\":\"%s\"}", nul_methods[i]);
        r = raw(h, request);
        expect_error(&r, "E_BAD_REQUEST");
        EXPECT(r, num(&r, "id") == 9 && !zorn_host_should_exit(h, NULL));
        drop(&r);
    }
    r = raw(h, "{\"v\":1,\"method\":\"\\u0069nspect\"}");
    expect_ok(&r);
    drop(&r);
    r = raw(h, "{\"v\":1,\"id\":8}");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);
    r = raw(h, "{\"v\":1,\"method\":\"inspect\",\"params\":[1]}");
    EXPECT(r, !ok(&r) && is_null(&r, "id"));
    drop(&r);
    r = raw(h, "[]");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);

    /* a tick that traps: E_STEP_TRAP, the cell parks */
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    r = call(h, "tick", "{\"count\":2}");
    expect_error(&r, "E_STEP_TRAP");
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_INDEX_OOB") && num(&r, "error.details.ticks_run") == 0);
    EXPECT(r, is_str(&r, "error.details.fault.function", "flock.step"));
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.phase", "step"));
    drop(&r);
    stop(&l);
}

/* ---- 2. Code-only and migrating swaps --------------------------------------- */

static void test_swaps(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 5);
    reply_t r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"note\":\"double\"");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.old_gen") == 1 && num(&r, "result.new_gen") == 2);
    EXPECT(r, !flag(&r, "result.migrated") && num(&r, "result.probation_ticks") == 1);
    drop(&r);
    CHECK(state_i64(h, "count") == 7 && zorn_host_tick_count(h) == 6); /* one probation step of v2 */
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 9);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C2) && is_str(&r, "result.base_ir_hash", IR_C1));
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    EXPECT(r, num(&r, "result.memory.snapshots[0].tick") == 5);
    drop(&r);
    stop(&l);

    l = start_default("cell_flock_v1");
    h = l.h;
    ticks(h, 2);
    r = patch(h, "cell_flock_v2", IR_F2, IR_F1, NULL);
    expect_ok(&r);
    EXPECT(r, flag(&r, "result.migrated") && num(&r, "result.new_gen") == 2);
    drop(&r);
    r = call(h, "state", NULL);
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.type_hash", HS_FLOCK2));
    /* Slot indices, generations and the free list survive; total = 3+5+6+7+8. */
    EXPECT(r, num(&r, "result.value.items.len") == 5 && num(&r, "result.value.items.slots") == 6);
    EXPECT(r, num(&r, "result.value.total") == 29 && num(&r, "result.value.count") == 3);
    EXPECT(r, num(&r, "result.value.focus.index") == 2 && num(&r, "result.value.focus.gen") == 1);
    drop(&r);
    CHECK(state_i64(h, "items[2].x") == 6 && state_i64(h, "items[2].y") == 51);
    r = call(h, "state", "{\"path\":\"items[1]\"}");
    expect_error(&r, "E_PATH_INVALID");
    drop(&r);
    /* The handle stored in state is still valid in the migrated arena. */
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(h);
    const unsigned char *s = zorn_host_live_state(h);
    zorn_handle_t focus;
    memcpy(&focus, s + d->types[d->state_type].fields[1].offset, sizeof(focus));
    CHECK(zorn_arena_live((const zorn_arena_t *)s, focus));
    r = inspect(h);
    EXPECT(r, num(&r, "result.memory.snapshots[0].gen") == 1 && is_str(&r, "result.state_type_hash", HS_FLOCK2));
    drop(&r);
    stop(&l);
}

/* ---- 3. Retained staging: stage leaves the active generation untouched ------ */

static reply_t stage(zorn_host_t *h, const char *id, const char *fixture, const char *ir, const char *base,
                     unsigned trial, unsigned cursor, unsigned epoch, uint64_t base_generation,
                     const char *extra)
{
    return call(h, "stage",
                "{\"candidate_id\":\"%s\",\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\","
                "\"base_generation\":%llu,\"trial_ticks\":%u,\"cursor\":%u,\"epoch\":%u%s%s}",
                id, fx(fixture), ir, base, (unsigned long long)base_generation, trial, cursor, epoch,
                extra ? "," : "", extra ? extra : "");
}

static reply_t publish(zorn_host_t *h, const char *id, const char *base_ir, unsigned cursor, unsigned epoch,
                       const char *key)
{
    if (key)
        return call(h, "publish",
                    "{\"candidate_id\":\"%s\",\"base_commit\":0,\"base_ir_hash\":\"%s\",\"cursor\":%u,"
                    "\"epoch\":%u,\"idempotency_key\":\"%s\"}",
                    id, base_ir, cursor, epoch, key);
    return call(h, "publish",
                "{\"candidate_id\":\"%s\",\"base_commit\":0,\"base_ir_hash\":\"%s\",\"cursor\":%u,"
                "\"epoch\":%u}",
                id, base_ir, cursor, epoch);
}

static void test_binary_staging(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    reply_t r = call(h, "trial_protocol", "{}");
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.protocol", ZORN_HOST_TRIAL_PROTOCOL));
    EXPECT(r, flag(&r, "result.parked_publish_paused"));
    EXPECT(r, num(&r, "result.max_bytes") == ZORN_HOST_TRIAL_BYTES_MAX);
    drop(&r);

    const char *empty = "\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[]}";
    const char *bad[] = {
        "\"trial_batches\":{\"protocol\":\"zorn.trial/v2\",\"packets\":[]}",
        "\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[\"AB==\"]}",
        "\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[\"AA==\\u0000\"]}",
        "\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[false]}",
    };
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; i++) {
        r = stage(h, "b", "cell_counter_v2", IR_C2, IR_C1, 1, 7, 4, 1, bad[i]);
        expect_error(&r, "E_BAD_REQUEST");
        drop(&r);
    }
    /* A grant cannot turn a live import into a private replay provider. */
    r = stage(h, "b", "cell_counter_clock", IR_CK, IR_C1, 1, 7, 4, 1,
              "\"grant\":[\"clock\"],\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[]}");
    expect_error(&r, "E_BAD_REQUEST");
    EXPECT(r, is_str(&r, "error.details.cap", "clock"));
    drop(&r);
    /* A pure counter cannot consume even one valid binary packet. */
    r = stage(h, "b", "cell_counter_v2", IR_C2, IR_C1, 1, 7, 4, 1,
              "\"trial_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[\"AP8=\"]}");
    expect_error(&r, "E_CATCH_UP_EXCEEDED");
    drop(&r);
    r = stage(h, "b", "cell_counter_v2", IR_C2, IR_C1, 1, 7, 4, 1, empty);
    expect_ok(&r);
    long long pass = num(&r, "result.trial_id");
    EXPECT(r, pass > 0 && is_str(&r, "result.ir_hash", IR_C2));
    drop(&r);
    char pin[256];
    snprintf(pin, sizeof pin, "\"candidate_id\":\"b\",\"base_commit\":0,\"base_ir_hash\":\"%s\","
             "\"cursor\":7,\"epoch\":4", IR_C1);
    r = publish(h, "b", IR_C1, 7, 4, NULL);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    ticks(h, 2);
    r = call(h, "publish", "{%s,\"trial_id\":%lld}", pin, pass);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    r = call(h, "catch_up", "{%s,\"trial_id\":%lld,\"to_cursor\":8,"
             "\"catch_up_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[\"AP8=\"]}}", pin, pass);
    expect_error(&r, "E_CATCH_UP_EXCEEDED");
    drop(&r);
    r = call(h, "trial_output", "{%s,\"trial_id\":%lld}", pin, pass);
    expect_ok(&r);
    EXPECT(r, num(&r, "result.tick") == 1 && count(&r, "result.packets") == 0);
    drop(&r);
    r = call(h, "catch_up", "{%s,\"trial_id\":%lld,\"to_cursor\":7,"
             "\"catch_up_batches\":{\"protocol\":\"zorn.trial/v1\",\"packets\":[]}}", pin, pass);
    expect_ok(&r);
    long long latest = num(&r, "result.trial_id");
    EXPECT(r, latest != pass && num(&r, "result.tick") == 2);
    drop(&r);
    r = call(h, "trial_output", "{%s,\"trial_id\":%lld}", pin, pass);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    r = call(h, "abort", "{%s,\"trial_id\":%lld}", pin, pass);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    CHECK(state_i64(h, "count") == 2);
    r = call(h, "publish", "{%s,\"trial_id\":%lld}", pin, latest);
    expect_ok(&r);
    EXPECT(r, num(&r, "result.trial_id") == latest);
    drop(&r);
    CHECK(state_i64(h, "count") == 4 && zorn_host_tick_count(h) == 2);
    r = call(h, "trial_output", "{%s,\"trial_id\":%lld}", pin, latest);
    expect_error(&r, "E_CANDIDATE_UNKNOWN");
    drop(&r);
    stop(&l);

    l = start_default("cell_flock_v1");
    h = l.h;
    ticks(h, 1);
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED);
    r = stage(h, "repair", "cell_flock_fixed", IR_F8, IR_F7, 1, 7, 4, 2, empty);
    expect_ok(&r);
    pass = num(&r, "result.trial_id");
    drop(&r);
    r = call(h, "publish", "{\"candidate_id\":\"repair\",\"base_commit\":0,\"base_ir_hash\":\"%s\","
             "\"cursor\":7,\"epoch\":4,\"trial_id\":%lld}", IR_F7, pass);
    expect_ok(&r);
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_PAUSED);
    ticks(h, 3);
    CHECK(state_i64(h, "count") == 12);
    call_ok(h, "resume", NULL);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 22);
    stop(&l);
}

static void test_staging(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 3);
    CHECK(state_i64(h, "count") == 3);

    reply_t r = stage(h, "cand_a", "cell_counter_v2", IR_C2, IR_C1, 1, 7, 4, 1, "\"note\":\"staged\"");
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.candidate_id", "cand_a") && num(&r, "result.ran_ticks") == 1);
    EXPECT(r, num(&r, "result.tick") == 4 && num(&r, "result.cursor") == 7 && num(&r, "result.epoch") == 4);
    EXPECT(r, num(&r, "result.submissions") == 0 && flag(&r, "result.invariants"));
    EXPECT(r, is_str(&r, "result.state_type_hash", HS_COUNTER));
    EXPECT(r, strlen(str(&r, "result.state_digest")) == 64 &&
              strlen(str(&r, "result.output_digest")) == 64);
    drop(&r);
    /* The active generation, state, tick and grants did not move. */
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 1 && is_str(&r, "result.ir_hash", IR_C1) && num(&r, "result.tick") == 3);
    drop(&r);
    CHECK(state_i64(h, "count") == 3 && zorn_host_tick_count(h) == 3);


    r = stage(h, "cand_stale", "cell_counter_v2", IR_C2, IR_C1, 1, 0, 0, 9, NULL);
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    r = stage(h, "cand_denied", "cell_counter_clock", IR_CK, IR_C1, 0, 0, 0, 1, NULL);
    expect_error(&r, "E_CAP_NOT_GRANTED");
    drop(&r);

    /* Publish rechecks every pinned identity before anything moves. */
    r = publish(h, "cand_a", IR_C1, 8, 4, "k1");
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    r = publish(h, "cand_a", IR_C1, 7, 5, "k1");
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    CHECK(state_i64(h, "count") == 3);

    r = publish(h, "cand_a", IR_C1, 7, 4, "k1");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.old_gen") == 1 && num(&r, "result.new_gen") == 2 &&
              num(&r, "result.generation") == 2 && !flag(&r, "result.replayed"));
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C2) && num(&r, "result.ran_ticks") == 1);
    drop(&r);
    /* The candidate was cloned at tick 3 and ran one trial step: count 3 + 2. */
    CHECK(state_i64(h, "count") == 5 && zorn_host_tick_count(h) == 4);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C2) && num(&r, "result.generation") == 2);
    drop(&r);

    /* The same idempotency key replays the receipt and submits no second scene. */
    r = publish(h, "cand_a", IR_C1, 7, 4, "k1");
    expect_ok(&r);
    EXPECT(r, flag(&r, "result.replayed") && num(&r, "result.new_gen") == 2);
    drop(&r);
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 2);
    drop(&r);
    CHECK(state_i64(h, "count") == 5);

    /* Abort releases a retained candidate and records the attempt. */
    r = stage(h, "cand_b", "cell_counter_v3", IR_C3, IR_C2, 0, 9, 5, 2, NULL);
    expect_ok(&r);
    drop(&r);
    r = call(h, "abort", "{\"candidate_id\":\"cand_b\"}");
    expect_ok(&r);
    EXPECT(r, flag(&r, "result.released"));
    drop(&r);
    r = publish(h, "cand_b", IR_C2, 9, 5, "k2");
    expect_error(&r, "E_CANDIDATE_UNKNOWN");
    drop(&r);
    size_t entries = 0;
    const zorn_host_history_entry_t *history = zorn_host_history(h, &entries);
    CHECK(entries >= 1 && strcmp(history[entries - 1].status, "rejected") == 0 &&
          strcmp(history[entries - 1].error, "E_ABORTED") == 0);
    CHECK(state_i64(h, "count") == 5);

    stop(&l);

    /* A trial trap (a language trap, no native signal) rejects the candidate and
     * leaves the active generation running. */
    live_host_t f = start_default("cell_flock_v1");
    r = stage(f.h, "cand_fault", "cell_flock_leak", IR_F7, IR_F1, 1, 0, 0, 1, NULL);
    expect_error(&r, "E_TRIAL_TRAP");
    EXPECT(r, is_str(&r, "error.details.fault.phase", "trial"));
    drop(&r);
    r = inspect(f.h);
    EXPECT(r, is_str(&r, "result.status", "running") && num(&r, "result.generation") == 1);
    drop(&r);
    CHECK(state_i64(f.h, "count") == 0);

    /* A migrating candidate keeps the old state and type gate until publish. */
    r = stage(f.h, "cand_mig", "cell_flock_v2", IR_F2, IR_F1, 1, 3, 8, 1, NULL);
    expect_ok(&r);
    EXPECT(r, is_str(&r, "result.state_type_hash", HS_FLOCK2) && num(&r, "result.ran_ticks") == 1);
    drop(&r);
    r = inspect(f.h);
    EXPECT(r, is_str(&r, "result.state_type_hash", HS_FLOCK1) && num(&r, "result.generation") == 1);
    drop(&r);
    r = publish(f.h, "cand_mig", IR_F1, 3, 8, "mk");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.old_gen") == 1 && num(&r, "result.new_gen") == 2 &&
              is_str(&r, "result.ir_hash", IR_F2));
    drop(&r);
    r = inspect(f.h);
    EXPECT(r, is_str(&r, "result.state_type_hash", HS_FLOCK2) && is_str(&r, "result.status", "running"));
    drop(&r);
    stop(&f);
}

/* ---- 4. Gates reject before touching state ---------------------------------- */

typedef struct gate_case {
    const char *fixture, *ir, *base, *extra, *code;
} gate_case_t;

static void expect_untouched(zorn_host_t *h, const char *before, uint64_t gen, uint32_t grants)
{
    char *now = state_text(h);
    CHECK(strcmp(before, now) == 0);
    free(now);
    reply_t r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == (int64_t)gen && is_str(&r, "result.status", "running"));
    EXPECT(r, count(&r, "result.caps.granted") == grants);
    drop(&r);
}

static void test_gates(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.grants_set = true; /* grant nothing */
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    const gate_case_t cases[] = {
        {"cell_nosymbol", IR_C2, IR_C1, NULL, "E_LOAD_FAILED"},
        {"cell_missing_file", IR_C2, IR_C1, NULL, "E_LOAD_FAILED"},
        {"cell_counter_badabi", IR_CA, IR_C1, NULL, "E_ABI_MISMATCH"},
        {"cell_counter_badsize", IR_CZ, IR_C1, NULL, "E_ABI_MISMATCH"},
        {"cell_counter_other", IR_CO, IR_C1, NULL, "E_CELL_MISMATCH"},
        {"cell_counter_v2", IR_C3, IR_C1, NULL, "E_BUNDLE_MISMATCH"},
        {"cell_counter_v2", IR_C2, IR_C3, NULL, "E_PATCH_STALE_BASE"},
        {"cell_counter_stale", IR_C4, IR_C1, NULL, "E_PATCH_STALE_BASE"},
        {"cell_counter_nobase", IR_C8, IR_C1, NULL, "E_PATCH_STALE_BASE"},
        {"cell_counter_wide", IR_C5, IR_C1, NULL, "E_STATE_HASH_MISMATCH"},
        {"cell_counter_migfrom", IR_C7, IR_C1, NULL, "E_STATE_HASH_MISMATCH"},
        /* A same-schema repair with a wrong source hash: its migrate traps if invoked. */
        {"cell_counter_repair_badhash", IR_C1, IR_C1, NULL, "E_STATE_HASH_MISMATCH"},
        {"cell_counter_noimport", IR_CX, IR_C1, NULL, "E_IMPORT_UNAVAILABLE"},
        {"cell_counter_clock", IR_CK, IR_C1, NULL, "E_CAP_NOT_GRANTED"},
        {"cell_counter_clockcap", IR_CK2, IR_C1, NULL, "E_CAP_NOT_GRANTED"},
        {"cell_counter_v2", IR_C2, IR_C1, "\"snapshot\":\"none\"", "E_BAD_REQUEST"},
        /* A pinned base from another generation (A92), checked before loading the bundle. */
        {"cell_counter_v2", IR_C2, IR_C1, "\"base_generation\":5", "E_PATCH_STALE_BASE"},
        {"cell_counter_invtrap", IR_C6, IR_C1, NULL, "E_INVARIANT_VIOLATION"},
        {"cell_counter_badtype", IR_CT, IR_C1, NULL, "E_LOAD_FAILED"},
    };
    size_t entries = 1;
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        const gate_case_t *c = &cases[i];
        reply_t r = patch(h, c->fixture, c->ir, c->base, c->extra);
        expect_error(&r, c->code);
        EXPECT(r, !flag(&r, "error.details.rolled_back"));
        if (strcmp(c->fixture, "cell_counter_clock") == 0 || strcmp(c->fixture, "cell_counter_clockcap") == 0)
            EXPECT(r, is_str(&r, "error.details.cap", "clock"));
        if (strcmp(c->fixture, "cell_counter_invtrap") == 0) {
            EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_DIV_ZERO"));
            EXPECT(r, is_str(&r, "error.details.fault.kind", "invariant"));
            EXPECT(r, is_str(&r, "error.details.fault.invariant", "100 / (state.step_size - 1) > 0"));
        }
        if (strcmp(c->code, "E_STATE_HASH_MISMATCH") == 0)
            EXPECT(r, is_str(&r, "error.details.active_state_type_hash", HS_COUNTER));
        if (strcmp(c->fixture, "cell_counter_badtype") == 0) {
            EXPECT(r, is_str(&r, "error.message",
                             "malformed descriptor: type 3: payload enum variant is not at the payload offset"));
            EXPECT(r, num(&r, "error.details.type_index") == 3);
        }
        drop(&r);
        char want[128];
        snprintf(want, sizeof(want), "patch:rejected:null:%s", c->code);
        EXPECT_LAST(h, want);
        entries++;
        expect_untouched(h, before, 1, 0);
    }
    CHECK(rec_count("ev:activate") == 0 && rec_count("oncommit:patch") == 0);
    CHECK(zorn_host_images_loaded(h) == 1 && dir_entries(l.gen_dir) == 1);
    reply_t r = call(h, "history", NULL);
    EXPECT(r, count(&r, "result.entries") == entries);
    drop(&r);

    /* Requests refused before loading are not attempts. */
    r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"grant\":[\"network\"]");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);
    r = call(h, "patch", "{\"so_path\":\"x\"}");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);

    /* Repair one field and retry: the same artifact with the capability granted. */
    r = patch(h, "cell_counter_clock", IR_CK, IR_C1, "\"grant\":[\"clock\"],\"probation_ticks\":0");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.new_gen") == 2);
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.caps.granted[0]", "clock") && is_str(&r, "result.ir_hash", IR_CK));
    drop(&r);
    r = call(h, "history", NULL);
    /* The committed retry is the last entry, after one rejection per gate case. */
    char grant_path[64], gen_path[64];
    snprintf(grant_path, sizeof(grant_path), "result.entries[%zu].grant[0]", entries);
    snprintf(gen_path, sizeof(gen_path), "result.entries[%zu].gen", entries);
    EXPECT(r, count(&r, "result.entries") == entries + 1);
    EXPECT(r, is_str(&r, grant_path, "clock") && num(&r, gen_path) == 2);
    drop(&r);
    free(before);
    stop(&l);

    /* Declared-only capability, then the same retry. */
    l = start(&cfg, "cell_counter_v1");
    r = patch(l.h, "cell_counter_clockcap", IR_CK2, IR_C1, "\"grant\":[\"clock\"]");
    expect_ok(&r);
    drop(&r);
    stop(&l);
}

/* ---- 4. Migration failures leave the old generation running ---------------- */

static void test_migration_failures(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    reply_t r = patch(h, "cell_flock_migtrap", IR_F3, IR_F1, NULL);
    expect_error(&r, "E_MIGRATION_TRAP");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.trap", "TRAP_UNWRAP_NONE"));
    EXPECT(r, is_str(&r, "error.details.fault.function", "migrate FlockState"));
    EXPECT(r, is_str(&r, "error.details.fault.expr", "unwrap(None)") && num(&r, "error.details.fault.line") == 34);
    drop(&r);
    expect_untouched(h, before, 1, 0);
    r = patch(h, "cell_flock_migslow", IR_F4, IR_F1, "\"deadline_ms\":30");
    expect_error(&r, "E_MIGRATION_TIMEOUT");
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE") && !flag(&r, "error.details.rolled_back"));
    drop(&r);
    expect_untouched(h, before, 1, 0);
    r = patch(h, "cell_flock_miginv", IR_F5, IR_F1, NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.total >= 0"));
    EXPECT(r, num(&r, "error.details.fault.invariant_index") == 1 && !flag(&r, "error.details.rolled_back"));
    drop(&r);
    expect_untouched(h, before, 1, 0);
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 3 && zorn_host_images_loaded(h) == 1);
    EXPECT_LAST(h, "patch:rejected:null:E_INVARIANT_VIOLATION");
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    free(before);
    stop(&l);
}

static void test_phase_trace(void)
{
    live_host_t l = start_default("cell_flock_v1");
    const char *old = getenv("ZORN_PHASE_TRACE");
    char *saved = old ? strdup(old) : NULL;
    CHECK(!old || saved);
    FILE *capture = tmpfile();
    CHECK(capture);
    int saved_stderr = dup(STDERR_FILENO);
    CHECK(saved_stderr >= 0 && fflush(stderr) == 0 && dup2(fileno(capture), STDERR_FILENO) >= 0);

    CHECK(setenv("ZORN_PHASE_TRACE", "0", 1) == 0);
    reply_t r = patch(l.h, "cell_flock_migtrap", IR_F3, IR_F1, NULL);
    expect_error(&r, "E_MIGRATION_TRAP");
    drop(&r);
    CHECK(setenv("ZORN_PHASE_TRACE", "1", 1) == 0);
    r = patch(l.h, "cell_flock_migtrap", IR_F3, IR_F1, NULL);
    expect_error(&r, "E_MIGRATION_TRAP");
    drop(&r);
    r = patch(l.h, "cell_flock_v2trap", IR_FC, IR_F1, "\"probation_ticks\":2");
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);

    CHECK(fflush(stderr) == 0 && dup2(saved_stderr, STDERR_FILENO) >= 0 && close(saved_stderr) == 0);
    if (saved) {
        CHECK(setenv("ZORN_PHASE_TRACE", saved, 1) == 0);
        free(saved);
    } else {
        CHECK(unsetenv("ZORN_PHASE_TRACE") == 0);
    }
    rewind(capture);
    const char *hashes[] = {IR_F3, IR_FC};
    for (size_t i = 0; i < 2; i++) {
        char line[512];
        CHECK(fgets(line, sizeof(line), capture));
        CHECK(strncmp(line, "ZORN_PHASE ", 11) == 0);
        reply_t event = {0};
        event.text = line + 11;
        CHECK(zorn_json_parse(&event.doc, event.text, strlen(event.text), NULL));
        event.root = zorn_json_root(&event.doc);
        CHECK(is_str(&event, "phase", "migration") && flag(&event, "ok") == (i == 1));
        CHECK(is_str(&event, "base_ir_hash", IR_F1) && is_str(&event, "ir_hash", hashes[i]));
        CHECK(num(&event, "start_ns") > 0 && num(&event, "end_ns") >= num(&event, "start_ns"));
        zorn_json_doc_destroy(&event.doc);
    }
    CHECK(fgetc(capture) == EOF && fclose(capture) == 0);
    stop(&l);
}

/* ---- 5. Probation failures roll back ---------------------------------------- */

static void test_probation(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    const struct { const char *fixture, *ir, *extra, *code, *trap; } cases[] = {
        {"cell_flock_ptrap", IR_FA, NULL, "E_PROBATION_TRAP", "TRAP_ASSERT"},
        {"cell_flock_pspin", IR_FB, "\"deadline_ms\":30", "E_PROBATION_TIMEOUT", "TRAP_DEADLINE"},
        {"cell_flock_neg", IR_F9, NULL, "E_INVARIANT_VIOLATION", NULL},
        {"cell_flock_v2trap", IR_FC, "\"probation_ticks\":2", "E_PROBATION_TRAP", "TRAP_ASSERT"},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        reply_t r = patch(h, cases[i].fixture, cases[i].ir, IR_F1, cases[i].extra);
        expect_error(&r, cases[i].code);
        EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
        if (cases[i].trap) EXPECT(r, is_str(&r, "error.details.fault.trap", cases[i].trap));
        else EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.count >= 0"));
        drop(&r);
        char want[128];
        snprintf(want, sizeof(want), "patch:rolled_back:%zu:%s", i + 2, cases[i].code);
        EXPECT_LAST(h, want);
        expect_untouched(h, before, 1, 0);
        CHECK(zorn_host_tick_count(h) == 2 && zorn_domain_count(zorn_host_live_domain(h)) == 3);
        CHECK(zorn_host_images_loaded(h) == 1);
    }
    reply_t r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 0 && is_str(&r, "result.state_type_hash", HS_FLOCK1));
    drop(&r);
    /* Failed attempts keep their numbers. */
    r = patch(h, "cell_flock_v2", IR_F2, IR_F1, NULL);
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 6 && num(&r, "result.old_gen") == 1);
    drop(&r);
    free(before);
    stop(&l);

    /* An immediate log line from a failed probation step stays published. */
    nevents = 0;
    l = start_default("cell_counter_log");
    r = patch(l.h, "cell_counter_logtrap", IR_CL2, IR_CL, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    CHECK(rec_count("log:probation-log") == 1);
    stop(&l);
}

/* ---- Log delivery at the guarded activation boundary (§8.5) ------------------ */

typedef struct log_watch {
    zorn_host_t *h;
    size_t seen; /* sink calls observed while the step was still running */
    bool hit;
} log_watch_t;

/* Once the step has run for 50 ms, sample the sink, then interrupt the step. */
static void *watch_then_interrupt(void *arg)
{
    log_watch_t *w = arg;
    while (!zorn_host_step_started_ns(w->h)) sleep_ms(1);
    sleep_ms(50);
    w->seen = atomic_load(&log_lines);
    w->hit = zorn_guard_request(zorn_host_guard(w->h), ZORN_POLL_INTERRUPT);
    return NULL;
}

/* The fixture burst: lines burst-00 .. burst-14 in order, then exactly one loss
 * line for burst-15 .. burst-19 and the tail. Returns the loss line's index. */
static long expect_burst(void)
{
    long at = rec_find("log:burst-00", 0);
    CHECK(at >= 0);
    for (int i = 0; i < 15; i++) {
        char want[32];
        snprintf(want, sizeof want, "log:burst-%02dzzz", i);
        if (rec_find(want, (size_t)at + (size_t)i) != at + i) { dump_events(); FAIL("missing %s", want); }
    }
    const long loss = at + 15;
    CHECK((size_t)loss < nevents && strcmp(events[loss], "log:zorn: 6 log records dropped") == 0);
    CHECK(rec_count("log:burst-") == 15 && rec_count("log:zorn:") == 1);
    return loss;
}

static void test_log_boundary(void)
{
    /* Not visible while the activation runs; delivered when the interrupt stops
     * it, before the host parks the cell. */
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_counter_logspin");
    nevents = 0;
    const size_t before = atomic_load(&log_lines);
    log_watch_t w = {l.h, 0, false};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, watch_then_interrupt, &w) == 0);
    ticks(l.h, 1);
    CHECK(pthread_join(thread, NULL) == 0 && w.hit);
    CHECK(w.seen == before && atomic_load(&log_lines) == before + 1);
    const long line = rec_find("log:spin-log", 0), parked = rec_find("ev:status:parked", 0);
    if (line < 0 || parked < line) { dump_events(); FAIL("log line not delivered before parking"); }
    reply_t r = inspect(l.h);
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_INTERRUPT") &&
                  num(&r, "result.timing.last_step_ns") >= 50 * 1000000LL);
    drop(&r);
    stop(&l);

    /* Overflow on an ordinary return: a gap-free prefix, one loss line; the next
     * activation (destroy) starts with an empty buffer. */
    config(&cfg);
    l = start(&cfg, "cell_counter_logburst");
    nevents = 0;
    ticks(l.h, 1);
    r = inspect(l.h);
    EXPECT(r, is_str(&r, "result.status", "running") && num(&r, "result.tick") == 1);
    drop(&r);
    long loss = expect_burst();
    CHECK(nevents == (size_t)loss + 1);
    stop(&l);
    CHECK(nevents == (size_t)loss + 2 && strcmp(events[loss + 1], "log:destroy") == 0);

    /* Overflow in a failed probation step: the same prefix and loss line, delivered
     * before the rollback is recorded; rollback retracts nothing. */
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    l = start(&cfg, "cell_counter_log");
    nevents = 0;
    r = patch(l.h, "cell_counter_logbursttrap", IR_CL5, IR_CL, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back"));
    drop(&r);
    loss = expect_burst();
    const long rolled = rec_find("ev:hist:patch:rolled_back", 0);
    if (rolled <= loss) { dump_events(); FAIL("rollback recorded before the log lines"); }
    stop(&l);
    CHECK(rec_count("log:burst-") == 15 && rec_count("log:zorn:") == 1 && rec_count("log:destroy") == 1);
}

/* ---- 6. Snapshot none --------------------------------------------------------- */

static void test_snapshot_none(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 4);
    reply_t r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"snapshot\":\"none\",\"probation_ticks\":1");
    expect_error(&r, "E_BAD_REQUEST");
    EXPECT(r, !flag(&r, "error.details.rolled_back"));
    drop(&r);
    CHECK(zorn_host_generation(h) == 1 && state_i64(h, "count") == 4);
    r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"snapshot\":\"none\",\"probation_ticks\":0");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 2 && num(&r, "result.probation_ticks") == 0);
    drop(&r);
    CHECK(state_i64(h, "count") == 4 && zorn_host_tick_count(h) == 4);
    r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 0 && !flag(&r, "result.history.ring[0].snapshot"));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 6);
    stop(&l);
}

/* ---- 7. Parking --------------------------------------------------------------- */

static bool clone_with_count(zorn_host_t *h, int64_t value)
{
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(h);
    const zorn_type_desc_t *t = &d->types[d->state_type];
    zorn_domain_t *domain = zorn_domain_create(0);
    void *state = zorn_domain_alloc(domain, t->size, t->align);
    CHECK(domain && state && zorn_reflect_clone(d->types, d->state_type, zorn_host_live_state(h), state, domain));
    for (uint32_t i = 0; i < t->count; i++)
        if (strcmp(t->fields[i].name, "count") == 0)
            memcpy((unsigned char *)state + t->fields[i].offset, &value, sizeof(value));
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    return zorn_host_replace_state(h, state, domain, &err);
}

static void test_park(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    size_t blocks = zorn_domain_count(zorn_host_live_domain(h));
    size_t bytes = zorn_domain_bytes(zorn_host_live_domain(h));
    CHECK(blocks == 3);
    ticks(h, 1);
    /* The step's local arena is reclaimed; the state is left as the trap found it. */
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == blocks && zorn_domain_bytes(zorn_host_live_domain(h)) == bytes);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && rec_count("ev:status:parked") == 1);
    reply_t r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.kind", "trap"));
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_INDEX_OOB"));
    EXPECT(r, is_str(&r, "result.last_fault.function", "flock.step"));
    EXPECT(r, num(&r, "result.last_fault.line") == 23 && num(&r, "result.last_fault.column") == 13);
    EXPECT(r, is_str(&r, "result.last_fault.expr", "probe[9]") && num(&r, "result.last_fault.gen") == 2);
    EXPECT(r, num(&r, "result.last_fault.tick") == 1 && !flag(&r, "result.last_fault.tainted"));
    drop(&r);
    CHECK(state_i64(h, "count") == 2);
    ticks(h, 3);
    CHECK(zorn_host_tick_count(h) == 1 && state_i64(h, "count") == 2);
    r = patch(h, "cell_flock_fixed", IR_F8, IR_F7, NULL);
    expect_ok(&r);
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING); /* a successful patch resumes */
    CHECK(state_i64(h, "count") == 12 && rec_count("ev:status:running") == 1);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 22);
    stop(&l);

    /* resume refuses while invariants fail and works after a repair */
    config(&cfg);
    cfg.check_invariants = 1;
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.kind", "invariant"));
    EXPECT(r, is_str(&r, "result.last_fault.invariant", "state.count >= 0"));
    drop(&r);
    r = call(h, "resume", NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, is_str(&r, "error.details.fault.phase", "resume"));
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED);
    CHECK(clone_with_count(h, 5) && zorn_host_dirty_since_parent(h));
    r = call(h, "resume", NULL);
    EXPECT(r, ok(&r) && is_str(&r, "result.status", "running"));
    drop(&r);
    CHECK(state_i64(h, "count") == 5);
    stop(&l);
}

/* ---- 8. On-fault policies ---------------------------------------------------- */

static void test_on_fault(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.on_fault = ZORN_ON_FAULT_EXIT;
    live_host_t l = start(&cfg, "cell_flock_v1");
    patch_ok(l.h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    int status = -1;
    CHECK(!zorn_host_should_exit(l.h, &status));
    ticks(l.h, 1);
    CHECK(zorn_host_should_exit(l.h, &status) && status == ZORN_HOST_EXIT_FAULT);
    CHECK(zorn_host_status(l.h) == ZORN_HOST_PARKED);
    stop(&l);

    reset_recorder();
    config(&cfg);
    cfg.on_fault = ZORN_ON_FAULT_RESTORE;
    cfg.check_invariants = 2;
    cfg.store.fault_restore = st_fault_restore;
    zorn_host_config_add_observer(&cfg, &recorder);
    l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    /* The first invalid step is unchecked, so the fault occurs after the snapshot tick. */
    ticks(h, 1);
    CHECK(zorn_host_generation(h) == 2 && zorn_host_tick_count(h) == 3 && state_i64(h, "count") == -1);
    ticks(h, 1);
    reply_t r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "running") && num(&r, "result.generation") == 3);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && num(&r, "result.tick") == 2);
    EXPECT(r, is_str(&r, "result.last_fault.kind", "invariant"));
    EXPECT(r, num(&r, "result.last_fault.gen") == 2 && num(&r, "result.last_fault.tick") == 4);
    /* The faulted state is not kept as a snapshot; the restored one stays retained. */
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    drop(&r);
    CHECK(state_i64(h, "count") == 2 && rec_count("fault_restore") == 0);
    EXPECT_LAST(h, "rollback:active:3:-");
    r = call(h, "history", NULL);
    EXPECT(r, is_str(&r, "result.entries[2].note", "on-fault restore"));
    EXPECT(r, is_str(&r, "result.entries[2].mode", "snapshot") && num(&r, "result.entries[2].target_gen") == 1);
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    stop(&l);

    /* Without a retained snapshot: the store fallback, then park. */
    nevents = 0;
    l = start(&cfg, "cell_flock_v1");
    patch_ok(l.h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0,\"snapshot\":\"none\"");
    ticks(l.h, 1);
    CHECK(zorn_host_status(l.h) == ZORN_HOST_PARKED && rec_count("fault_restore") == 1);
    stop(&l);
}

/* ---- 9. Rollback ------------------------------------------------------------- */

static void test_rollback(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 3);
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    ticks(h, 2);
    CHECK(state_i64(h, "count") == 7 && zorn_host_tick_count(h) == 5);

    /* An explicit generation 0 names no retained generation (generations start at 1); only
     * omission selects the default target gen 1, which is retained and runs other code. */
    reply_t r = inspect(h);
    int64_t entries = num(&r, "result.history.entries");
    drop(&r);
    static const char *const zero[] = {"{\"generation\":0}", "{\"generation\":0,\"mode\":\"code\"}",
                                       "{\"generation\":0,\"mode\":\"snapshot\"}"};
    for (size_t i = 0; i < sizeof(zero) / sizeof(zero[0]); i++) {
        r = call(h, "rollback", zero[i]);
        expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
        EXPECT(r, num(&r, "error.details.generation") == 0);
        drop(&r);
        CHECK(state_i64(h, "count") == 7 && zorn_host_tick_count(h) == 5 && zorn_host_generation(h) == 2);
        r = inspect(h);
        EXPECT(r, is_str(&r, "result.ir_hash", IR_C2) && num(&r, "result.history.entries") == entries);
        drop(&r);
        EXPECT_LAST(h, "patch:active:2:-");
    }

    r = call(h, "rollback", NULL); /* code mode: the current state continues */
    expect_ok(&r);
    EXPECT(r, num(&r, "result.old_gen") == 2 && num(&r, "result.new_gen") == 3);
    EXPECT(r, num(&r, "result.target_gen") == 1 && is_str(&r, "result.mode", "code"));
    EXPECT(r, num(&r, "result.probation_ticks") == 1);
    EXPECT(r, at(&r, "result.discarded_ticks") == NULL);
    drop(&r);
    CHECK(state_i64(h, "count") == 8 && zorn_host_tick_count(h) == 6); /* one probation step of v1 */
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && count(&r, "result.memory.snapshots") == 1);
    EXPECT(r, num(&r, "result.memory.snapshots[0].gen") == 2);
    drop(&r);
    ticks(h, 2);

    /* snapshot mode: code and state of gen 2 when it was superseded (tick 5, count 7) */
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"probation_ticks\":0}");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.target_gen") == 2 && num(&r, "result.discarded_ticks") == 3);
    EXPECT(r, num(&r, "result.new_gen") == 4 && is_str(&r, "result.mode", "snapshot"));
    EXPECT(r, num(&r, "result.probation_ticks") == 0);
    drop(&r);
    CHECK(state_i64(h, "count") == 7 && zorn_host_tick_count(h) == 5);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C2));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 9);
    EXPECT_LAST(h, "rollback:active:4:-");

    r = call(h, "rollback", "{\"generation\":1,\"mode\":\"snapshot\"}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "rollback", "{\"generation\":99}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "rollback", "{\"generation\":4}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"sideways\"}");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);

    /* Gen 3's snapshot is v1 at tick 8, count 10, ahead of the live tick. */
    CHECK(zorn_host_tick_count(h) == 6);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"probation_ticks\":2}");
    EXPECT(r, ok(&r) && num(&r, "result.probation_ticks") == 2);
    EXPECT(r, num(&r, "result.target_gen") == 3 && num(&r, "result.discarded_ticks") == 0);
    drop(&r);
    CHECK(state_i64(h, "count") == 12 && zorn_host_tick_count(h) == 10);
    r = call(h, "rollback", "{\"mode\":\"code\",\"probation_ticks\":2}");
    EXPECT(r, ok(&r) && num(&r, "result.probation_ticks") == 2);
    drop(&r);
    CHECK(state_i64(h, "count") == 16 && zorn_host_tick_count(h) == 12);
    stop(&l);

    l = start_default("cell_flock_v1");
    h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_flock_v2", IR_F2, IR_F1, NULL);
    r = call(h, "rollback", NULL);
    expect_error(&r, "E_ROLLBACK_NEEDS_MIGRATION");
    drop(&r);
    CHECK(zorn_host_generation(h) == 2);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1}");
    EXPECT(r, ok(&r) && num(&r, "result.discarded_ticks") == 1);
    EXPECT(r, num(&r, "result.probation_ticks") == 1 && zorn_host_tick_count(h) == 3);
    drop(&r);
    r = call(h, "state", NULL);
    EXPECT(r, is_str(&r, "result.type_hash", HS_FLOCK1) && num(&r, "result.value.count") == 3);
    drop(&r);

    /* A rollback whose target traps in probation is itself rolled back (DESIGN.md §7.6):
     * the pre-rollback state and code stay, and the consumed generation is recorded. */
    patch_ok(h, "cell_flock_ptrap", IR_FA, IR_F1, "\"probation_ticks\":0"); /* gen 4 */
    r = call(h, "rollback", "{\"generation\":3}");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 5);
    drop(&r);
    int64_t before = state_i64(h, "count");
    uint64_t tick = zorn_host_tick_count(h);
    r = call(h, "rollback", "{\"generation\":4}");
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_ASSERT"));
    drop(&r);
    CHECK(state_i64(h, "count") == before && zorn_host_tick_count(h) == tick);
    CHECK(zorn_host_generation(h) == 5 && zorn_host_status(h) == ZORN_HOST_RUNNING);
    EXPECT_LAST(h, "rollback:rolled_back:6:E_PROBATION_TRAP");
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") > before);
    stop(&l);
}

/* ---- 10. History and ring eviction ------------------------------------------- */

static void test_history(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    for (int i = 0; i < 10; i++) {
        ticks(h, 1);
        patch_ok(h, "cell_counter_repair", IR_C1, IR_C1, "\"probation_ticks\":0");
        CHECK(zorn_host_images_loaded(h) == (size_t)(i < 8 ? i + 2 : 9));
        CHECK(dir_entries(l.gen_dir) == zorn_host_images_loaded(h));
    }
    CHECK(zorn_host_generation(h) == 11 && state_i64(h, "count") == 1010);
    reply_t r = inspect(h);
    EXPECT(r, count(&r, "result.history.ring") == 8 && num(&r, "result.history.ring[0].gen") == 3);
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 10);
    drop(&r);
    /* Every superseded generation runs the same program: no default target. */
    r = call(h, "rollback", NULL);
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "rollback", "{\"generation\":2}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE"); /* evicted */
    drop(&r);
    r = patch(h, "cell_counter_repair_badhash", IR_C1, IR_C1, NULL);
    expect_error(&r, "E_STATE_HASH_MISMATCH");
    drop(&r);
    r = call(h, "rollback", "{\"generation\":5,\"probation_ticks\":0}");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 12);
    EXPECT(r, num(&r, "result.probation_ticks") == 0);
    drop(&r);
    CHECK(state_i64(h, "count") == 1010 && zorn_host_tick_count(h) == 10);
    CHECK(zorn_host_images_loaded(h) == 8); /* gen 12 shares the image of gen 5 */

    r = call(h, "history", NULL);
    expect_ok(&r);
    EXPECT(r, count(&r, "result.entries") == 13);
    int64_t prev = 0;
    for (size_t i = 0; i < 13; i++) {
        char path[64];
        snprintf(path, sizeof(path), "result.entries[%zu].seq", i);
        EXPECT(r, num(&r, path) > prev);
        prev = num(&r, path);
    }
    EXPECT(r, is_str(&r, "result.entries[0].kind", "start") && is_null(&r, "result.entries[0].parent_gen"));
    EXPECT(r, is_str(&r, "result.entries[0].status", "superseded"));
    EXPECT(r, is_str(&r, "result.entries[10].status", "superseded") && num(&r, "result.entries[10].gen") == 11);
    EXPECT(r, is_str(&r, "result.entries[11].status", "rejected") && is_null(&r, "result.entries[11].gen"));
    EXPECT(r, is_str(&r, "result.entries[12].kind", "rollback") && num(&r, "result.entries[12].parent_gen") == 11);
    EXPECT(r, num(&r, "result.entries[12].target_gen") == 5 && is_str(&r, "result.entries[12].status", "active"));
    drop(&r);
    stop(&l);
}

/* ---- 11. Loading safety ------------------------------------------------------- */

static void test_loading_safety(void)
{
    char *work = new_dir("bundles");
    char a[700], p[700];
    snprintf(a, sizeof(a), "%s/a.so", work);
    snprintf(p, sizeof(p), "%s/p.so", work);
    copy_bytes(fx("cell_counter_v1"), a, false);
    zorn_host_config_t cfg;
    config(&cfg);
    live_host_t l = start_at(&cfg, a);
    zorn_host_t *h = l.h;
    ticks(h, 2);
    copy_bytes(fx("cell_counter_v3"), a, true); /* rewrite the original in place */
    ticks(h, 2);
    CHECK(state_i64(h, "count") == 4);
    copy_bytes(fx("cell_counter_v2"), p, false);
    reply_t r = patch_at(h, p, IR_C2, IR_C1, "\"probation_ticks\":0");
    expect_ok(&r);
    drop(&r);
    copy_bytes(fx("cell_counter_v3"), p, true); /* a different bundle under a used path */
    r = patch_at(h, p, IR_C3, IR_C2, "\"probation_ticks\":0");
    expect_ok(&r);
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C3));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 7);
    stop(&l);
    CHECK(unlink(a) == 0 && unlink(p) == 0 && rmdir(work) == 0);
    free(work);
}

/* ---- dt ------------------------------------------------------------------------ */

static void test_dt(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.dt_mode = ZORN_DT_MEASURED;
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    CHECK(state_f64(h, "last_dt") == 0.016); /* no previous step: nominal */
    sleep_ms(30);
    ticks(h, 1);
    double dt = state_f64(h, "last_dt");
    CHECK(dt >= 0.030 && dt < 0.160);
    sleep_ms(250);
    ticks(h, 1);
    CHECK(state_f64(h, "last_dt") == 0.16); /* clamped to 10 x nominal */
    sleep_ms(250);
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, NULL);
    CHECK(state_f64(h, "last_dt") == 0.016); /* probation: nominal */
    call_ok(h, "pause", NULL);
    sleep_ms(50);
    call_ok(h, "tick", NULL);
    CHECK(state_f64(h, "last_dt") == 0.016); /* single steps: nominal */
    reply_t r = inspect(h);
    EXPECT(r, is_str(&r, "result.timing.dt", "measured"));
    drop(&r);
    stop(&l);

    cfg.start_paused = true;
    for (int probation = 0; probation <= 1; probation++) {
        l = start(&cfg, "cell_counter_v1");
        if (probation)
            patch_ok(l.h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":1");
        else
            call_ok(l.h, "tick", NULL);
        sleep_ms(30);
        call_ok(l.h, "resume", NULL);
        ticks(l.h, 1);
        CHECK(zorn_host_tick_count(l.h) == 2 && state_f64(l.h, "last_dt") == 0.016);
        stop(&l);
    }

    l = start_default("cell_counter_v1");
    sleep_ms(40);
    ticks(l.h, 2);
    CHECK(state_f64(l.h, "last_dt") == 0.016);
    stop(&l);
}

/* ---- Start-up failures, shutdown, max ticks ----------------------------------- */

static void test_lifecycle(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    reply_t r = create_fails(&cfg, "cell_counter_inittrap");
    EXPECT(r, !flag(&r, "ok") && is_str(&r, "error.code", "E_INIT_FAILED"));
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_ASSERT") && is_str(&r, "error.details.fault.phase", "init"));
    drop(&r);
    config(&cfg);
    r = create_fails(&cfg, "cell_counter_initbad");
    EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.step_size > 0"));
    drop(&r);
    config(&cfg);
    r = create_fails(&cfg, NULL);
    EXPECT(r, is_str(&r, "error.code", "E_LOAD_FAILED"));
    drop(&r);
    {
        /* Non-regular source path (directory) must fail cleanly in copy_file. */
        config(&cfg);
        char *dir = new_dir("gen");
        cfg.gen_dir = dir;
        cfg.so_path = tmp_root;
        zorn_json_t err = {0};
        CHECK(zorn_host_create(&cfg, &err) == NULL);
        CHECK(zorn_json_data(&err) && strstr(zorn_json_data(&err), "\"E_LOAD_FAILED\""));
        zorn_json_destroy(&err);
        CHECK(dir_entries(dir) == 0 && rmdir(dir) == 0);
        free(dir);
    }
    config(&cfg);
    cfg.grants_set = true;
    r = create_fails(&cfg, "cell_counter_log");
    EXPECT(r, is_str(&r, "error.code", "E_CAP_NOT_GRANTED"));
    drop(&r);
    config(&cfg);
    cfg.gen_dir = "/";
    r = create_fails(&cfg, "cell_counter_v1");
    EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED"));
    drop(&r);

    /* max ticks */
    config(&cfg);
    cfg.max_ticks = 3;
    live_host_t l = start(&cfg, "cell_counter_v1");
    int status = -1;
    ticks(l.h, 2);
    CHECK(!zorn_host_should_exit(l.h, &status));
    ticks(l.h, 1);
    CHECK(zorn_host_should_exit(l.h, &status) && status == 0);
    ticks(l.h, 5);
    CHECK(zorn_host_tick_count(l.h) == 3);
    stop(&l);

    /* max ticks inside a paused tick batch: the batch stops at the limit (tk-18a66f) */
    config(&cfg);
    cfg.max_ticks = 3;
    cfg.start_paused = true;
    l = start(&cfg, "cell_counter_v1");
    r = call(l.h, "tick", "{\"count\":5}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 3 && num(&r, "result.tick") == 3);
    EXPECT(r, is_str(&r, "result.status", "paused"));
    drop(&r);
    CHECK(zorn_host_should_exit(l.h, &status) && status == 0);
    CHECK(zorn_host_tick_count(l.h) == 3 && state_i64(l.h, "ticks") == 3); /* no fourth step */
    r = call(l.h, "tick", "{\"count\":2}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 0 && num(&r, "result.tick") == 3);
    drop(&r);
    CHECK(state_i64(l.h, "ticks") == 3);
    stop(&l);

    /* ... and a batch that ends exactly on the limit runs every requested step */
    config(&cfg);
    cfg.max_ticks = 3;
    cfg.start_paused = true;
    l = start(&cfg, "cell_counter_v1");
    r = call(l.h, "tick", "{\"count\":2}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 2 && num(&r, "result.tick") == 2);
    drop(&r);
    CHECK(!zorn_host_should_exit(l.h, &status));
    r = call(l.h, "tick", "{\"count\":1}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 1 && num(&r, "result.tick") == 3);
    drop(&r);
    CHECK(zorn_host_should_exit(l.h, &status) && status == 0);
    CHECK(state_i64(l.h, "ticks") == 3);
    stop(&l);

    /* shutdown order: final checkpoint, then destroy once; never on a parked cell */
    reset_recorder();
    config(&cfg);
    cfg.store.before_destroy = st_before_destroy;
    l = start(&cfg, "cell_counter_log");
    ticks(l.h, 2);
    r = call(l.h, "shutdown", NULL);
    expect_ok(&r);
    drop(&r);
    CHECK(zorn_host_should_exit(l.h, &status) && status == 0);
    CHECK(rec_find("checkpoint", 0) == 0 && rec_find("log:destroy", 0) == 1 && nevents == 2);
    ticks(l.h, 2);
    CHECK(zorn_host_tick_count(l.h) == 2);
    r = call(l.h, "inspect", NULL);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    stop(&l);
    CHECK(nevents == 2); /* destroy does not run twice */

    nevents = 0;
    cfg.start_paused = true;
    l = start(&cfg, "cell_counter_log");
    CHECK(zorn_host_status(l.h) == ZORN_HOST_PAUSED && zorn_host_tick_count(l.h) == 0);
    ticks(l.h, 2);
    CHECK(zorn_host_tick_count(l.h) == 0);
    stop(&l); /* paused is an orderly state: destroy runs */
    CHECK(rec_count("checkpoint") == 1 && rec_count("log:destroy") == 1);

    nevents = 0;
    cfg.start_paused = false;
    l = start(&cfg, "cell_counter_log");
    patch_ok(l.h, "cell_counter_logtrap", IR_CL2, IR_CL, "\"probation_ticks\":0");
    ticks(l.h, 1);
    CHECK(zorn_host_status(l.h) == ZORN_HOST_PARKED);
    call_ok(l.h, "shutdown", NULL);
    CHECK(rec_count("checkpoint") == 1 && rec_count("log:destroy") == 0);
    stop(&l);
}

/* ---- 12. Tier 2 ---------------------------------------------------------------- */

static bool recommends_restart(const reply_t *r)
{
    const char *advice = str(r, "result.restart_advice");
    return flag(r, "result.tainted") && advice && strstr(advice, "restart");
}

static void test_tier2(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_counter_null", IR_CN, IR_C1, "\"probation_ticks\":0");
    ticks(h, 1);
    reply_t r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && flag(&r, "result.tainted"));
    EXPECT(r, recommends_restart(&r));
    EXPECT(r, is_str(&r, "result.last_fault.kind", "signal") && num(&r, "result.last_fault.signal") > 0);
    EXPECT(r, is_null(&r, "result.last_fault.site") && is_null(&r, "result.last_fault.function"));
    EXPECT(r, flag(&r, "result.last_fault.validation.valid") && flag(&r, "result.last_fault.tainted"));
    drop(&r);
    CHECK(state_i64(h, "count") == 3); /* the step had already advanced the counter */
    r = call(h, "rollback", NULL);
    EXPECT(r, ok(&r) && num(&r, "result.target_gen") == 1);
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 5);
    /* host.tainted: recovery clears neither the taint nor the restart advice. */
    r = inspect(h);
    EXPECT(r, recommends_restart(&r) && is_str(&r, "result.status", "running"));
    drop(&r);
    stop(&l);

    /* A step that never reaches a safepoint: the forced backstop, reported as a timeout. */
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.step_deadline_ms = 20;
    l = start(&cfg, "cell_counter_v1");
    patch_ok(l.h, "cell_counter_spin", IR_CS, IR_C1, "\"probation_ticks\":0");
    call_ok(l.h, "pause", NULL);
    zorn_guard_set_grace(zorn_host_guard(l.h), 20);
    r = call(l.h, "tick", NULL);
    expect_error(&r, "E_STEP_TIMEOUT");
    EXPECT(r, flag(&r, "error.details.fault.forced") && is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    EXPECT(r, is_str(&r, "error.details.fault.kind", "signal") && is_null(&r, "error.details.fault.site"));
    drop(&r);
    r = call(l.h, "state", NULL);
    expect_ok(&r);
    drop(&r);
    stop(&l);
}

/* ---- 13. Extension interface and commit participants --------------------------- */

static void m_echo(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    const char *word;
    if (!zorn_host_param_string(req, reply, "word", "none", &word)) return;
    zorn_json_t *j = zorn_host_reply_result(reply);
    CHECK(zorn_json_key(j, "word") && zorn_json_string(j, word) && zorn_json_key(j, "gen") &&
          zorn_json_u64(j, zorn_host_generation(host)) && zorn_json_key(j, "user") && zorn_json_bool(j, user != NULL));
}

static void test_invalid_state(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    /* A signal on probation must not quarantine the restored pre-patch clone. */
    reply_t r = patch(h, "cell_flock_invalid", IR_FD, IR_F1, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    CHECK(state_i64(h, "count") == 2);
    patch_ok(h, "cell_flock_invalid", IR_FD, IR_F1, "\"probation_ticks\":0");
    uint64_t damaged_gen = zorn_host_generation(h);
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && flag(&r, "result.tainted"));
    EXPECT(r, !flag(&r, "result.last_fault.validation.valid") &&
              is_str(&r, "result.last_fault.validation.reason", "invalid counts"));
    drop(&r);
    /* Exercise the extension dispatch used by units and checkpoints. */
    const char *extensions[] = {"eval", "exec", "call", "checkpoint"};
    for (size_t i = 0; i < sizeof(extensions) / sizeof(*extensions); i++)
        CHECK(zorn_host_register_method(h, extensions[i], m_echo, NULL));
    const char *blocked[] = {"resume", "tick", "state", "rollback", "eval", "exec", "call", "checkpoint"};
    for (size_t i = 0; i < sizeof(blocked) / sizeof(*blocked); i++) {
        r = call(h, blocked[i], NULL);
        expect_error(&r, "E_STATE_INVALID");
        drop(&r);
    }
    r = patch(h, "cell_flock_fixed", IR_F8, IR_FD, NULL);
    expect_error(&r, "E_STATE_INVALID");
    drop(&r);
    r = patch(h, "cell_flock_v2", IR_F2, IR_FD, NULL);
    expect_error(&r, "E_STATE_INVALID");
    drop(&r);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(!zorn_host_snapshot_take(h, &err) && strcmp(err.code, "E_STATE_INVALID") == 0);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":999}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "resume", NULL);
    expect_error(&r, "E_STATE_INVALID");
    drop(&r);
    call_ok(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1,\"probation_ticks\":0}");
    CHECK(state_i64(h, "count") == 2 && zorn_host_tainted(h));
    r = inspect(h);
    EXPECT(r, recommends_restart(&r));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":%llu}", (unsigned long long)damaged_gen);
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    stop(&l);
}

static bool load_state(void *user, zorn_host_t *host, zorn_host_recovery_t *out, zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    (void)err;
    rec("load_state");
    const zorn_type_desc_t *t = &out->desc->types[out->desc->state_type];
    out->domain = zorn_domain_create(0);
    out->state = zorn_domain_alloc(out->domain, t->size, t->align);
    int64_t fields[4] = {42, 1, 0, 9};
    memcpy(out->state, fields, sizeof(fields));
    static const char *const grants[] = {"log"};
    out->gen = 5;
    out->commit_seq = 9;
    out->tick = 77;
    out->next_gen = 8;
    out->next_seq = 20;
    out->grants = grants;
    out->grant_count = 1;
    out->grants_set = true;
    return true;
}

static void test_extension(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit};
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    /* root activation: reservation, vetoes, terminal participant, then observers */
    CHECK(rec_find("reserve:1", 0) == 0 && rec_find("oncommit:start:1", 0) == 1);
    CHECK(rec_find("store:start:gen1:seq1:parent0:target0:dirty0:prob0:grants0", 0) == 2);
    CHECK(rec_find("ev:hist:start:active:1", 0) == 3 && nevents == 4);

    int marker = 1;
    CHECK(zorn_host_register_method(h, "echo", m_echo, &marker));
    reply_t r = call(h, "echo", "{\"word\":\"hi\"}");
    EXPECT(r, ok(&r) && is_str(&r, "result.word", "hi") && num(&r, "result.gen") == 1 && flag(&r, "result.user"));
    drop(&r);
    r = raw(h, "{\"v\":1,\"id\":\"ext\",\"method\":\"echo\\u0000suffix\"}");
    expect_error(&r, "E_BAD_REQUEST");
    drop(&r);

    CHECK(zorn_host_register_method(h, "wire3.echo", m_echo, &marker));
    const char *wire_request = "{\"v\":3,\"id\":\"w3\",\"method\":\"echo\\u0000suffix\"}";
    zorn_json_doc_t wire_doc = {0};
    CHECK(zorn_json_parse(&wire_doc, wire_request, strlen(wire_request), NULL));
    zorn_json_t wire_out = {0};
    zorn_host_request_ex(h, &wire_doc, zorn_json_root(&wire_doc), 3, NULL, &wire_out);
    CHECK(zorn_json_data(&wire_out));
    reply_t wire_reply = {0};
    wire_reply.text = strdup(zorn_json_data(&wire_out));
    CHECK(wire_reply.text && zorn_json_parse(&wire_reply.doc, wire_reply.text, strlen(wire_reply.text), NULL));
    wire_reply.root = zorn_json_root(&wire_reply.doc);
    EXPECT(wire_reply, num(&wire_reply, "v") == 3 && is_str(&wire_reply, "id", "w3"));
    expect_error(&wire_reply, "E_BAD_REQUEST");
    drop(&wire_reply);
    zorn_json_destroy(&wire_out);
    zorn_json_doc_destroy(&wire_doc);

    /* probation 0 commits without running a step */
    nevents = 0;
    ticks(h, 2);
    r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    expect_ok(&r);
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 2 && state_i64(h, "ticks") == 2);
    const char *order[] = {"reserve:2", "ev:activate:2", "oncommit:patch:2",
                           "store:patch:gen2:seq2:parent1:target0:dirty1:prob0:grants0",
                           "ev:hist:start:superseded:1", "ev:hist:patch:active:2"};
    for (size_t i = 0; i < sizeof(order) / sizeof(order[0]); i++)
        if (rec_find(order[i], 0) != (long)i) { dump_events(); FAIL("expected %s at %zu", order[i], i); }
    CHECK(nevents == 6 && last_commit.parent_seq == 1 && strcmp(last_commit.desc->ir_hash, IR_C2) == 0);

    /* an observer veto after successful probation: no store call, rollback */
    nevents = 0;
    veto_next = true;
    char *before = state_text(h);
    r = patch(h, "cell_counter_v3", IR_C3, IR_C2, "\"grant\":[\"log\"]");
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, flag(&r, "error.details.rolled_back") && flag(&r, "error.details.vetoed"));
    drop(&r);
    CHECK(rec_count("store:") == 0 && rec_count("oncommit:patch:3") == 1);
    CHECK(rec_count("ev:hist:patch:rolled_back:3") == 1 && rec_count("ev:hist:patch:active") == 0);
    expect_untouched(h, before, 2, 0);
    free(before);
    veto_next = false;

    /* the store refuses before journal publication */
    nevents = 0;
    store_outcome = ZORN_HOST_STORE_VETO;
    r = patch(h, "cell_counter_v3", IR_C3, IR_C2, NULL);
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, flag(&r, "error.details.rolled_back"));
    drop(&r);
    CHECK(rec_find("oncommit:patch:4", 0) < rec_find("store:patch:gen4", 0));
    CHECK(rec_count("ev:hist:patch:rolled_back:4") == 1 && zorn_host_generation(h) == 2);

    /* a failed reservation consumes the number but activates nothing */
    nevents = 0;
    store_outcome = ZORN_HOST_STORE_COMMITTED;
    reserve_fails = true;
    r = patch(h, "cell_counter_v3", IR_C3, IR_C2, NULL);
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, !flag(&r, "error.details.rolled_back"));
    drop(&r);
    CHECK(rec_count("ev:activate") == 0 && rec_count("oncommit") == 0);
    reserve_fails = false;

    /* committed (a failed cache update is the store's business): exactly one publication */
    nevents = 0;
    r = patch(h, "cell_counter_v3", IR_C3, IR_C2, "\"probation_ticks\":0");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 6);
    drop(&r);
    CHECK(rec_count("store:") == 1 && rec_count("ev:hist:patch:active:6") == 1);
    CHECK(rec_find("store:patch:gen6:seq", 0) >= 0 && strstr(events[rec_find("store:", 0)], "dirty0"));

    /* rollback: the parent is the active commit, the target supplies the artifact */
    nevents = 0;
    r = call(h, "rollback", "{\"generation\":2,\"probation_ticks\":0}");
    expect_ok(&r);
    drop(&r);
    CHECK(last_commit.transition == ZORN_HOST_TR_ROLLBACK_CODE && last_commit.parent_gen == 6);
    CHECK(last_commit.target_gen == 2 && last_commit.target_seq == 2 && last_commit.gen == 7);

    /* an uncertain outcome stops all further service */
    nevents = 0;
    store_outcome = ZORN_HOST_STORE_INDETERMINATE;
    ticks(h, 1);
    r = call(h, "rollback", "{\"generation\":6,\"probation_ticks\":0}");
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, flag(&r, "error.details.indeterminate") && at(&r, "error.details.rolled_back") == NULL);
    drop(&r);
    int status = -1;
    CHECK(zorn_host_should_exit(h, &status) && status == ZORN_HOST_EXIT_FAULT);
    uint64_t tick = zorn_host_tick_count(h);
    ticks(h, 3);
    CHECK(zorn_host_tick_count(h) == tick && rec_count("ev:hist") == 0);
    r = call(h, "inspect", NULL);
    expect_error(&r, "E_SHUTTING_DOWN");
    drop(&r);
    stop(&l);

    /* load_state replaces init: counters and grants restored without live events */
    reset_recorder();
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit, .load_state = load_state};
    cfg.mem_limit = 32;
    l = start(&cfg, "cell_counter_v1");
    h = l.h;
    CHECK(nevents == 1 && rec_find("load_state", 0) == 0);
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 5 && num(&r, "result.tick") == 77);
    EXPECT(r, is_str(&r, "result.caps.granted[0]", "log") && !flag(&r, "result.dirty"));
    drop(&r);
    CHECK(state_i64(h, "count") == 42);
    CHECK(!zorn_domain_alloc(zorn_host_live_domain(h), 1, 1));
    r = patch(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 8);
    drop(&r);
    CHECK(rec_find("reserve:8", 0) >= 0 && last_commit.seq >= 20 && last_commit.parent_seq == 9);
    CHECK(last_commit.grant_count == 1 && !last_commit.dirty_since_parent);
    stop(&l);

    cfg.mem_limit--;
    cfg.gen_dir = NULL;
    r = create_fails(&cfg, "cell_counter_v1");
    expect_error(&r, "E_OOM");
    drop(&r);
}

/* ---- Replay building blocks ----------------------------------------------------- */

static void test_building_blocks(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_image_t *img = zorn_host_image_load(h, fx("cell_flock_v2"), ZORN_CELL_DESCRIBE_SYMBOL, &err);
    CHECK(img);
    const zorn_cell_descriptor_t *d = zorn_host_image_descriptor(img);
    zorn_fnptr_t slots[4] = {0};
    zorn_host_lineage_t lin = {IR_F2, IR_F1, HS_FLOCK1, NULL, 0};
    CHECK(zorn_host_cell_gates(h, img, &lin, slots, &err));
    zorn_host_lineage_t stale = {IR_F2, IR_F3, HS_FLOCK1, NULL, 0};
    CHECK(!zorn_host_cell_gates(h, img, &stale, slots, &err) && strcmp(err.code, "E_PATCH_STALE_BASE") == 0);
    zorn_host_error_init(&err);
    zorn_host_lineage_t wrong = {IR_F1, IR_F1, HS_FLOCK1, NULL, 0};
    CHECK(!zorn_host_cell_gates(h, img, &wrong, slots, &err) && strcmp(err.code, "E_BUNDLE_MISMATCH") == 0);
    zorn_host_error_init(&err);
    void *state = NULL;
    zorn_domain_t *domain = NULL;
    CHECK(zorn_host_migrate(h, d, slots, zorn_host_live_state(h), 100, &state, &domain, &err));
    const char *reason = NULL;
    CHECK(zorn_reflect_validate(d->types, d->state_type, state, &reason));
    zorn_domain_destroy(domain);
    zorn_host_image_unload(h, img);

    img = zorn_host_image_load(h, fx("cell_flock_migtrap"), ZORN_CELL_DESCRIBE_SYMBOL, &err);
    CHECK(img);
    CHECK(!zorn_host_migrate(h, zorn_host_image_descriptor(img), slots, zorn_host_live_state(h), 100, &state,
                           &domain, &err));
    CHECK(strcmp(err.code, "E_MIGRATION_TRAP") == 0 && err.fault.present);
    zorn_host_image_unload(h, img);
    CHECK(zorn_host_generation(h) == 1 && zorn_host_images_loaded(h) == 1);
    stop(&l);
}

/* ---- Domain quotas, invariant traps and a veto after probation ----------------- */

static void test_quotas(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.mem_limit = 256;
    cfg.grants_set = true;
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    char *before = state_text(h);
    size_t live_bytes = zorn_domain_bytes(zorn_host_live_domain(h));
    CHECK(live_bytes <= 256);

    reply_t r = patch(h, "cell_flock_migbig", IR_F6, IR_F1, NULL); /* candidate exceeds its quota */
    expect_error(&r, "E_MIGRATION_TRAP");
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_OOM"));
    drop(&r);
    expect_untouched(h, before, 1, 0);

    veto_next = true;
    r = patch(h, "cell_flock_v2", IR_F2, IR_F1, "\"grant\":[\"log\"],\"probation_ticks\":2");
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, flag(&r, "error.details.rolled_back"));
    drop(&r);
    expect_untouched(h, before, 1, 0);
    EXPECT_LAST(h, "patch:rolled_back:2:E_STORE_WRITE");
    r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 0 && is_str(&r, "result.ir_hash", IR_F1));
    EXPECT(r, num(&r, "result.memory.live.bytes") == (int64_t)live_bytes);
    drop(&r);
    veto_next = false;

    /* code-only with a full snapshot: live and clone each within the quota */
    r = patch(h, "cell_flock_ptrap", IR_FA, IR_F1, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    expect_untouched(h, before, 1, 0);

    r = patch(h, "cell_flock_v2", IR_F2, IR_F1, "\"grant\":[\"log\"]");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 4);
    drop(&r);
    r = inspect(h);
    int64_t live = num(&r, "result.memory.live.bytes"), snap = num(&r, "result.memory.snapshots[0].bytes");
    EXPECT(r, live <= 256 && snap <= 256 && num(&r, "result.memory.total_bytes") == live + snap);
    EXPECT(r, live + snap > 256 && num(&r, "result.memory.limit") == 256);
    EXPECT(r, is_str(&r, "result.caps.granted[0]", "log") && is_str(&r, "result.ir_hash", IR_F2));
    drop(&r);
    free(before);
    stop(&l);
}

/* ---- v0.1 audit gaps (tk-395c9c) ------------------------------------------------ */

#define IR_FCAP H64("fecafeca")     /* base F1, code-only: invariant "state.count < 4" */
#define IR_FNOINV H64("f0f0f0f0")   /* base F1, code-only: empty invariant table */
#define IR_FGROWTRAP H64("fe1fe1fe") /* base F1, code-only: step mutates the arena, then traps */
#define IR_CBADSIG H64("c9c9c9c9")  /* base C1: one byte off in an import signature */

/* Clone into an unlimited domain, optionally growing the flock's arena (field 0)
 * or adding an unreferenced block. */
static zorn_domain_t *clone_live(zorn_host_t *h, unsigned extra_items, size_t junk, void **state_out)
{
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(h);
    const zorn_type_desc_t *t = &d->types[d->state_type];
    zorn_domain_t *domain = zorn_domain_create(0);
    void *state = domain ? zorn_domain_alloc(domain, t->size, t->align) : NULL;
    CHECK(state && zorn_reflect_clone(d->types, d->state_type, zorn_host_live_state(h), state, domain));
    for (unsigned i = 0; i < extra_items; i++) {
        int64_t x = 1000 + (int64_t)i;
        zorn_handle_t handle;
        CHECK(zorn_arena_alloc_in(domain, (zorn_arena_t *)((unsigned char *)state + t->fields[0].offset), &x,
                                sizeof(x), &handle));
    }
    if (junk) CHECK(zorn_domain_alloc(domain, junk, 8));
    *state_out = state;
    return domain;
}

static void replace_live(zorn_host_t *h, unsigned extra_items, size_t junk)
{
    void *state;
    zorn_domain_t *domain = clone_live(h, extra_items, junk, &state);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_host_replace_state(h, state, domain, &err));
}

static int64_t timing_steps(zorn_host_t *h)
{
    reply_t r = inspect(h);
    int64_t steps = num(&r, "result.timing.steps");
    drop(&r);
    return steps;
}

/* host.start (§7.2): a failed start leaves nothing behind; the next one is a clean gen 1. */
static void test_start_after_init_failure(void)
{
    const char *bad[] = {"cell_counter_inittrap", "cell_counter_initbad"};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        reset_recorder();
        zorn_host_config_t cfg;
        config(&cfg);
        zorn_host_config_add_observer(&cfg, &recorder);
        reply_t r = create_fails(&cfg, bad[i]);
        EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED") && is_str(&r, "error.details.fault.phase", "init"));
        drop(&r);
        CHECK(nevents == 0); /* no activation, commit, history or status (parked) event */
        config(&cfg);
        zorn_host_config_add_observer(&cfg, &recorder);
        live_host_t l = start(&cfg, "cell_counter_v1");
        r = inspect(l.h);
        EXPECT(r, is_str(&r, "result.status", "running") && num(&r, "result.generation") == 1);
        EXPECT(r, num(&r, "result.tick") == 0 && num(&r, "result.timing.steps") == 0);
        EXPECT(r, num(&r, "result.history.entries") == 1 && is_null(&r, "result.last_fault"));
        EXPECT(r, num(&r, "result.images_loaded") == 1 && !flag(&r, "result.tainted"));
        drop(&r);
        CHECK(rec_count("ev:status") == 0 && rec_find("ev:hist:start:active:1", 0) >= 0);
        ticks(l.h, 1);
        CHECK(state_i64(l.h, "count") == 1);
        stop(&l);
    }
}

/* host.tick-control (§7.5) */
static void test_tick_control(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    call_ok(h, "pause", NULL);
    CHECK(clone_with_count(h, INT64_MAX - 1)); /* the second step overflows */
    reply_t r = call(h, "tick", "{\"count\":3}");
    expect_error(&r, "E_STEP_TRAP");
    EXPECT(r, num(&r, "error.details.ticks_run") == 1 && is_str(&r, "error.details.fault.trap", "TRAP_INT_OVERFLOW"));
    EXPECT(r, is_str(&r, "error.details.fault.expr", "s.count += s.step_size * k"));
    EXPECT(r, num(&r, "error.details.fault.tick") == 3 && is_str(&r, "error.details.fault.phase", "step"));
    drop(&r);
    /* Only the first step counts; the second parked the cell; no third step ran. */
    CHECK(zorn_host_tick_count(h) == 3 && zorn_host_status(h) == ZORN_HOST_PARKED);
    CHECK(state_i64(h, "count") == INT64_MAX && state_i64(h, "ticks") == 3);
    r = inspect(h);
    int64_t steps = num(&r, "result.timing.steps"), last = num(&r, "result.timing.last_step_ns");
    int64_t avg = num(&r, "result.timing.avg_step_ns"), max = num(&r, "result.timing.max_step_ns");
    EXPECT(r, steps == 4 && last > 0 && avg > 0 && max >= last && max >= avg);
    EXPECT(r, num(&r, "result.timing.step_deadline_ms") == 0 && num(&r, "result.timing.tick_ms") == 16);
    drop(&r);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_NOT_PAUSED");
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 3 && zorn_host_status(h) == ZORN_HOST_PARKED && timing_steps(h) == 4);
    /* A step fault is not a generation event: history and generation are unchanged. */
    r = call(h, "history", NULL);
    EXPECT(r, ok(&r) && count(&r, "result.entries") == 1 && is_str(&r, "result.entries[0].status", "active"));
    drop(&r);
    CHECK(zorn_host_generation(h) == 1);
    stop(&l);
}

/* host.tick-control (§7.5, §8.2): a manual tick whose scheduled invariant check
 * fails. --check-invariants 2 leaves the first step unchecked and checks the
 * second, after it has returned: E_INVARIANT_VIOLATION, ticks_run 1, but the
 * live tick includes the violating step and keeps all its writes; fault.tick is
 * the live tick. A manual tick always parks: neither --on-fault restore (with a
 * retained snapshot) nor --on-fault exit applies. */
static void test_tick_invariant_fault(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.on_fault = ZORN_ON_FAULT_RESTORE;
    cfg.check_invariants = 2;
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2); /* checked at tick 2: count 2 passes */
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0"); /* keeps a snapshot of gen 1 */
    call_ok(h, "pause", NULL);
    reply_t r = call(h, "tick", "{\"count\":3}");
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, num(&r, "error.details.ticks_run") == 1 && is_str(&r, "error.details.fault.kind", "invariant"));
    EXPECT(r, is_str(&r, "error.details.fault.phase", "step") &&
              is_str(&r, "error.details.fault.invariant", "state.count >= 0"));
    EXPECT(r, num(&r, "error.details.fault.invariant_index") == 0 && num(&r, "error.details.fault.tick") == 4 &&
              num(&r, "error.details.fault.gen") == 2);
    EXPECT(r, !at(&r, "error.details.rolled_back") && !at(&r, "error.details.restored"));
    drop(&r);
    /* Two steps returned (tick 2 -> 4); no third step ran; the cell is parked on the faulted state. */
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && zorn_host_tick_count(h) == 4 && timing_steps(h) == 4);
    CHECK(state_i64(h, "count") == -1 && zorn_host_generation(h) == 2);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && num(&r, "result.tick") == 4 &&
              is_str(&r, "result.ir_hash", IR_F9));
    EXPECT(r, is_str(&r, "result.last_fault.kind", "invariant") && num(&r, "result.last_fault.tick") == 4);
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    drop(&r);
    r = call(h, "history", NULL); /* no restore, no rollback entry */
    EXPECT(r, ok(&r) && count(&r, "result.entries") == 2 && is_str(&r, "result.entries[1].kind", "patch") &&
              is_str(&r, "result.entries[1].status", "active"));
    drop(&r);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_NOT_PAUSED");
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 4 && timing_steps(h) == 4);
    stop(&l);

    config(&cfg);
    cfg.on_fault = ZORN_ON_FAULT_EXIT;
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    r = call(h, "tick", "{\"count\":2}");
    expect_error(&r, "E_STEP_TRAP");
    EXPECT(r, num(&r, "error.details.ticks_run") == 0 && num(&r, "error.details.fault.tick") == 0);
    drop(&r);
    int status = -1;
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && !zorn_host_should_exit(h, &status));
    /* The trapped step's write before its trap is kept; the tick did not advance. */
    CHECK(zorn_host_tick_count(h) == 0 && state_i64(h, "count") == 1);
    stop(&l);
}

typedef struct interrupter {
    zorn_host_t *h;
    unsigned delay_ms;
    bool hit;
} interrupter_t;

/* The RPC thread's interrupt, sent once a step has been running for delay_ms. */
static void *interrupt_later(void *arg)
{
    interrupter_t *x = arg;
    while (!zorn_host_step_started_ns(x->h)) sleep_ms(1);
    sleep_ms(x->delay_ms);
    x->hit = zorn_guard_request(zorn_host_guard(x->h), ZORN_POLL_INTERRUPT);
    return NULL;
}

/* host.tick-config (§7.2, §7.5, §8.3) and host.park for TRAP_DEADLINE / TRAP_INTERRUPT. */
static void test_tick_config(void)
{
    /* --check-invariants never (the default): steady state is unchecked ... */
    zorn_host_config_t cfg;
    config(&cfg);
    CHECK(cfg.check_invariants == 0);
    reply_t r = create_fails(&cfg, "cell_counter_initbad"); /* ... but start-up is checked */
    EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.step_size > 0"));
    drop(&r);
    config(&cfg);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    r = patch(h, "cell_flock_neg", IR_F9, IR_F1, NULL); /* ... probation is checked */
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
    drop(&r);
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    ticks(h, 3);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && zorn_host_tick_count(h) == 3 && state_i64(h, "count") == -1);
    r = inspect(h);
    EXPECT(r, is_null(&r, "result.last_fault") && num(&r, "result.check_invariants") == 0);
    drop(&r);
    stop(&l);

    /* ... and so are the patch gate and resume. */
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && clone_with_count(h, -5));
    r = call(h, "resume", NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, is_str(&r, "error.details.fault.phase", "resume"));
    drop(&r);
    r = patch(h, "cell_flock_fixed", IR_F8, IR_F7, "\"probation_ticks\":0");
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, !flag(&r, "error.details.rolled_back"));
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && zorn_host_generation(h) == 2);
    stop(&l);

    /* ... and resume from a paused cell is checked too: a failure changes
     * nothing (still paused, same tick, no fault, no status event, nothing
     * scheduled); after a repair resume continues. */
    zorn_host_config_add_observer(&cfg, &recorder);
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    uint64_t at = zorn_host_tick_count(h);
    r = call(h, "tick", "{\"count\":2}");
    EXPECT(r, ok(&r) && num(&r, "result.ticks_run") == 2 && is_str(&r, "result.status", "paused"));
    drop(&r);
    CHECK(state_i64(h, "count") == -1 && zorn_host_tick_count(h) == at + 2);
    nevents = 0;
    r = call(h, "resume", NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, is_str(&r, "error.details.fault.phase", "resume") &&
                  is_str(&r, "error.details.fault.kind", "invariant"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.count >= 0") &&
                  num(&r, "error.details.fault.tick") == (int64_t)(at + 2));
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_PAUSED && rec_count("ev:status") == 0);
    ticks(h, 3);
    CHECK(zorn_host_tick_count(h) == at + 2 && state_i64(h, "count") == -1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "paused") && is_null(&r, "result.last_fault"));
    drop(&r);
    r = call(h, "tick", NULL); /* the single-step debugger stays available */
    EXPECT(r, ok(&r) && num(&r, "result.tick") == (int64_t)(at + 3));
    drop(&r);
    CHECK(clone_with_count(h, 5));
    r = call(h, "resume", NULL);
    EXPECT(r, ok(&r) && is_str(&r, "result.status", "running") && num(&r, "result.tick") == (int64_t)(at + 3));
    drop(&r);
    CHECK(rec_count("ev:status:running") == 1 && state_i64(h, "count") == 5);
    ticks(h, 1);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && zorn_host_tick_count(h) == at + 4);
    stop(&l);

    /* --check-invariants tick: the first violating step parks. */
    config(&cfg);
    cfg.check_invariants = 1;
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && num(&r, "result.last_fault.tick") == 3);
    EXPECT(r, is_str(&r, "result.last_fault.kind", "invariant") && num(&r, "result.check_invariants") == 1);
    drop(&r);
    stop(&l);

    /* --check-invariants 2: a violation after the first scheduled check (tick 2) is caught
     * at the second one (tick 4), not at tick 3. */
    config(&cfg);
    cfg.check_invariants = 2;
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    ticks(h, 2);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING);
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && state_i64(h, "count") == -1);
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.kind", "invariant"));
    EXPECT(r, num(&r, "result.last_fault.tick") == 4 && is_str(&r, "result.last_fault.phase", "step"));
    EXPECT(r, is_str(&r, "result.last_fault.invariant", "state.count >= 0"));
    drop(&r);
    ticks(h, 2);
    CHECK(zorn_host_tick_count(h) == 4);
    stop(&l);

    /* --step-deadline-ms 30: a step that polls but never ends parks with TRAP_DEADLINE. */
    config(&cfg);
    cfg.step_deadline_ms = 30;
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_pspin", IR_FB, IR_F1, "\"probation_ticks\":0");
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.kind", "trap"));
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_DEADLINE") && !flag(&r, "result.last_fault.tainted"));
    EXPECT(r, is_str(&r, "result.last_fault.function", "flock.step") && !flag(&r, "result.tainted"));
    EXPECT(r, num(&r, "result.timing.step_deadline_ms") == 30 && num(&r, "result.last_fault.tick") == 0);
    drop(&r);
    stop(&l);

    /* No --step-deadline-ms: the same step runs until an interrupt parks it (TRAP_INTERRUPT). */
    config(&cfg);
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_pspin", IR_FB, IR_F1, "\"probation_ticks\":0");
    interrupter_t x = {h, 300, false};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, interrupt_later, &x) == 0);
    ticks(h, 1);
    CHECK(pthread_join(thread, NULL) == 0 && x.hit);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.trap", "TRAP_INTERRUPT"));
    EXPECT(r, is_str(&r, "result.last_fault.kind", "trap") && !flag(&r, "result.last_fault.tainted"));
    EXPECT(r, num(&r, "result.timing.last_step_ns") >= 300 * 1000000LL);
    drop(&r);
    CHECK(!zorn_guard_request(zorn_host_guard(h), ZORN_POLL_INTERRUPT)); /* nothing running now */
    stop(&l);
}

/* host.dt (§7.2): measured dt follows the real interval down to (near) zero. */
static void test_dt_interval(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.dt_mode = ZORN_DT_MEASURED;
    live_host_t l = start(&cfg, "cell_counter_v1");
    ticks(l.h, 2); /* back to back: the interval is one short step */
    double dt = state_f64(l.h, "last_dt");
    CHECK(dt >= 0.0 && dt < 0.008); /* measured, not replaced by the nominal 0.016 */
    stop(&l);
}

/* host.policy (§7.5): restore without a retained snapshot and without a store parks. */
static void test_on_fault_no_snapshot(void)
{
    for (int budget = 0; budget < 2; budget++) {
        reset_recorder();
        zorn_host_config_t cfg;
        config(&cfg);
        cfg.on_fault = ZORN_ON_FAULT_RESTORE;
        cfg.snapshots = (uint32_t)budget; /* 0: --snapshots 0; 1: the patch takes none */
        zorn_host_config_add_observer(&cfg, &recorder);
        live_host_t l = start(&cfg, "cell_flock_v1");
        zorn_host_t *h = l.h;
        ticks(h, 1);
        patch_ok(h, "cell_flock_leak", IR_F7, IR_F1,
                 budget ? "\"probation_ticks\":0,\"snapshot\":\"none\"" : "\"probation_ticks\":0");
        reply_t r = inspect(h);
        EXPECT(r, count(&r, "result.memory.snapshots") == 0 && is_str(&r, "result.on_fault", "restore"));
        drop(&r);
        ticks(h, 1);
        CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && zorn_host_generation(h) == 2);
        CHECK(rec_count("ev:status:parked") == 1 && rec_count("ev:activate") == 1);
        EXPECT_LAST(h, "patch:active:2:-"); /* no restore was attempted */
        r = inspect(h);
        EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_INDEX_OOB") && is_str(&r, "result.ir_hash", IR_F7));
        drop(&r);
        stop(&l);
    }
}

/* memory.host-quota (§7.7) */
static void test_host_quota(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.mem_limit = 256;
    cfg.grants_set = true;
    zorn_host_config_add_observer(&cfg, &recorder);
    cfg.store.publish_fault_restore = st_publish_fault_restore;
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    char *before = state_text(h);
    nevents = 0;
    void *state;
    zorn_domain_t *domain = clone_live(h, 30, 0, &state);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_domain_bytes(domain) > cfg.mem_limit);
    CHECK(!zorn_host_replace_state(h, state, domain, &err) && strcmp(err.code, "E_OOM") == 0);
    CHECK(rec_count("publish_fault_restore") == 0);
    expect_untouched(h, before, 1, 0);
    zorn_domain_destroy(domain);

    domain = clone_live(h, 0, 0, &state);
    store_outcome = ZORN_HOST_STORE_VETO;
    zorn_host_error_init(&err);
    CHECK(!zorn_host_replace_state(h, state, domain, &err) && strcmp(err.code, "E_STORE_WRITE") == 0);
    CHECK(rec_count("publish_fault_restore") == 1 && zorn_domain_quota(domain) == SIZE_MAX);
    expect_untouched(h, before, 1, 0);

    store_outcome = ZORN_HOST_STORE_COMMITTED;
    zorn_host_error_init(&err);
    CHECK(zorn_host_replace_state(h, state, domain, &err));
    CHECK(rec_count("publish_fault_restore") == 2);
    size_t live = zorn_domain_bytes(domain);
    CHECK(live <= cfg.mem_limit);
    size_t room = cfg.mem_limit - live;
    CHECK(!zorn_domain_alloc(domain, room + 1, 1));
    void *block = zorn_domain_alloc(domain, room, 1);
    CHECK(block);
    zorn_domain_free(domain, block);

    fail_domain_alloc_in = 3; /* clone root and slots, then deny its generation buffer */
    reply_t r = patch(h, "cell_flock_leak", IR_F7, IR_F1, "\"grant\":[\"log\"],\"probation_ticks\":0");
    CHECK(fail_domain_alloc_in == 0);
    expect_error(&r, "E_OOM");
    EXPECT(r, !flag(&r, "error.details.rolled_back"));
    drop(&r);
    expect_untouched(h, before, 1, 0); /* code, state, status and grants */
    CHECK(zorn_domain_bytes(zorn_host_live_domain(h)) == live && zorn_host_images_loaded(h) == 1);
    CHECK(rec_count("ev:activate") == 0 && rec_count("oncommit") == 0);
    EXPECT_LAST(h, "patch:rejected:null:E_OOM");
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && num(&r, "result.memory.limit") == 256);
    drop(&r);
    /* A later request that needs no clone succeeds; the failure consumed no generation. */
    r = patch(h, "cell_flock_leak", IR_F7, IR_F1, "\"grant\":[\"log\"],\"probation_ticks\":0,\"snapshot\":\"none\"");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 2);
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F7) && is_str(&r, "result.caps.granted[0]", "log"));
    drop(&r);
    free(before);
    stop(&l);

    /* The default quota is unlimited: the same state clones. */
    l = start_default("cell_flock_v1");
    h = l.h;
    replace_live(h, 3000, 0);
    live = zorn_domain_bytes(zorn_host_live_domain(h));
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    r = inspect(h);
    EXPECT(r, num(&r, "result.memory.limit") == 0 && num(&r, "result.memory.snapshots[0].bytes") == (int64_t)live);
    drop(&r);
    stop(&l);
}

/* memory.trap-reclaim (§7.7): two arenas, one nested in a field struct. */
static void test_trap_reclaim(void)
{
    live_host_t l = start_default("cell_nest");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    /* state block 104; items cap 8 (64 + 32); inner.extra cap 8 (64 + 32) */
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 5 && zorn_domain_bytes(zorn_host_live_domain(h)) == 296);
    deny_realloc = true; /* The trap must reclaim even if scratch allocation fails. */
    ticks(h, 1); /* grows inner.extra to 16 slots, fills a local arena, traps */
    deny_realloc = false;
    reply_t r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.trap", "TRAP_INDEX_OOB"));
    EXPECT(r, is_str(&r, "result.last_fault.function", "nest.step") && is_str(&r, "result.last_fault.expr", "probe[9]"));
    /* Exactly the state block and the four referenced buffers remain, the grown ones included. */
    EXPECT(r, num(&r, "result.memory.live.blocks") == 5 && num(&r, "result.memory.live.bytes") == 392);
    drop(&r);
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 5 && zorn_domain_bytes(zorn_host_live_domain(h)) == 104 + 96 + 192);
    /* The state as the trap left it; its handles still resolve. */
    CHECK(state_i64(h, "count") == 3 && state_i64(h, "inner.n") == 3 && state_i64(h, "items[2].v") == 6);
    reply_t inner = call(h, "state", "{\"path\":\"inner\"}");
    EXPECT(inner, ok(&inner) && num(&inner, "result.value.extra.len") == 9 && num(&inner, "result.value.extra.slots") == 9);
    drop(&inner);
    CHECK(state_i64(h, "inner.extra[8].v") == 3);
    CHECK(state_i64(h, "inner.extra[0].v") == 10 && state_i64(h, "keep.index") == 2);
    call_ok(h, "resume", NULL);
    ticks(h, 1); /* the step dereferences the stored handle again */
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && state_i64(h, "count") == 4 && state_i64(h, "items[2].v") == 7);
    CHECK(zorn_domain_bytes(zorn_host_live_domain(h)) == 392);
    stop(&l);
}

static void ring_info(zorn_host_t *h, size_t *len, int64_t *first_gen, const char **first_ir, char *buf, size_t cap)
{
    reply_t r = inspect(h);
    *len = count(&r, "result.history.ring");
    *first_gen = num(&r, "result.history.ring[0].gen");
    snprintf(buf, cap, "%s", str(&r, "result.history.ring[0].ir_hash"));
    *first_ir = buf;
    drop(&r);
}

/* swap.private-image (§7.6, §7.9) */
static void test_private_image(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0,\"note\":\"evict-me\""); /* gen 2 */
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}"); /* gen 3 shares gen 1's image */
    CHECK(zorn_host_images_loaded(h) == 2 && dir_entries(l.gen_dir) == 2);
    char buf[80];
    size_t len, len_after;
    int64_t first, first_after;
    const char *ir;
    for (int i = 1; i <= 8; i++) {
        if (i == 1 || i == 7) { /* a part-filled and a full ring */
            ring_info(h, &len, &first, &ir, buf, sizeof(buf));
            size_t images = zorn_host_images_loaded(h);
            reply_t r = patch(h, "cell_counter_wide", IR_C5, IR_C1, NULL);
            expect_error(&r, "E_STATE_HASH_MISMATCH");
            drop(&r);
            veto_next = true;
            r = patch(h, "cell_counter_repair", IR_C1, IR_C1, "\"probation_ticks\":0");
            expect_error(&r, "E_STORE_WRITE");
            EXPECT(r, flag(&r, "error.details.rolled_back"));
            drop(&r);
            veto_next = false;
            /* Neither the rejected nor the reverted candidate took a slot or stayed loaded. */
            ring_info(h, &len_after, &first_after, &ir, buf, sizeof(buf));
            CHECK(len_after == len && first_after == first && zorn_host_images_loaded(h) == images);
            CHECK(dir_entries(l.gen_dir) == images);
        }
        if (i == 8) {
            ring_info(h, &len, &first, &ir, buf, sizeof(buf));
            CHECK(len == ZORN_HOST_RING && first == 2 && strcmp(ir, IR_C2) == 0);
        }
        patch_ok(h, "cell_counter_repair", IR_C1, IR_C1, "\"probation_ticks\":0");
    }
    /* Gen 2 left the ring: its image is unloaded and its private copy unlinked... */
    ring_info(h, &len, &first, &ir, buf, sizeof(buf));
    CHECK(len == ZORN_HOST_RING && first == 3 && strcmp(ir, IR_C1) == 0);
    CHECK(zorn_host_images_loaded(h) == 9 && dir_entries(l.gen_dir) == 9); /* C1 + 8 repairs */
    reply_t r = call(h, "rollback", "{\"generation\":2}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    /* ... while its history entry keeps the copied hashes and note. */
    r = call(h, "history", NULL);
    expect_ok(&r);
    EXPECT(r, num(&r, "result.entries[1].gen") == 2 && is_str(&r, "result.entries[1].ir_hash", IR_C2));
    EXPECT(r, is_str(&r, "result.entries[1].note", "evict-me") && is_str(&r, "result.entries[1].status", "superseded"));
    EXPECT(r, is_str(&r, "result.entries[1].state_type_hash", HS_COUNTER) && is_str(&r, "result.entries[1].kind", "patch"));
    drop(&r);
    stop(&l);
}

/* Run-once programs (DESIGN.md §10.6.1): a descriptor without step is accepted only as the
 * initial program; its init runs once, the output reaches the output descriptor, and the host
 * requests exit 0 without a tick. Pausing, a missing grant and a patch candidate are refused. */
static void test_run_once(void)
{
    int out[2];
    CHECK(pipe(out) == 0 && fcntl(out[0], F_SETFL, O_NONBLOCK) == 0);
    zorn_platform_set_output_fd(out[1]);
    live_host_t l = start_default("cell_run_once");
    zorn_host_t *h = l.h;
    int status = -1;
    CHECK(zorn_host_run_once(h) && zorn_host_should_exit(h, &status) && status == 0);
    char line[32];
    CHECK(read(out[0], line, sizeof line) == 9 && memcmp(line, "run once\n", 9) == 0);
    zorn_host_tick(h); /* never runs a step */
    CHECK(zorn_host_tick_count(h) == 0 && read(out[0], line, sizeof line) < 0);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_host_finalize(h, &err));
    stop(&l);
    zorn_platform_set_output_fd(STDOUT_FILENO);
    CHECK(close(out[0]) == 0 && close(out[1]) == 0);

    zorn_host_config_t cfg;
    config(&cfg);
    cfg.start_paused = true;
    reply_t r = create_fails(&cfg, "cell_run_once");
    EXPECT(r, is_str(&r, "error.code", "E_USAGE"));
    drop(&r);
    config(&cfg);
    cfg.grants_set = true; /* no grants: stdout is not ambient */
    r = create_fails(&cfg, "cell_run_once");
    EXPECT(r, is_str(&r, "error.code", "E_CAP_NOT_GRANTED"));
    drop(&r);

    l = start_default("cell_counter_v1");
    h = l.h;
    CHECK(!zorn_host_run_once(h));
    ticks(h, 1);
    char *before = state_text(h);
    r = patch(h, "cell_run_once", H64("a1a1a1a1"), IR_C1, "\"grant\":[\"stdout\"]");
    expect_error(&r, "E_LOAD_FAILED");
    drop(&r);
    expect_untouched(h, before, 1, 0);
    free(before);
    stop(&l);
}

/* swap.load-gates and swap.import-gates (§7.3) */
static void test_load_import_gates(void)
{
    char *work = new_dir("bundles");
    char p[700];
    snprintf(p, sizeof(p), "%s/p.so", work);
    FILE *f = fopen(p, "wb");
    CHECK(f && fputs("this is not an ELF shared object\n", f) >= 0 && fclose(f) == 0);
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    char *before = state_text(h);
    reply_t r = patch_at(h, p, IR_C2, IR_C1, NULL);
    expect_error(&r, "E_LOAD_FAILED");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.so_path", p));
    drop(&r);
    EXPECT_LAST(h, "patch:rejected:null:E_LOAD_FAILED");
    CHECK(zorn_host_images_loaded(h) == 1 && dir_entries(l.gen_dir) == 1); /* the private copy is gone */
    expect_untouched(h, before, 1, 0);

    r = patch(h, "cell_counter_badsig", IR_CBADSIG, IR_C1, "\"grant\":[\"log\"]");
    expect_error(&r, "E_IMPORT_UNAVAILABLE");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.import", "zorn_log_str"));
    EXPECT(r, is_str(&r, "error.details.sig", "fn zorn_log_str(in str) caps [log] -> voif"));
    EXPECT(r, is_str(&r, "error.details.expected_sig", "fn zorn_log_str(in str) caps [log] -> void"));
    drop(&r);
    EXPECT_LAST(h, "patch:rejected:null:E_IMPORT_UNAVAILABLE");
    expect_untouched(h, before, 1, 0);
    CHECK(zorn_host_images_loaded(h) == 1 && dir_entries(l.gen_dir) == 1);

    /* Retry with the input fixed (a fresh file under the same path). */
    CHECK(unlink(p) == 0);
    copy_bytes(fx("cell_counter_v2"), p, false);
    r = patch_at(h, p, IR_C2, IR_C1, "\"probation_ticks\":0");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 2);
    drop(&r);
    free(before);
    stop(&l);
    CHECK(unlink(p) == 0 && rmdir(work) == 0);
    free(work);
}

/* swap.migrate (§7.3) */
static void test_migrate_snapshot(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    int64_t steps = timing_steps(h);
    nevents = 0;
    reply_t r = patch(h, "cell_flock_migtrap", IR_F3, IR_F1, "\"probation_ticks\":3");
    expect_error(&r, "E_MIGRATION_TRAP");
    drop(&r);
    r = patch(h, "cell_flock_migslow", IR_F4, IR_F1, "\"deadline_ms\":30,\"probation_ticks\":3");
    expect_error(&r, "E_MIGRATION_TIMEOUT");
    drop(&r);
    /* Neither candidate became active, so no probation step ran. */
    CHECK(rec_count("ev:activate") == 0 && zorn_host_tick_count(h) == 2 && timing_steps(h) == steps);
    CHECK(zorn_host_generation(h) == 1 && state_i64(h, "count") == 2);

    /* On success the old live instance itself becomes the snapshot: the unreferenced junk
     * block that a clone would drop is still charged to it. */
    replace_live(h, 0, 1000);
    size_t bytes = zorn_domain_bytes(zorn_host_live_domain(h)), blocks = zorn_domain_count(zorn_host_live_domain(h));
    CHECK(blocks == 4);
    patch_ok(h, "cell_flock_v2", IR_F2, IR_F1, "\"probation_ticks\":0");
    r = inspect(h);
    EXPECT(r, num(&r, "result.memory.snapshots[0].gen") == 1 && num(&r, "result.memory.snapshots[0].tick") == 2);
    EXPECT(r, num(&r, "result.memory.snapshots[0].bytes") == (int64_t)bytes);
    EXPECT(r, num(&r, "result.memory.snapshots[0].blocks") == (int64_t)blocks);
    drop(&r);
    stop(&l);

    /* A code-only patch clones instead: the junk block is not copied. */
    l = start_default("cell_flock_v1");
    h = l.h;
    replace_live(h, 0, 1000);
    bytes = zorn_domain_bytes(zorn_host_live_domain(h));
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0");
    r = inspect(h);
    EXPECT(r, num(&r, "result.memory.snapshots[0].blocks") == 3);
    EXPECT(r, num(&r, "result.memory.snapshots[0].bytes") == (int64_t)bytes - 1000);
    drop(&r);
    stop(&l);
}

/* swap.snapshot-option (§7.3, A27) */
static void test_snapshot_option(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    const void *old_state = zorn_host_live_state(h);
    const void *old_slots = ((const zorn_arena_t *)old_state)->slots;
    reply_t r = patch(h, "cell_flock_growtrap", IR_FGROWTRAP, IR_F1, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.trap", "TRAP_ASSERT"));
    drop(&r);
    /* The trial mutated and regrew the live arena; the restored state is the independent
     * pre-patch clone with its own buffers, exactly as before. */
    char *now = state_text(h);
    CHECK(strcmp(before, now) == 0);
    free(now);
    const zorn_arena_t *items = zorn_host_live_state(h);
    CHECK((const void *)items != old_state && (const void *)items->slots != old_slots);
    CHECK(items->cap == 8 && items->high == 6 && items->len == 5 && items->free_head == 1);
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 3 && zorn_host_tick_count(h) == 2);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3 && state_i64(h, "items[2].x") == 6);
    free(before);

    /* snapshot none does not apply to a migrating patch: probation still rolls back. */
    before = state_text(h);
    r = patch(h, "cell_flock_v2trap", IR_FC, IR_F1, "\"snapshot\":\"none\",\"probation_ticks\":2");
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back"));
    drop(&r);
    expect_untouched(h, before, 1, 0);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.state_type_hash", HS_FLOCK1));
    drop(&r);
    free(before);
    stop(&l);
}

/* swap.invariants (§7.3): the candidate's own table, before its first step. */
static void test_candidate_invariants(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    CHECK(clone_with_count(h, -5)); /* steady-state checks are off */
    int64_t steps = timing_steps(h);
    nevents = 0;
    /* Inherited table (the same text): a plain false, not a trap. ptrap's step would count. */
    reply_t r = patch(h, "cell_flock_ptrap", IR_FA, IR_F1, NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.kind", "invariant"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.count >= 0"));
    EXPECT(r, num(&r, "error.details.fault.invariant_index") == 0 && at(&r, "error.details.fault.trap") == NULL);
    drop(&r);
    CHECK(state_i64(h, "count") == -5 && zorn_host_tick_count(h) == 2 && timing_steps(h) == steps);
    CHECK(rec_count("ev:activate") == 0);
    EXPECT_LAST(h, "patch:rejected:null:E_INVARIANT_VIOLATION");
    /* Empty table: nothing to violate. */
    r = patch(h, "cell_flock_noinv", IR_FNOINV, IR_F1, NULL);
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 2);
    drop(&r);
    r = inspect(h);
    EXPECT(r, count(&r, "result.invariants") == 0 && is_str(&r, "result.ir_hash", IR_FNOINV));
    drop(&r);
    CHECK(state_i64(h, "count") == -4);
    stop(&l);

    /* Replaced table: the parent's holds (count 5), the candidate's "state.count < 4" does not. */
    l = start(&cfg, "cell_flock_v1");
    h = l.h;
    ticks(h, 5);
    r = patch(h, "cell_flock_cap", IR_FCAP, IR_F1, NULL);
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.invariant", "state.count < 4"));
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 5);
    patch_ok(h, "cell_flock_v2", IR_F2, IR_F1, "\"probation_ticks\":0"); /* a larger table */
    r = inspect(h);
    EXPECT(r, count(&r, "result.invariants") == 2 && is_str(&r, "result.invariants[1]", "state.total >= 0"));
    drop(&r);
    stop(&l);
}

/* swap.probation (§7.3) */
static void test_probation_checks(void)
{
    /* The invariant runs after every probation step: steps 1-2 pass, step 3 breaks it. */
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    char *before = state_text(h);
    reply_t r = patch(h, "cell_flock_cap", IR_FCAP, IR_F1, "\"probation_ticks\":5");
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.count < 4") && num(&r, "error.details.fault.tick") == 4);
    drop(&r);
    expect_untouched(h, before, 1, 0);
    CHECK(zorn_host_tick_count(h) == 1);
    free(before);

    /* Default deadline_ms 200: the probation step that never ends is stopped after ~200 ms. */
    r = patch(h, "cell_flock_pspin", IR_FB, IR_F1, NULL);
    expect_error(&r, "E_PROBATION_TIMEOUT");
    EXPECT(r, is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    drop(&r);
    r = inspect(h);
    int64_t last = num(&r, "result.timing.last_step_ns");
    EXPECT(r, last >= 200 * 1000000LL && last < 2000 * 1000000LL);
    drop(&r);
    stop(&l);

    /* A probation log line stays published exactly once across later manual rollbacks. */
    nevents = 0;
    l = start_default("cell_counter_log");
    h = l.h;
    r = patch(h, "cell_counter_logtrap", IR_CL2, IR_CL, NULL);
    expect_error(&r, "E_PROBATION_TRAP");
    drop(&r);
    CHECK(rec_count("log:probation-log") == 1);
    patch_ok(h, "cell_counter_logtrap", IR_CL2, IR_CL, "\"probation_ticks\":0"); /* gen 3 */
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");      /* gen 4 */
    call_ok(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":3,\"probation_ticks\":0}");
    CHECK(rec_count("log:probation-log") == 1 && zorn_host_generation(h) == 5);
    stop(&l);
}

/* A distinct candidate (migration, snapshot rollback) faults at its own tick (tk-e6a783). */
#define IR_FLATE H64("fa7efa7e")    /* base F1, migrating: step traps once the count exceeds 3 */
#define IR_FLATEFIX H64("fa7efb0b") /* base FLATE, code-only: growing step */

static int64_t last_fault_tick(zorn_host_t *h)
{
    reply_t r = call(h, "history", NULL);
    expect_ok(&r);
    char path[96];
    snprintf(path, sizeof(path), "result.entries[%zu].fault.tick", count(&r, "result.entries") - 1);
    int64_t tick = num(&r, path);
    drop(&r);
    return tick;
}

static void test_candidate_fault_tick(void)
{
    /* Migration from tick 2: probation step 1 reaches tick 3, step 2 traps there. */
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    reply_t r = patch(h, "cell_flock_v2late", IR_FLATE, IR_F1, "\"probation_ticks\":2");
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.trap", "TRAP_ASSERT"));
    EXPECT(r, is_str(&r, "error.details.fault.phase", "probation"));
    EXPECT(r, num(&r, "error.details.fault.tick") == 3 && num(&r, "error.details.fault.gen") == 2);
    drop(&r);
    EXPECT_LAST(h, "patch:rolled_back:2:E_PROBATION_TRAP");
    CHECK(last_fault_tick(h) == 3);
    expect_untouched(h, before, 1, 0);
    CHECK(zorn_host_tick_count(h) == 2);
    free(before);
    stop(&l);

    /* Snapshot rollback: the restored snapshot is at tick 2 while the parent is at tick 5. */
    l = start_default("cell_flock_v1");
    h = l.h;
    ticks(h, 1);
    patch_ok(h, "cell_flock_v2late", IR_FLATE, IR_F1, NULL); /* gen 2 at tick 2 */
    patch_ok(h, "cell_flock_v2late_fix", IR_FLATEFIX, IR_FLATE, "\"probation_ticks\":0"); /* gen 3 */
    ticks(h, 3);
    CHECK(zorn_host_tick_count(h) == 5);
    before = state_text(h);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":2,\"probation_ticks\":2}");
    expect_error(&r, "E_PROBATION_TRAP");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.trap", "TRAP_ASSERT"));
    EXPECT(r, num(&r, "error.details.fault.tick") == 3 && num(&r, "error.details.fault.gen") == 4);
    drop(&r);
    EXPECT_LAST(h, "rollback:rolled_back:4:E_PROBATION_TRAP");
    CHECK(last_fault_tick(h) == 3);
    expect_untouched(h, before, 3, 0);
    CHECK(zorn_host_tick_count(h) == 5);
    free(before);
    stop(&l);
}

static bool veto2_next;
static bool obs_commit2(void *user, zorn_host_t *host, const zorn_host_commit_t *c, zorn_host_error_t *veto)
{
    (void)user;
    (void)host;
    rec("oncommit2:%s:%llu", zorn_host_transition_name(c->transition), (unsigned long long)c->gen);
    if (!veto2_next) return true;
    zorn_host_error_set(veto, "E_STORE_WRITE", "vetoed by the second observer");
    return false;
}

static const zorn_host_observer_t second_observer = {NULL, obs_commit2, NULL};
static char commit_grants[160];

/* The journal is synced (committed), then the HEAD cache update fails: the store
 * reports it in err, but the outcome stays committed (DESIGN.md §7.8). */
static zorn_host_store_outcome_t st_commit_head_fails(void *user, zorn_host_t *host, const zorn_host_commit_t *c,
                                                   zorn_host_error_t *err)
{
    zorn_host_store_outcome_t outcome = st_commit(user, host, c, err);
    commit_grants[0] = '\0';
    for (uint32_t i = 0; i < c->grant_count; i++) {
        strncat(commit_grants, c->grants[i], sizeof(commit_grants) - strlen(commit_grants) - 2);
        strcat(commit_grants, ",");
    }
    zorn_host_error_set(err, "E_STORE_WRITE", "HEAD cache update failed (test)");
    return outcome;
}

/* swap.terminal-participant (§7.3, §7.8, A29) */
static void test_terminal_participant(void)
{
    reset_recorder();
    veto2_next = false;
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.grants_set = true; /* nothing granted at start */
    zorn_host_config_add_observer(&cfg, &recorder);
    zorn_host_config_add_observer(&cfg, &second_observer);
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit_head_fails};
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    CHECK(strcmp(commit_grants, "") == 0);
    nevents = 0;
    reply_t r = patch(h, "cell_counter_clockcap", IR_CK2, IR_C1, "\"grant\":[\"clock\"],\"probation_ticks\":0");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 2);
    drop(&r);
    /* Every veto came before the terminal participant, which saw the proposed grants. */
    long a = rec_find("oncommit:patch:2", 0), b = rec_find("oncommit2:patch:2", 0), s = rec_find("store:patch:gen2", 0);
    if (!(a >= 0 && a < b && b < s)) { dump_events(); FAIL("veto order"); }
    CHECK(rec_find("oncommit", (size_t)s) < 0 && strcmp(commit_grants, "clock,") == 0);
    /* The cache failure after the commit point changes nothing: published exactly once. */
    CHECK(rec_count("store:") == 1 && rec_count("ev:hist:patch:active:2") == 1 && rec_count("ev:hist:patch:rolled_back") == 0);
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 2 && is_str(&r, "result.caps.granted[0]", "clock"));
    drop(&r);

    /* A later observer's veto: the store is never asked, nothing changes. */
    nevents = 0;
    veto2_next = true;
    r = call(h, "rollback", "{\"probation_ticks\":0}");
    expect_error(&r, "E_STORE_WRITE");
    EXPECT(r, flag(&r, "error.details.vetoed") && flag(&r, "error.details.rolled_back"));
    drop(&r);
    veto2_next = false;
    CHECK(rec_count("oncommit:rollback-code") == 1 && rec_count("oncommit2:rollback-code") == 1 && rec_count("store:") == 0);
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 2 && is_str(&r, "result.caps.granted[0]", "clock"));
    drop(&r);
    /* The rollback commit proposes the unchanged full set. */
    call_ok(h, "rollback", "{\"probation_ticks\":0}");
    CHECK(strcmp(commit_grants, "clock,") == 0 && last_commit.transition == ZORN_HOST_TR_ROLLBACK_CODE);
    stop(&l);
}

/* history.retention (§7.6): --snapshots 0 and --snapshots 2. */
static void test_retention(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.snapshots = 0;
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, NULL); /* probation used a clone, then dropped it */
    reply_t r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 0 && !flag(&r, "result.history.ring[0].snapshot"));
    EXPECT(r, num(&r, "result.memory.total_bytes") == num(&r, "result.memory.live.bytes"));
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    call_ok(h, "rollback", "{\"probation_ticks\":0}"); /* code mode needs no snapshot */
    stop(&l);

    config(&cfg);
    cfg.snapshots = 2;
    l = start(&cfg, "cell_counter_v1");
    h = l.h;
    ticks(h, 1);
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");     /* gen 2: snapshot of 1 */
    ticks(h, 1);
    patch_ok(h, "cell_counter_v3", IR_C3, IR_C2, "\"probation_ticks\":0");     /* gen 3: snapshot of 2 */
    ticks(h, 1);
    patch_ok(h, "cell_counter_stale", IR_C4, IR_C3, "\"probation_ticks\":0");  /* gen 4: snapshot of 3 */
    r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 2 && !flag(&r, "result.history.ring[0].snapshot"));
    EXPECT(r, num(&r, "result.memory.snapshots[0].gen") == 2 && num(&r, "result.memory.snapshots[0].tick") == 2);
    EXPECT(r, num(&r, "result.memory.snapshots[1].gen") == 3 && num(&r, "result.memory.snapshots[1].tick") == 3);
    /* The evicted snapshot's domain is no longer charged. */
    EXPECT(r, num(&r, "result.memory.total_bytes") == num(&r, "result.memory.live.bytes") +
                  num(&r, "result.memory.snapshots[0].bytes") + num(&r, "result.memory.snapshots[1].bytes"));
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":2,\"probation_ticks\":0}");
    EXPECT(r, ok(&r) && num(&r, "result.discarded_ticks") == 1);
    drop(&r);
    CHECK(state_i64(h, "count") == 3 && zorn_host_tick_count(h) == 2);
    stop(&l);
}

/* Replaces the live counter state by a copy with one i64 field changed. */
static void set_counter_i64(zorn_host_t *h, const char *field, int64_t value)
{
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(h);
    const zorn_type_desc_t *t = &d->types[d->state_type];
    zorn_domain_t *domain = zorn_domain_create(0);
    void *state = domain ? zorn_domain_alloc(domain, t->size, t->align) : NULL;
    CHECK(state && zorn_reflect_clone(d->types, d->state_type, zorn_host_live_state(h), state, domain));
    uint32_t i = 0;
    while (i < t->count && strcmp(t->fields[i].name, field) != 0) i++;
    CHECK(i < t->count);
    memcpy((unsigned char *)state + t->fields[i].offset, &value, sizeof(value));
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_host_replace_state(h, state, domain, &err));
}

/* Gen 1 at tick 2 (count 2), a full commit to gen 2, tick 3 (count 4), a snapshot:none
 * commit to gen 3, tick 4 (count 7). */
static live_host_t start_snapshot_gap(zorn_host_config_t *cfg)
{
    live_host_t l = start(cfg, "cell_counter_v1");
    ticks(l.h, 2);
    patch_ok(l.h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    ticks(l.h, 1);
    patch_ok(l.h, "cell_counter_v3", IR_C3, IR_C2, "\"probation_ticks\":0,\"snapshot\":\"none\"");
    ticks(l.h, 1);
    CHECK(zorn_host_generation(l.h) == 3 && zorn_host_tick_count(l.h) == 4 && state_i64(l.h, "count") == 7);
    return l;
}

/* history.retention (§7.6): --snapshots N counts retained snapshots, not commits. A commit
 * without a snapshot leaves a gap and evicts nothing (tk-73aac6). */
static void test_snapshot_gap(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    CHECK(cfg.snapshots == 1);
    live_host_t l = start_snapshot_gap(&cfg);
    zorn_host_t *h = l.h;
    reply_t r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    EXPECT(r, num(&r, "result.memory.snapshots[0].tick") == 2);
    EXPECT(r, num(&r, "result.history.ring[0].gen") == 1 && flag(&r, "result.history.ring[0].snapshot"));
    EXPECT(r, num(&r, "result.history.ring[1].gen") == 2 && !flag(&r, "result.history.ring[1].snapshot"));
    drop(&r);
    char *before = state_text(h);
    /* The default target is gen 2, which has no snapshot: no skip to gen 1. */
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"probation_ticks\":0}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    EXPECT(r, num(&r, "error.details.generation") == 2);
    drop(&r);
    expect_untouched(h, before, 3, 0);
    CHECK(zorn_host_tick_count(h) == 4);
    free(before);
    /* The older snapshot across the gap is restored by name. */
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1,\"probation_ticks\":0}");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.new_gen") == 4 && num(&r, "result.target_gen") == 1);
    EXPECT(r, num(&r, "result.discarded_ticks") == 2);
    drop(&r);
    CHECK(state_i64(h, "count") == 2 && zorn_host_tick_count(h) == 2);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1));
    /* The rollback commit retains the parent's state; with N = 1 it replaces gen 1's. */
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 3);
    EXPECT(r, num(&r, "result.memory.snapshots[0].tick") == 4);
    drop(&r);
    stop(&l);

    /* On-fault restore uses the newest retained snapshot, across the gap. */
    reset_recorder();
    config(&cfg);
    cfg.on_fault = ZORN_ON_FAULT_RESTORE;
    zorn_host_config_add_observer(&cfg, &recorder);
    l = start_snapshot_gap(&cfg);
    h = l.h;
    set_counter_i64(h, "step_size", INT64_MAX); /* v3's step_size * 3 overflows */
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "running") && num(&r, "result.generation") == 4);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && num(&r, "result.tick") == 2);
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_INT_OVERFLOW"));
    /* A trapped step does not advance the tick. */
    EXPECT(r, num(&r, "result.last_fault.gen") == 3 && num(&r, "result.last_fault.tick") == 4);
    /* The faulted state is dropped, so gen 1's snapshot stays and a repeated fault can recover. */
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    drop(&r);
    CHECK(state_i64(h, "count") == 2);
    EXPECT_LAST(h, "rollback:active:4:-");
    r = call(h, "history", NULL);
    EXPECT(r, is_str(&r, "result.entries[3].note", "on-fault restore"));
    EXPECT(r, is_str(&r, "result.entries[3].mode", "snapshot") && num(&r, "result.entries[3].target_gen") == 1);
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3 && zorn_host_tick_count(h) == 3);
    stop(&l);
}

/* history.rollback-code / history.rollback-snapshot (§7.6) */
static void test_rollback_trials(void)
{
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_flock_pspin", IR_FB, IR_F1, "\"probation_ticks\":0");     /* gen 2 */
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");      /* gen 3: snapshot of 2 */
    ticks(h, 1);
    char *before = state_text(h);
    /* A trial timeout during a code rollback and during a snapshot rollback. */
    reply_t r = call(h, "rollback", "{\"generation\":2,\"deadline_ms\":30}");
    expect_error(&r, "E_PROBATION_TIMEOUT");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    drop(&r);
    EXPECT_LAST(h, "rollback:rolled_back:4:E_PROBATION_TIMEOUT");
    expect_untouched(h, before, 3, 0);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":2,\"deadline_ms\":30}");
    expect_error(&r, "E_PROBATION_TIMEOUT");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
    drop(&r);
    EXPECT_LAST(h, "rollback:rolled_back:5:E_PROBATION_TIMEOUT");
    expect_untouched(h, before, 3, 0);
    CHECK(zorn_host_tick_count(h) == 3);
    free(before);
    /* The failed trial used a clone: the retry still finds the target and its snapshot. */
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":2,\"probation_ticks\":0}");
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 6 && num(&r, "result.target_gen") == 2);
    EXPECT(r, num(&r, "result.discarded_ticks") == 1);
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 2 && state_i64(h, "count") == 2);
    stop(&l);

    l = start_default("cell_flock_v1");
    h = l.h;
    patch_ok(h, "cell_flock_neg", IR_F9, IR_F1, "\"grant\":[\"log\"],\"probation_ticks\":0");
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");
    ticks(h, 2);
    before = state_text(h);
    /* Gen 2 accepts the live state, then returns normally with count = -1. */
    r = call(h, "rollback", "{\"mode\":\"code\",\"generation\":2,\"probation_ticks\":1}");
    expect_error(&r, "E_INVARIANT_VIOLATION");
    EXPECT(r, flag(&r, "error.details.rolled_back") && is_str(&r, "error.details.fault.phase", "probation"));
    EXPECT(r, is_str(&r, "error.details.fault.invariant", "state.count >= 0"));
    drop(&r);
    EXPECT_LAST(h, "rollback:rolled_back:4:E_INVARIANT_VIOLATION");
    expect_untouched(h, before, 3, 1);
    CHECK(zorn_host_tick_count(h) == 2);
    free(before);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && is_str(&r, "result.caps.granted[0]", "log"));
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"code\",\"generation\":2,\"probation_ticks\":0}");
    EXPECT(r, ok(&r) && num(&r, "result.target_gen") == 2 && num(&r, "result.new_gen") == 5);
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == -1);
    stop(&l);

    /* A(1) -> B(2) -> A(3) -> B(4) -> B(5): the default code rollback skips gen 4, which runs
     * the active program, and lands on gen 3. Grants are never revoked. */
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.grants_set = true;
    l = start(&cfg, "cell_counter_v1");
    h = l.h;
    patch_ok(h, "cell_counter_clockcap", IR_CK2, IR_C1, "\"grant\":[\"clock\"],\"probation_ticks\":0");
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");
    call_ok(h, "rollback", "{\"generation\":2,\"probation_ticks\":0}");
    call_ok(h, "rollback", "{\"generation\":2,\"probation_ticks\":0}");
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 5 && is_str(&r, "result.ir_hash", IR_CK2));
    EXPECT(r, num(&r, "result.history.ring[3].gen") == 4 && is_str(&r, "result.history.ring[3].ir_hash", IR_CK2));
    drop(&r);
    r = call(h, "rollback", "{\"probation_ticks\":0}");
    EXPECT(r, ok(&r) && num(&r, "result.target_gen") == 3 && num(&r, "result.new_gen") == 6);
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && count(&r, "result.caps.granted") == 1);
    EXPECT(r, is_str(&r, "result.caps.granted[0]", "clock"));
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":5,\"probation_ticks\":0}");
    expect_ok(&r);
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_CK2) && is_str(&r, "result.caps.granted[0]", "clock"));
    drop(&r);
    stop(&l);
}

/* ---- tk-9dad93: reclamation, store veto, history timestamps, snapshot targets --- */

/* The per-domain entries of inspect's memory section: the live domain, then every
 * retained snapshot domain in ring order (gen, tick, bytes, blocks). */
static void domain_report(zorn_host_t *h, char *buf, size_t cap)
{
    reply_t r = inspect(h);
    int n = snprintf(buf, cap, "live:%lld/%lld", (long long)num(&r, "result.memory.live.bytes"),
                     (long long)num(&r, "result.memory.live.blocks"));
    size_t snaps = count(&r, "result.memory.snapshots");
    for (size_t i = 0; i < snaps && n > 0 && (size_t)n < cap; i++) {
        char p[4][64];
        const char *keys[4] = {"gen", "tick", "bytes", "blocks"};
        for (int k = 0; k < 4; k++) snprintf(p[k], sizeof(p[k]), "result.memory.snapshots[%zu].%s", i, keys[k]);
        n += snprintf(buf + n, cap - (size_t)n, " snap:g%lld/t%lld/%lld/%lld", (long long)num(&r, p[0]),
                      (long long)num(&r, p[1]), (long long)num(&r, p[2]), (long long)num(&r, p[3]));
    }
    CHECK(n > 0 && (size_t)n < cap);
    drop(&r);
}

/* memory.host-quota (§7.7): a partially cloned snapshot must remain retryable. */
static void test_snapshot_rollback_oom(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.snapshots = 2;
    cfg.grants_set = true;
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *snapshot = state_text(h);
    int64_t snapshot_bytes = (int64_t)zorn_domain_bytes(zorn_host_live_domain(h));
    int64_t snapshot_blocks = (int64_t)zorn_domain_count(zorn_host_live_domain(h));
    patch_ok(h, "cell_flock_noinv", IR_FNOINV, IR_F1, "\"grant\":[\"log\"],\"probation_ticks\":0");
    ticks(h, 1);
    char *before = state_text(h);
    char domains_before[512], domains_after[512];
    domain_report(h, domains_before, sizeof(domains_before));

    const char *request = "{\"mode\":\"snapshot\",\"generation\":1,\"probation_ticks\":0}";
    fail_domain_alloc_in = 3; /* root and arena slots succeed; the generation buffer fails */
    reply_t r = call(h, "rollback", "%s", request);
    expect_error(&r, "E_OOM");
    CHECK(fail_domain_alloc_in == 0);
    drop(&r);
    expect_untouched(h, before, 2, 1);
    CHECK(zorn_host_tick_count(h) == 3);
    free(before);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_FNOINV) && is_str(&r, "result.caps.granted[0]", "log"));
    drop(&r);
    domain_report(h, domains_after, sizeof(domains_after));
    CHECK(strcmp(domains_before, domains_after) == 0);

    r = call(h, "rollback", "%s", request);
    EXPECT(r, ok(&r) && num(&r, "result.new_gen") == 3 && num(&r, "result.discarded_ticks") == 1);
    drop(&r);
    expect_untouched(h, snapshot, 3, 1);
    CHECK(zorn_host_tick_count(h) == 2);
    free(snapshot);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && is_str(&r, "result.caps.granted[0]", "log"));
    EXPECT(r, num(&r, "result.memory.live.bytes") == snapshot_bytes &&
              num(&r, "result.memory.live.blocks") == snapshot_blocks);
    EXPECT(r, count(&r, "result.memory.snapshots") == 2 &&
              num(&r, "result.memory.snapshots[0].gen") == 1 &&
              num(&r, "result.memory.snapshots[0].bytes") == snapshot_bytes &&
              num(&r, "result.memory.snapshots[0].blocks") == snapshot_blocks);
    drop(&r);
    stop(&l);
}

/* memory.trap-reclaim (§7.7, A23) */
static void test_reclaim_domains(void)
{
    /* Active F1 at gen 3 with one retained snapshot (of gen 2, whose live state was grown). */
    live_host_t l = start_default("cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_flock_noinv", IR_FNOINV, IR_F1, "\"probation_ticks\":0"); /* gen 2: snapshot of 1 */
    char d1[512], d2[512];
    reply_t r = inspect(h);
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 1);
    int64_t snap1_bytes = num(&r, "result.memory.snapshots[0].bytes");
    drop(&r);
    replace_live(h, 30, 0); /* gen 2's live state is now larger than gen 1's snapshot */
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}"); /* gen 3: snapshot of 2 */

    /* (b) --snapshots 1: retaining gen 2's snapshot evicts gen 1's, and its domain is gone
     * from the per-domain report; the domain count stays live + one snapshot. */
    r = inspect(h);
    EXPECT(r, num(&r, "result.generation") == 3 && is_str(&r, "result.ir_hash", IR_F1));
    EXPECT(r, count(&r, "result.memory.snapshots") == 1 && num(&r, "result.memory.snapshots[0].gen") == 2);
    EXPECT(r, num(&r, "result.memory.snapshots[0].bytes") == num(&r, "result.memory.live.bytes"));
    EXPECT(r, num(&r, "result.memory.snapshots[0].bytes") > snap1_bytes);
    EXPECT(r, num(&r, "result.history.ring[0].gen") == 1 && !flag(&r, "result.history.ring[0].snapshot"));
    EXPECT(r, num(&r, "result.history.ring[1].gen") == 2 && flag(&r, "result.history.ring[1].snapshot"));
    drop(&r);
    r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1}");
    expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
    drop(&r);

    /* (a) Rejected migrations and failed probations leave no candidate domain: the
     * live domain and every snapshot domain report exactly what they did before. */
    char *before = state_text(h);
    domain_report(h, d1, sizeof(d1));
    const struct { const char *fixture, *ir, *extra, *code; bool rolled_back; } cases[] = {
        {"cell_flock_migtrap", IR_F3, NULL, "E_MIGRATION_TRAP", false},
        {"cell_flock_miginv", IR_F5, NULL, "E_INVARIANT_VIOLATION", false},
        {"cell_flock_migslow", IR_F4, "\"deadline_ms\":30", "E_MIGRATION_TIMEOUT", false},
        {"cell_flock_ptrap", IR_FA, NULL, "E_PROBATION_TRAP", true},
        {"cell_flock_growtrap", IR_FGROWTRAP, NULL, "E_PROBATION_TRAP", true},
        {"cell_flock_neg", IR_F9, NULL, "E_INVARIANT_VIOLATION", true},
        {"cell_flock_v2trap", IR_FC, "\"probation_ticks\":2", "E_PROBATION_TRAP", true},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        r = patch(h, cases[i].fixture, cases[i].ir, IR_F1, cases[i].extra);
        expect_error(&r, cases[i].code);
        EXPECT(r, flag(&r, "error.details.rolled_back") == cases[i].rolled_back);
        drop(&r);
        domain_report(h, d2, sizeof(d2));
        if (strcmp(d1, d2) != 0) FAIL("%s: domains %s, expected %s", cases[i].fixture, d2, d1);
        expect_untouched(h, before, 3, 0);
        CHECK(zorn_host_images_loaded(h) == 2);
    }
    free(before);
    stop(&l);

    /* (c) Nothing is reclaimed on a successful tick: an unreferenced block in the live
     * domain survives it and is discarded only by the trap of a later step. */
    l = start_default("cell_flock_v1");
    h = l.h;
    ticks(h, 1);
    replace_live(h, 0, 1000);
    size_t bytes = zorn_domain_bytes(zorn_host_live_domain(h));
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 4);
    domain_report(h, d1, sizeof(d1));
    ticks(h, 1);
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && state_i64(h, "count") == 2);
    domain_report(h, d2, sizeof(d2));
    if (strcmp(d1, d2) != 0) FAIL("successful tick: domains %s, expected %s", d2, d1);
    r = inspect(h);
    EXPECT(r, num(&r, "result.memory.live.blocks") == 4 && num(&r, "result.memory.live.bytes") == (int64_t)bytes);
    drop(&r);
    /* A code-only swap without a snapshot runs the trapping step on this very domain. */
    patch_ok(h, "cell_flock_leak", IR_F7, IR_F1, "\"probation_ticks\":0,\"snapshot\":\"none\"");
    CHECK(zorn_domain_count(zorn_host_live_domain(h)) == 4 && zorn_domain_bytes(zorn_host_live_domain(h)) == bytes);
    ticks(h, 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.trap", "TRAP_INDEX_OOB"));
    EXPECT(r, num(&r, "result.memory.live.blocks") == 3);
    EXPECT(r, num(&r, "result.memory.live.bytes") == (int64_t)bytes - 1000);
    drop(&r);
    CHECK(state_i64(h, "count") == 3);
    stop(&l);
}

/* swap.terminal-participant (§7.3, §7.8, A29): a known pre-append failure. */
static void test_store_veto_untouched(void)
{
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.grants_set = true; /* nothing granted at start */
    zorn_host_config_add_observer(&cfg, &recorder);
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit};
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    const char *extras[] = {"\"grant\":[\"clock\"],\"probation_ticks\":0", "\"grant\":[\"clock\"],\"probation_ticks\":2"};
    for (size_t i = 0; i < 2; i++) {
        char *before = state_text(h);
        uint64_t tick = zorn_host_tick_count(h);
        nevents = 0;
        store_outcome = ZORN_HOST_STORE_VETO;
        reply_t r = patch(h, "cell_counter_clock", IR_CK, IR_C1, extras[i]);
        expect_error(&r, "E_STORE_WRITE");
        EXPECT(r, flag(&r, "error.details.rolled_back"));
        drop(&r);
        store_outcome = ZORN_HOST_STORE_COMMITTED;
        /* The terminal participant saw the proposed set; nothing of it was published. */
        char want[96];
        snprintf(want, sizeof(want), "store:patch:gen%zu:", i + 2);
        long s = rec_find(want, 0);
        if (s < 0 || !strstr(events[s], ":grants1")) { dump_events(); FAIL("no store call with the proposed grant"); }
        CHECK(rec_count("ev:hist:patch:active") == 0 && rec_count("ev:hist:start:superseded") == 0);
        snprintf(want, sizeof(want), "patch:rolled_back:%zu:E_STORE_WRITE", i + 2);
        EXPECT_LAST(h, want);
        /* Code, state, tick, status and grants exactly as before. */
        expect_untouched(h, before, 1, 0);
        CHECK(zorn_host_tick_count(h) == tick && zorn_host_generation(h) == 1);
        r = inspect(h);
        EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && num(&r, "result.tick") == (int64_t)tick);
        EXPECT(r, count(&r, "result.caps.granted") == 0 && count(&r, "result.history.ring") == 0);
        drop(&r);
        uint32_t grants = 99;
        (void)zorn_host_grants(h, &grants);
        CHECK(grants == 0 && zorn_host_images_loaded(h) == 1);
        free(before);
    }
    /* The vetoed grant is not in effect: the same import without a grant is refused. */
    reply_t r = patch(h, "cell_counter_clock", IR_CK, IR_C1, "\"probation_ticks\":0");
    expect_error(&r, "E_CAP_NOT_GRANTED");
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    stop(&l);
}

/* Appends filler entries until the history holds exactly n (a growth boundary when n is 32). */
static void fill_history(zorn_host_t *h, size_t n)
{
    size_t have;
    (void)zorn_host_history(h, &have);
    CHECK(have <= n);
    for (; have < n; have++) {
        zorn_host_history_entry_t e = {.kind = "exec", .status = "applied"};
        e.fault.invariant_index = -1;
        CHECK(zorn_host_history_append(h, &e) != 0);
    }
}

static const zorn_host_history_entry_t *last_entry(zorn_host_t *h)
{
    size_t n;
    const zorn_host_history_entry_t *hist = zorn_host_history(h, &n);
    CHECK(n > 0);
    return &hist[n - 1];
}

/* history.reserve (§7.3, §7.6): a generation is published only with its history entry. */
static void test_history_reserve(void)
{
    const size_t slot = sizeof(zorn_host_history_entry_t);
    /* The initial generation: no entry, no start. */
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    fail_realloc_size = 32 * slot;
    reply_t r = create_fails(&cfg, "cell_counter_v1");
    EXPECT(r, is_str(&r, "error.code", "E_OOM") && fail_realloc_size == 0);
    drop(&r);

    const char *extra = "\"grant\":[\"clock\"],\"probation_ticks\":2,\"note\":\"reserve-note\"";
    for (int store = 0; store < 2; store++) {
        for (int note = 0; note < 2; note++) {
            reset_recorder();
            config(&cfg);
            cfg.grants_set = true; /* nothing granted at start */
            zorn_host_config_add_observer(&cfg, &recorder);
            if (store) cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit};
            live_host_t l = start(&cfg, "cell_counter_v1");
            zorn_host_t *h = l.h;
            ticks(h, 2);
            fill_history(h, 32);
            char *before = state_text(h);
            uint64_t tick = zorn_host_tick_count(h);
            nevents = 0;
            if (note) fail_strdup_text = "reserve-note";
            else fail_realloc_size = 64 * slot;
            r = patch(h, "cell_counter_clock", IR_CK, IR_C1, extra);
            expect_error(&r, "E_OOM");
            EXPECT(r, !flag(&r, "error.details.rolled_back"));
            drop(&r);
            CHECK(fail_realloc_size == 0 && fail_strdup_text == NULL);
            /* Refused before activation: no generation, no vote, no store call. */
            CHECK(rec_count("ev:activate") == 0 && rec_count("oncommit") == 0);
            CHECK(rec_count("reserve:") == 0 && rec_count("store:") == 0);
            CHECK(rec_count("ev:hist:patch:active") == 0 && rec_count("ev:hist:start:superseded") == 0);
            EXPECT_LAST(h, "patch:rejected:null:E_OOM");
            expect_untouched(h, before, 1, 0); /* code, state, status and grants */
            CHECK(zorn_host_tick_count(h) == tick && zorn_host_generation(h) == 1);
            r = inspect(h);
            EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && count(&r, "result.history.ring") == 0);
            drop(&r);
            free(before);
            /* The refusal consumed no generation number. */
            patch_ok(h, "cell_counter_clock", IR_CK, IR_C1, extra);
            const zorn_host_history_entry_t *e = last_entry(h);
            CHECK(zorn_host_generation(h) == 2 && e->gen == 2 && strcmp(e->status, "active") == 0);
            CHECK(e->note && strcmp(e->note, "reserve-note") == 0 && e->grant && strcmp(e->grant, "clock") == 0);
            stop(&l);
        }
    }

    /* Nothing allocates after the terminal participant committed: failures armed inside
     * it never fire, and the synced generation is recorded in full. */
    reset_recorder();
    config(&cfg);
    cfg.grants_set = true;
    zorn_host_config_add_observer(&cfg, &recorder);
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit};
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    fill_history(h, 32);
    arm_in_commit = true;
    r = patch(h, "cell_counter_clock", IR_CK, IR_C1, extra);
    expect_ok(&r);
    drop(&r);
    CHECK(fail_realloc_size == 64 * slot && fail_strdup_text != NULL);
    reset_recorder();
    const zorn_host_history_entry_t *e = last_entry(h);
    CHECK(zorn_host_generation(h) == 2 && e->gen == 2 && strcmp(e->status, "active") == 0);
    CHECK(e->note && strcmp(e->note, "reserve-note") == 0);
    EXPECT_LAST(h, "patch:active:2:-");
    stop(&l);
}

static int64_t wall_ms(void)
{
    struct timespec t;
    CHECK(clock_gettime(CLOCK_REALTIME, &t) == 0);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* history.retention (§7.6): every entry carries its timestamp (Unix milliseconds). */
static void test_history_timestamps(void)
{
    int64_t t0 = wall_ms();
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 1);
    sleep_ms(3);
    patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    reply_t r = patch(h, "cell_counter_v2", IR_C2, IR_C1, NULL); /* rejected: gen null */
    expect_error(&r, "E_PATCH_STALE_BASE");
    drop(&r);
    patch_ok(h, "cell_counter_v3", IR_C3, IR_C2, "\"probation_ticks\":1");
    sleep_ms(3);
    call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");
    int64_t t1 = wall_ms();
    r = call(h, "history", NULL);
    expect_ok(&r);
    size_t n = count(&r, "result.entries");
    EXPECT(r, n >= 4);
    int64_t prev_seq = 0, prev_ts = 0, first_ts = 0;
    for (size_t i = 0; i < n; i++) {
        char p[64];
        snprintf(p, sizeof(p), "result.entries[%zu].timestamp", i);
        EXPECT(r, zorn_json_kind(at(&r, p)) == ZORN_JSON_I64 || zorn_json_kind(at(&r, p)) == ZORN_JSON_U64);
        int64_t ts = num(&r, p);
        snprintf(p, sizeof(p), "result.entries[%zu].seq", i);
        int64_t seq = num(&r, p);
        if (ts < t0 || ts > t1) FAIL("entry %zu: timestamp %lld outside [%lld, %lld]\n%s", i, (long long)ts,
                                     (long long)t0, (long long)t1, r.text);
        EXPECT(r, seq > prev_seq && ts >= prev_ts);
        if (i == 0) first_ts = ts;
        prev_seq = seq;
        prev_ts = ts;
    }
    EXPECT(r, prev_ts > first_ts); /* the sleeps separate the first and the last entry */
    drop(&r);
    stop(&l);
}

/* history.rollback-snapshot (§7.6, A11, A29) */
static void test_snapshot_rollback_targets(void)
{
    /* (a) A snapshot rollback to a program without the clock keeps the clock granted,
     * and its commit proposes the unchanged full set. */
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.grants_set = true;
    cfg.store = (zorn_host_store_t){.reserve_gen = st_reserve, .commit = st_commit};
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    patch_ok(h, "cell_counter_clock", IR_CK, IR_C1, "\"grant\":[\"clock\"],\"probation_ticks\":0"); /* gen 2 */
    CHECK(last_commit.grant_count == 1);
    ticks(h, 1);
    reply_t r = call(h, "rollback", "{\"mode\":\"snapshot\",\"generation\":1,\"probation_ticks\":0}");
    expect_ok(&r);
    EXPECT(r, num(&r, "result.new_gen") == 3 && num(&r, "result.target_gen") == 1);
    EXPECT(r, num(&r, "result.discarded_ticks") == 1);
    drop(&r);
    CHECK(last_commit.transition == ZORN_HOST_TR_ROLLBACK_SNAPSHOT && last_commit.grant_count == 1);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && count(&r, "result.caps.declared") == 0);
    EXPECT(r, count(&r, "result.caps.granted") == 1 && is_str(&r, "result.caps.granted[0]", "clock"));
    drop(&r);
    CHECK(state_i64(h, "count") == 2 && zorn_host_tick_count(h) == 2);
    /* Still in effect: the clock program is admitted again without a new grant. */
    patch_ok(h, "cell_counter_clock", IR_CK, IR_C1, "\"probation_ticks\":0");
    stop(&l);

    /* (b) A P->P repair on top: an unnamed snapshot rollback skips the newest ring entry
     * (same ir_hash as the active generation) and takes the newest different program. */
    for (uint32_t snapshots = 2; snapshots >= 1; snapshots--) {
        config(&cfg);
        cfg.snapshots = snapshots;
        l = start(&cfg, "cell_counter_v1");
        h = l.h;
        ticks(h, 1);
        patch_ok(h, "cell_counter_v2", IR_C2, IR_C1, "\"probation_ticks\":0");       /* gen 2 */
        ticks(h, 1);                                                                /* count 3 */
        call_ok(h, "rollback", "{\"generation\":1,\"probation_ticks\":0}");          /* gen 3: snapshot of 2 */
        ticks(h, 1);                                                                /* count 4 */
        patch_ok(h, "cell_counter_repair", IR_C1, IR_C1, "\"probation_ticks\":0");   /* gen 4: snapshot of 3 */
        ticks(h, 1);                                                                /* count 105 */
        r = inspect(h);
        EXPECT(r, num(&r, "result.generation") == 4 && is_str(&r, "result.ir_hash", IR_C1));
        EXPECT(r, num(&r, "result.history.ring[2].gen") == 3 && is_str(&r, "result.history.ring[2].ir_hash", IR_C1));
        EXPECT(r, flag(&r, "result.history.ring[2].snapshot"));
        EXPECT(r, num(&r, "result.history.ring[1].gen") == 2 && is_str(&r, "result.history.ring[1].ir_hash", IR_C2));
        EXPECT(r, flag(&r, "result.history.ring[1].snapshot") == (snapshots == 2));
        drop(&r);
        char *before = state_text(h);
        r = call(h, "rollback", "{\"mode\":\"snapshot\",\"probation_ticks\":0}");
        if (snapshots == 2) {
            expect_ok(&r);
            EXPECT(r, num(&r, "result.target_gen") == 2 && num(&r, "result.new_gen") == 5);
            EXPECT(r, num(&r, "result.discarded_ticks") == 2 && is_str(&r, "result.mode", "snapshot"));
            drop(&r);
            CHECK(state_i64(h, "count") == 3 && zorn_host_tick_count(h) == 2);
            r = inspect(h);
            EXPECT(r, is_str(&r, "result.ir_hash", IR_C2) && num(&r, "result.generation") == 5);
            drop(&r);
            EXPECT_LAST(h, "rollback:active:5:-");
        } else {
            /* Gen 2's snapshot is gone; gen 3's (same program) is not a fallback. */
            expect_error(&r, "E_ROLLBACK_UNAVAILABLE");
            EXPECT(r, num(&r, "error.details.generation") == 2);
            drop(&r);
            expect_untouched(h, before, 4, 0);
            CHECK(zorn_host_tick_count(h) == 4 && state_i64(h, "count") == 105);
            r = inspect(h);
            EXPECT(r, is_str(&r, "result.ir_hash", IR_C1));
            drop(&r);
        }
        free(before);
        stop(&l);
    }
}

/* ---- Step timing, deadlines, parking, forced signals, cell stack (tk-9dad93) ---- */

/* host.dt (§7.2, §8.3): with the default --dt nominal, a real gap *between* two
 * steps does not reach dt; the second step still gets tick_ms / 1000. */
static void test_dt_nominal_gap(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    CHECK(cfg.dt_mode == ZORN_DT_NOMINAL);
    live_host_t l = start(&cfg, "cell_counter_v1");
    ticks(l.h, 1);
    CHECK(state_f64(l.h, "last_dt") == 0.016);
    sleep_ms(40);
    ticks(l.h, 1);
    CHECK(state_i64(l.h, "ticks") == 2 && state_f64(l.h, "last_dt") == 0.016);
    reply_t r = inspect(l.h);
    EXPECT(r, is_str(&r, "result.timing.dt", "nominal"));
    drop(&r);
    stop(&l);
}

/* host.tick-control (§7.2, §7.5, §8.2): `tick {count:3}` whose second step exceeds
 * --step-deadline-ms parks with E_STEP_TIMEOUT; no third step runs and only the
 * first step counts. The second step polls, so the deadline is cooperative. */
static void test_tick_timeout(void)
{
    zorn_host_config_t cfg;
    config(&cfg);
    cfg.step_deadline_ms = 100; /* far above the plain first step, even under ASan */
    live_host_t l = start(&cfg, "cell_counter_v1");
    zorn_host_t *h = l.h;
    patch_ok(h, "cell_tm_stall", IR_TM_STALL, IR_C1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    CHECK(timing_steps(h) == 0);
    reply_t r = call(h, "tick", "{\"count\":3}");
    expect_error(&r, "E_STEP_TIMEOUT");
    EXPECT(r, num(&r, "error.details.ticks_run") == 1 && is_str(&r, "error.details.fault.phase", "step"));
    EXPECT(r, is_str(&r, "error.details.fault.kind", "trap") &&
              is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    EXPECT(r, is_str(&r, "error.details.fault.function", "counter.step") &&
              is_str(&r, "error.details.fault.expr", "while true"));
    EXPECT(r, num(&r, "error.details.fault.tick") == 1 && num(&r, "error.details.fault.gen") == 2);
    EXPECT(r, !flag(&r, "error.details.fault.tainted"));
    drop(&r);
    CHECK(zorn_host_status(h) == ZORN_HOST_PARKED && zorn_host_tick_count(h) == 1);
    /* The second step wrote before it spun; a third step would have made ticks 3. */
    CHECK(state_i64(h, "ticks") == 2 && state_i64(h, "count") == 2);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && num(&r, "result.tick") == 1);
    EXPECT(r, num(&r, "result.timing.steps") == 2 && num(&r, "result.timing.step_deadline_ms") == 100);
    EXPECT(r, num(&r, "result.timing.last_step_ns") >= 100 * 1000000LL);
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_DEADLINE") && !flag(&r, "result.tainted"));
    drop(&r);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_NOT_PAUSED");
    drop(&r);
    CHECK(zorn_host_tick_count(h) == 1 && timing_steps(h) == 2 && state_i64(h, "ticks") == 2);
    stop(&l);
}

/* host.tick-control (§7.2, §8.2): inspect's step timing. cell_tm_sched's steps
 * busy-wait 15, 30 and 5 ms on the imported clock.
 *
 * Tolerances. Lower bounds are exact: the clock the cell reads is published
 * from the same monotonic clock no earlier than the guard's start, so a step
 * that waits D ms on it is measured >= D. Upper bounds are generous: a step
 * overshoots only by scheduling delay and the watchdog's clock refresh (<= 10 ms
 * when idle), so D + 250 ms tolerates ASan and a loaded machine while still
 * catching a wrong unit. max and avg are checked exactly against the three
 * last_step_ns values observed after each single step. */
#define TM_SLACK_NS (250 * 1000000LL)
static int64_t monotonic_ns(void)
{
    struct timespec t;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return (int64_t)t.tv_sec * 1000000000LL + t.tv_nsec;
}

static void test_step_timing(void)
{
    live_host_t l = start_default("cell_counter_v1");
    zorn_host_t *h = l.h;
    patch_ok(h, "cell_tm_sched", IR_TM_SCHED, IR_C1, "\"grant\":[\"clock\"],\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    CHECK(timing_steps(h) == 0); /* init and a zero-tick patch run no step */
    reply_t none = inspect(h);
    EXPECT(none, num(&none, "result.timing.last_step_start_ns") == 0 &&
                 num(&none, "result.timing.last_step_end_ns") == 0);
    drop(&none);
    const int64_t want_ms[3] = {TM_SCHED_MS_1, TM_SCHED_MS_2, TM_SCHED_MS_3};
    int64_t seen[3], max = 0, total = 0, previous_end = 0;
    for (int i = 0; i < 3; i++) {
        int64_t before = monotonic_ns();
        call_ok(h, "tick", NULL);
        int64_t after = monotonic_ns();
        reply_t r = inspect(h);
        EXPECT(r, num(&r, "result.timing.steps") == i + 1);
        seen[i] = num(&r, "result.timing.last_step_ns");
        int64_t want = want_ms[i] * 1000000LL;
        if (seen[i] < want || seen[i] >= want + TM_SLACK_NS)
            FAIL("step %d: last_step_ns %lld, expected [%lld, %lld)", i + 1, (long long)seen[i],
                 (long long)want, (long long)(want + TM_SLACK_NS));
        /* The step's monotonic bounds lie within the tick request and contain its guarded run. */
        int64_t start = num(&r, "result.timing.last_step_start_ns");
        int64_t end = num(&r, "result.timing.last_step_end_ns");
        EXPECT(r, before <= start && start <= end && end <= after && end - start >= seen[i] &&
                  start >= previous_end);
        previous_end = end;
        drop(&r);
        if (seen[i] > max) max = seen[i];
        total += seen[i];
    }
    CHECK(state_i64(h, "ticks") == 3);
    reply_t r = inspect(h);
    EXPECT(r, num(&r, "result.timing.steps") == 3 && num(&r, "result.timing.last_step_ns") == seen[2]);
    EXPECT(r, num(&r, "result.timing.max_step_ns") == max && max >= TM_SCHED_MS_2 * 1000000LL);
    EXPECT(r, num(&r, "result.timing.avg_step_ns") == total / 3);
    EXPECT(r, total >= (TM_SCHED_MS_1 + TM_SCHED_MS_2 + TM_SCHED_MS_3) * 1000000LL);
    drop(&r);
    stop(&l);
}

/* host.park (§7.5): a steady-state step that writes the state and then spins on
 * safepoints parks by TRAP_DEADLINE (--step-deadline-ms) or TRAP_INTERRUPT. The
 * state keeps what the step wrote, and later ticks do not call step. */
static void test_park_spin_state(void)
{
    for (int by_interrupt = 0; by_interrupt < 2; by_interrupt++) {
        zorn_host_config_t cfg;
        config(&cfg);
        if (!by_interrupt) cfg.step_deadline_ms = 100;
        live_host_t l = start(&cfg, "cell_counter_v1");
        zorn_host_t *h = l.h;
        patch_ok(h, "cell_tm_stall", IR_TM_STALL, IR_C1, "\"probation_ticks\":0");
        ticks(h, 1);
        CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && zorn_host_tick_count(h) == 1);
        interrupter_t x = {h, 50, false};
        pthread_t thread;
        if (by_interrupt) CHECK(pthread_create(&thread, NULL, interrupt_later, &x) == 0);
        ticks(h, 1); /* the second step spins */
        if (by_interrupt) CHECK(pthread_join(thread, NULL) == 0 && x.hit);
        CHECK(zorn_host_status(h) == ZORN_HOST_PARKED);
        reply_t r = inspect(h);
        EXPECT(r, is_str(&r, "result.status", "parked") && is_str(&r, "result.last_fault.kind", "trap"));
        EXPECT(r, is_str(&r, "result.last_fault.trap", by_interrupt ? "TRAP_INTERRUPT" : "TRAP_DEADLINE"));
        EXPECT(r, is_str(&r, "result.last_fault.function", "counter.step") &&
                  is_str(&r, "result.last_fault.expr", "while true"));
        EXPECT(r, num(&r, "result.last_fault.tick") == 1 && !flag(&r, "result.last_fault.tainted"));
        EXPECT(r, num(&r, "result.timing.steps") == 2 && num(&r, "result.tick") == 1);
        drop(&r);
        /* What the step wrote before it spun is kept: count, ticks and last_dt. */
        CHECK(state_i64(h, "count") == 2 && state_i64(h, "ticks") == 2 && state_f64(h, "last_dt") == 0.016);
        ticks(h, 3);
        CHECK(zorn_host_tick_count(h) == 1 && timing_steps(h) == 2);
        CHECK(state_i64(h, "count") == 2 && state_i64(h, "ticks") == 2);
        stop(&l);
    }
}

/* Forced signals (§7.4, §8.2, §8.4). Must be the first test of the run that
 * raises a native signal: the guard's taint is process-wide. */
static void test_forced_signals(void)
{
    /* A forced migration timeout rejects the candidate before activation and taints the process. */
    reset_recorder();
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "cell_flock_v1");
    zorn_host_t *h = l.h;
    ticks(h, 2);
    char *before = state_text(h);
    reply_t r = inspect(h);
    EXPECT(r, !flag(&r, "result.tainted") && is_null(&r, "result.restart_advice"));
    drop(&r);
    nevents = 0;
    zorn_guard_set_grace(zorn_host_guard(h), 20);
    r = patch(h, "cell_flock_migforced", IR_F4F, IR_F1, "\"deadline_ms\":20");
    expect_error(&r, "E_MIGRATION_TIMEOUT");
    EXPECT(r, !flag(&r, "error.details.rolled_back") && flag(&r, "error.details.fault.forced"));
    EXPECT(r, is_str(&r, "error.details.fault.kind", "signal") &&
              is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    EXPECT(r, is_str(&r, "error.details.fault.phase", "migrate") && is_null(&r, "error.details.fault.site"));
    EXPECT(r, flag(&r, "error.details.fault.tainted") && num(&r, "error.details.fault.tick") == 2 &&
              num(&r, "error.details.fault.gen") == 1);
    EXPECT(r, !flag(&r, "error.details.fault.validation.valid") &&
              is_str(&r, "error.details.fault.validation.reason", "invalid counts"));
    drop(&r);
    CHECK(rec_count("ev:activate") == 0 && rec_count("oncommit:patch") == 0);
    EXPECT_LAST(h, "patch:rejected:null:E_MIGRATION_TIMEOUT");
    expect_untouched(h, before, 1, 0);
    free(before);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_F1) && num(&r, "result.tick") == 2);
    EXPECT(r, flag(&r, "result.tainted") && recommends_restart(&r));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    stop(&l);

    /* A forced step timeout parks the cell. */
    config(&cfg);
    cfg.step_deadline_ms = 20;
    l = start(&cfg, "cell_counter_v1");
    h = l.h;
    patch_ok(h, "cell_counter_spin", IR_CS, IR_C1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    zorn_guard_set_grace(zorn_host_guard(h), 20);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_STEP_TIMEOUT");
    EXPECT(r, flag(&r, "error.details.fault.forced") && is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    EXPECT(r, flag(&r, "error.details.fault.tainted"));
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.status", "parked") && flag(&r, "result.tainted"));
    EXPECT(r, !is_null(&r, "result.restart_advice") && recommends_restart(&r));
    EXPECT(r, flag(&r, "result.last_fault.forced") && flag(&r, "result.last_fault.validation.valid"));
    drop(&r);
    stop(&l);

    /* A forced probation timeout: E_PROBATION_TIMEOUT with the forced fault, rolled back. */
    config(&cfg);
    l = start(&cfg, "cell_counter_v1");
    h = l.h;
    ticks(h, 2);
    zorn_guard_set_grace(zorn_host_guard(h), 20);
    r = patch(h, "cell_counter_spin", IR_CS, IR_C1, "\"deadline_ms\":20");
    expect_error(&r, "E_PROBATION_TIMEOUT");
    EXPECT(r, flag(&r, "error.details.rolled_back") && flag(&r, "error.details.fault.forced"));
    EXPECT(r, is_str(&r, "error.details.fault.kind", "signal") &&
              is_str(&r, "error.details.fault.trap", "TRAP_DEADLINE"));
    EXPECT(r, is_str(&r, "error.details.fault.phase", "probation") && is_null(&r, "error.details.fault.site"));
    drop(&r);
    EXPECT_LAST(h, "patch:rolled_back:2:E_PROBATION_TIMEOUT");
    CHECK(zorn_host_status(h) == ZORN_HOST_RUNNING && zorn_host_generation(h) == 1);
    CHECK(state_i64(h, "count") == 2); /* the pre-patch state */
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.ir_hash", IR_C1) && recommends_restart(&r));
    drop(&r);
    ticks(h, 1);
    CHECK(state_i64(h, "count") == 3);
    stop(&l);

    /* A tier-2 null dereference is reported as TRAP_SIGNAL with code 100 + signo. */
    l = start_default("cell_counter_v1");
    h = l.h;
    patch_ok(h, "cell_counter_null", IR_CN, IR_C1, "\"probation_ticks\":0");
    call_ok(h, "pause", NULL);
    r = call(h, "tick", NULL);
    expect_error(&r, "E_STEP_TRAP");
    EXPECT(r, is_str(&r, "error.details.fault.kind", "signal") &&
              is_str(&r, "error.details.fault.trap", "TRAP_SIGNAL"));
    EXPECT(r, !flag(&r, "error.details.fault.forced") && num(&r, "error.details.fault.signal") > 0);
    EXPECT(r, num(&r, "error.details.fault.code") == 100 + num(&r, "error.details.fault.signal"));
    drop(&r);
    r = inspect(h);
    EXPECT(r, is_str(&r, "result.last_fault.trap", "TRAP_SIGNAL") && recommends_restart(&r));
    drop(&r);
    stop(&l);
}

/* Cell stack at start-up (§6, §7.4): on a cell thread with a known stack of at
 * most 2F + H bytes, zorn_host_create fails with E_INIT_FAILED before any cell code
 * runs (cell_tm_initlog's init would log "tm-init"). */
static void *create_on_small_stack(void *arg)
{
    zorn_host_config_t cfg;
    config(&cfg);
    zorn_host_config_add_observer(&cfg, &recorder);
    *(reply_t *)arg = create_fails(&cfg, "cell_tm_initlog");
    return NULL;
}

static void *start_on_stack(void *arg)
{
    (void)arg;
    live_host_t l = start_default("cell_tm_initlog");
    ticks(l.h, 1);
    CHECK(state_i64(l.h, "count") == 1);
    stop(&l);
    return NULL;
}

static void test_cell_stack(void)
{
    const size_t reserve = 2 * (size_t)ZORN_STACK_FRAME_MAX + ZORN_STACK_HOST_MAX; /* 2F + H */
    const size_t sizes[] = {reserve / 2, reserve};
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        reset_recorder();
        reply_t r;
        CHECK(zorn_host_run_cell_thread(sizes[i], create_on_small_stack, &r, NULL) == 0);
        EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED") && strstr(str(&r, "error.message"), "stack"));
        drop(&r);
        CHECK(nevents == 0); /* no init log line, no activation, history or status event */
    }
    /* Control: 1 MiB above 2F + H leaves room for the host's own path; init runs. */
    reset_recorder();
    CHECK(zorn_host_run_cell_thread(reserve + 1024 * 1024, start_on_stack, NULL, NULL) == 0);
    CHECK(rec_find("log:tm-init", 0) >= 0);
}

typedef int (*callback_test_fn)(int32_t, void *, int32_t *);
static callback_test_fn callback_test_call;
static int32_t callback_during_commit;
static bool callback_observer(void *user, zorn_host_t *host, const zorn_host_commit_t *commit,
                              zorn_host_error_t *err)
{
    (void)user;
    (void)host;
    (void)err;
    if (commit->transition != ZORN_HOST_TR_START && callback_during_commit) {
        int32_t result = 0;
        CHECK(callback_test_call(10, NULL, &result) == 0 && result == callback_during_commit);
    }
    return true;
}
typedef struct callback_test_worker {
    _Atomic int flags[2];
    int status;
    int32_t result;
} callback_test_worker_t;

static void *callback_test_blocked(void *arg)
{
    callback_test_worker_t *worker = arg;
    worker->status = callback_test_call(10, worker->flags, &worker->result);
    return NULL;
}

static void *callback_test_release_on_shutdown(void *arg)
{
    callback_test_worker_t *worker = arg;
    int32_t result;
    while (!callback_test_call(10, NULL, &result)) sleep_ms(1);
    atomic_store(&worker->flags[1], 1);
    return NULL;
}

static void test_callback_dispatch(void)
{
    char adapter[1024];
    CHECK(realpath(fx("callback_adapter"), adapter));
    const char *why = NULL;
    CHECK(zorn_platform_load_native(adapter, &why));
    void *handle = dlopen(adapter, RTLD_NOW | RTLD_LOCAL);
    CHECK(handle);
    void *symbol = dlsym(handle, "callback_test_call");
    memcpy(&callback_test_call, &symbol, sizeof callback_test_call);
    CHECK(callback_test_call);

    zorn_host_config_t cfg;
    config(&cfg);
    reset_recorder();
    veto_next = false;
    const zorn_host_observer_t callback_recorder = {NULL, callback_observer, NULL};
    zorn_host_config_add_observer(&cfg, &callback_recorder);
    zorn_host_config_add_observer(&cfg, &recorder);
    live_host_t l = start(&cfg, "callback_v1");
    int32_t result = 0;
    CHECK(callback_test_call(10, NULL, &result) == 0 && result == 11);
    CHECK(callback_test_call(INT32_MIN, NULL, &result) != 0);
    ticks(l.h, 1);
    CHECK(state_i64(l.h, "count") == 11);

    callback_test_worker_t worker = {0};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, callback_test_blocked, &worker) == 0);
    while (!atomic_load(&worker.flags[0])) sleep_ms(1);

    veto_next = true;
    callback_during_commit = 11;
    reply_t r = patch(l.h, "callback_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    expect_error(&r, "E_STORE_WRITE");
    drop(&r);
    veto_next = false;
    CHECK(callback_test_call(10, NULL, &result) == 0 && result == 11);
    patch_ok(l.h, "callback_v2", IR_C2, IR_C1, "\"probation_ticks\":0");
    CHECK(callback_test_call(10, NULL, &result) == 0 && result == 12);
    callback_during_commit = 0;
    ticks(l.h, 1);
    CHECK(state_i64(l.h, "count") == 12);

    r = patch(l.h, "callback_removed", IR_C3, IR_C2, "\"probation_ticks\":0");
    expect_error(&r, "E_CALLBACK_MISMATCH");
    drop(&r);
    r = patch(l.h, "callback_mismatch", IR_C3, IR_C2, "\"probation_ticks\":0");
    expect_error(&r, "E_CALLBACK_MISMATCH");
    drop(&r);
    CHECK(callback_test_call(10, NULL, &result) == 0 && result == 12);

    uint64_t previous = 1, current = 3;
    for (unsigned i = 0; i < 10; i++) {
        r = call(l.h, "rollback", "{\"generation\":%llu,\"probation_ticks\":0}",
                 (unsigned long long)previous);
        expect_ok(&r);
        uint64_t next = (uint64_t)num(&r, "result.new_gen");
        drop(&r);
        CHECK(callback_test_call(10, NULL, &result) == 0 && result == (i % 2 ? 12 : 11));
        previous = current;
        current = next;
    }
    atomic_store(&worker.flags[1], 1);
    CHECK(pthread_join(thread, NULL) == 0);
    CHECK(worker.status == 0 && worker.result == 11);
    callback_test_worker_t closing = {0};
    pthread_t releaser;
    CHECK(pthread_create(&thread, NULL, callback_test_blocked, &closing) == 0);
    while (!atomic_load(&closing.flags[0])) sleep_ms(1);
    CHECK(pthread_create(&releaser, NULL, callback_test_release_on_shutdown, &closing) == 0);
    stop(&l);
    CHECK(pthread_join(releaser, NULL) == 0);
    CHECK(pthread_join(thread, NULL) == 0);
    CHECK(closing.status == 0 && closing.result == 12);
    CHECK(callback_test_call(10, NULL, &result) != 0);
    r = create_fails(&cfg, "callback_v1");
    expect_error(&r, "E_CALLBACK_BIND");
    drop(&r);
    CHECK(dlclose(handle) == 0);
}

/* ---- main ------------------------------------------------------------------------ */

static void *cell_main(void *arg)
{
    (void)arg;
    static const struct { const char *name; void (*fn)(void); } tests[] = {
        {"basics", test_basics}, {"swaps", test_swaps}, {"staging", test_staging}, {"gates", test_gates},
        {"binary_staging", test_binary_staging},
        {"migration_failures", test_migration_failures}, {"phase_trace", test_phase_trace}, {"probation", test_probation},
        {"snapshot_none", test_snapshot_none}, {"park", test_park}, {"on_fault", test_on_fault},
        {"rollback", test_rollback}, {"history", test_history}, {"loading_safety", test_loading_safety},
        {"dt", test_dt}, {"lifecycle", test_lifecycle}, {"extension", test_extension},
        {"quotas", test_quotas}, {"building_blocks", test_building_blocks},
        {"start_after_init_failure", test_start_after_init_failure}, {"tick_control", test_tick_control},
        {"tick_invariant_fault", test_tick_invariant_fault},
        {"tick_config", test_tick_config}, {"dt_interval", test_dt_interval},
        {"on_fault_no_snapshot", test_on_fault_no_snapshot}, {"host_quota", test_host_quota},
        {"trap_reclaim", test_trap_reclaim}, {"private_image", test_private_image},
        {"load_import_gates", test_load_import_gates}, {"migrate_snapshot", test_migrate_snapshot},
        {"snapshot_option", test_snapshot_option}, {"candidate_invariants", test_candidate_invariants},
        {"probation_checks", test_probation_checks},
        {"candidate_fault_tick", test_candidate_fault_tick}, {"terminal_participant", test_terminal_participant},
        {"retention", test_retention}, {"snapshot_gap", test_snapshot_gap},
        {"rollback_trials", test_rollback_trials},
        {"reclaim_domains", test_reclaim_domains},
        {"store_veto_untouched", test_store_veto_untouched},
        {"history_timestamps", test_history_timestamps}, {"history_reserve", test_history_reserve},
        {"snapshot_rollback_targets", test_snapshot_rollback_targets},
        {"snapshot_rollback_oom", test_snapshot_rollback_oom},
        {"dt_nominal_gap", test_dt_nominal_gap}, {"tick_timeout", test_tick_timeout},
        {"step_timing", test_step_timing}, {"park_spin_state", test_park_spin_state},
        {"cell_stack", test_cell_stack}, {"log_boundary", test_log_boundary}, {"run_once", test_run_once},
        /* A native signal taints the process: the tests that raise one come last. */
        {"forced_signals", test_forced_signals}, /* first: asserts the process is not yet tainted */
        {"invalid_state", test_invalid_state},
        {"tier2", test_tier2}, /* last: a tier-2 event taints the process */
        {"callback_dispatch", test_callback_dispatch},
    };
    const char *only = getenv("ZORN_TEST_HOST_ONLY");
    for (size_t i = 0; i < sizeof(tests) / sizeof(tests[0]); i++) {
        if (only && strcmp(only, tests[i].name) != 0) continue;
        tests[i].fn();
        fprintf(stderr, "  host: %s ok\n", tests[i].name);
    }
    return NULL;
}

int main(void)
{
    const struct rlimit no_core = {0, 0};
    CHECK(setrlimit(RLIMIT_CORE, &no_core) == 0);
    alarm(120);
    build_dir = getenv("ZORN_BUILD_DIR");
    if (!build_dir) build_dir = "build";
    const char *tmp = getenv("TMPDIR");
    snprintf(tmp_root, sizeof(tmp_root), "%s/zorn-test-host-XXXXXX", tmp && *tmp ? tmp : "/tmp");
    CHECK(mkdtemp(tmp_root));
    zorn_platform_set_log_sink(log_sink, NULL);

    /* The initial thread grows its stack on demand: the guard refuses it. */
    zorn_host_config_t cfg;
    config(&cfg);
    reply_t r = create_fails(&cfg, "cell_counter_v1");
    EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED"));
    drop(&r);

    CHECK(zorn_host_run_cell_thread(0, cell_main, NULL, NULL) == 0);
    zorn_platform_set_log_sink(NULL, NULL);
    CHECK(rmdir(tmp_root) == 0);
    return 0;
}
