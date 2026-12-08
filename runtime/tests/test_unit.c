#define _GNU_SOURCE
#include "zorn_platform.h"
#include "zorn_reflect.h"
#include "zorn_unit.h"
#include "fixtures/unit_fixture.h"

#include <dirent.h>
#include <fcntl.h>
#include <pthread.h>
#include <link.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #cond); abort(); \
} } while (0)
#define EXPECT(r, cond) do { if (!(cond)) { \
    fprintf(stderr, "%s:%d: %s\n%s\n", __FILE__, __LINE__, #cond, zorn_json_data(&(r)->json)); abort(); \
} } while (0)

static const char *build;

static bool fake_window_watermark;
bool __real_zorn_window_observation_watermark(void *resources, uint64_t *sequence);
bool __wrap_zorn_window_observation_watermark(void *resources, uint64_t *sequence)
{
    if (!fake_window_watermark) return __real_zorn_window_observation_watermark(resources, sequence);
    *sequence = 42;
    return true;
}

static const char *fixture(const char *name)
{
    static char path[1024];
    int n = snprintf(path, sizeof(path), "%s/tests/fixtures/%s.so", build, name);
    CHECK(n > 0 && (size_t)n < sizeof(path));
    return path;
}

typedef struct {
    zorn_json_t json;
    zorn_json_doc_t doc;
} reply_t;

static reply_t call(zorn_host_t *h, const char *method, const char *params)
{
    char req[2048];
    int n = snprintf(req, sizeof(req), "{\"v\":1,\"id\":\"test\",\"method\":\"%s\",\"params\":%s}", method, params);
    zorn_json_doc_t doc = {0};
    CHECK(n > 0 && (size_t)n < sizeof(req) && zorn_json_parse(&doc, req, (size_t)n, NULL));
    reply_t r = {0};
    zorn_host_request(h, &doc, zorn_json_root(&doc), &r.json);
    zorn_json_doc_destroy(&doc);
    CHECK(zorn_json_data(&r.json));
    CHECK(zorn_json_parse(&r.doc, zorn_json_data(&r.json), zorn_json_size(&r.json), NULL));
    return r;
}

static void drop(reply_t *r)
{
    zorn_json_doc_destroy(&r->doc);
    zorn_json_destroy(&r->json);
}

static const zorn_json_value_t *at(const reply_t *r, const char *path)
{
    const zorn_json_value_t *v = zorn_json_root(&r->doc);
    for (const char *p = path; v && *p;) {
        size_t n = strcspn(p, ".");
        if (zorn_json_kind(v) == ZORN_JSON_ARRAY) {
            size_t index = strtoul(p, NULL, 10);
            const zorn_json_value_t *child = zorn_json_first(v);
            while (child && index--) child = zorn_json_next(v, child);
            v = child;
        } else {
            v = zorn_json_get_n(&r->doc, v, p, n);
        }
        p += n + (p[n] == '.');
    }
    return v;
}

static bool text_is(const reply_t *r, const char *path, const char *want)
{
    const char *s = zorn_json_get_string(&r->doc, at(r, path), NULL);
    return s && strcmp(s, want) == 0;
}

static bool flag(const reply_t *r, const char *path)
{
    bool result;
    EXPECT(r, zorn_json_get_bool(at(r, path), &result));
    return result;
}

static uint64_t unum(const reply_t *r, const char *path)
{
    uint64_t result;
    EXPECT(r, zorn_json_get_u64(at(r, path), &result));
    return result;
}

static int64_t sint(const reply_t *r, const char *path)
{
    int64_t result;
    EXPECT(r, zorn_json_get_i64(at(r, path), &result));
    return result;
}

static double real(const reply_t *r, const char *path)
{
    double result;
    EXPECT(r, zorn_json_get_f64(at(r, path), &result));
    return result;
}

static void error_is(const reply_t *r, const char *code)
{
    EXPECT(r, !flag(r, "ok") && text_is(r, "error.code", code));
}

typedef struct {
    zorn_host_t *host;
    char dir[64];
    unsigned logs, exec_entries;
} test_host_t;

typedef struct { const char *dir; size_t len, count; } mappings_t;

static int count_mapping(struct dl_phdr_info *info, size_t size, void *arg)
{
    (void)size;
    mappings_t *m = arg;
    if (strncmp(info->dlpi_name, m->dir, m->len) == 0 && info->dlpi_name[m->len] == '/')
        m->count++;
    return 0;
}

static void images(const test_host_t *t, size_t expected)
{
    if (t->host) CHECK(zorn_host_images_loaded(t->host) == expected);
    DIR *dir = opendir(t->dir);
    CHECK(dir);
    size_t files = 0;
    for (const struct dirent *entry; (entry = readdir(dir));)
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, "..")) files++;
    CHECK(closedir(dir) == 0);
    mappings_t m = {t->dir, strlen(t->dir), 0};
    dl_iterate_phdr(count_mapping, &m);
    CHECK(files == expected && m.count == expected);
}

static reply_t unit(test_host_t *t, const char *method, const char *name, const char *base, const char *extras)
{
    char params[1536];
    int n = snprintf(params, sizeof(params), "{\"so_path\":\"%s\",\"base_ir_hash\":\"%s\"%s}",
                     fixture(name), base, extras);
    CHECK(n > 0 && (size_t)n < sizeof(params));
    size_t before = zorn_host_images_loaded(t->host);
    reply_t r = call(t->host, method, params);
    images(t, before);
    return r;
}

static void log_message(void *user, const char *bytes, size_t len)
{
    test_host_t *t = user;
    CHECK(len == 9 && memcmp(bytes, "unit-exec", len) == 0);
    t->logs++;
}

static void notify(void *user, zorn_host_t *host, const zorn_host_event_t *event)
{
    test_host_t *t = user;
    if (event->kind != ZORN_HOST_EV_HISTORY || strcmp(event->entry->kind, "exec")) return;
    CHECK(event->entry->has_gen && event->entry->gen == zorn_host_generation(host));
    CHECK(strcmp(event->entry->status, "applied") == 0 && event->entry->source);
    CHECK(strcmp(event->entry->source, UNIT_EXEC_SOURCE) == 0 ||
          strcmp(event->entry->source, UNIT_REPAIR_SOURCE) == 0);
    t->exec_entries++;
}

static void start(test_host_t *t, const char *name, size_t quota)
{
    strcpy(t->dir, "/tmp/zorn-unit-XXXXXX");
    CHECK(mkdtemp(t->dir));
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.gen_dir = t->dir;
    cfg.so_path = fixture(name);
    cfg.mem_limit = quota;
    const zorn_host_observer_t observer = {.on_event = notify, .user = t};
    CHECK(zorn_host_config_add_observer(&cfg, &observer));
    zorn_platform_set_log_sink(log_message, t);
    zorn_json_t json = {0};
    t->host = zorn_host_create(&cfg, &json);
    if (!t->host) fprintf(stderr, "host creation failed: %s\n", zorn_json_data(&json));
    CHECK(t->host);
    zorn_json_destroy(&json);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_ext_unit.post_create(t->host, &err));
    images(t, 1);
}

static void stop(test_host_t *t)
{
    zorn_host_destroy(t->host);
    t->host = NULL;
    zorn_platform_set_log_sink(NULL, NULL);
    images(t, 0);
    CHECK(rmdir(t->dir) == 0);
}

static void patch(test_host_t *t, const char *name, const char *ir, const char *base)
{
    char params[1536];
    int n = snprintf(params, sizeof(params),
                     "{\"so_path\":\"%s\",\"ir_hash\":\"%s\",\"base_ir_hash\":\"%s\",\"probation_ticks\":0}",
                     fixture(name), ir, base);
    CHECK(n > 0 && (size_t)n < sizeof(params));
    reply_t r = call(t->host, "patch", params);
    EXPECT(&r, flag(&r, "ok") && unum(&r, "result.new_gen") == 2);
    drop(&r);
    images(t, 2);
}

static const unit_state_t *live(const test_host_t *t)
{
    return zorn_host_live_state(t->host);
}

static void step(test_host_t *t, int64_t want)
{
    uint64_t tick = zorn_host_tick_count(t->host);
    zorn_host_tick(t->host);
    CHECK(zorn_host_status(t->host) == ZORN_HOST_RUNNING && live(t)->amount == want);
    CHECK(zorn_host_tick_count(t->host) == tick + 1);
}

typedef struct {
    unit_state_t root;
    int64_t slots[16];
    uint32_t gens[16];
    size_t bytes, blocks, history;
    uint64_t tick;
    int status;
    bool dirty;
} state_copy_t;

static state_copy_t save(const test_host_t *t)
{
    const unit_state_t *s = live(t);
    state_copy_t c = {0};
    memcpy(&c.root, s, sizeof(c.root));
    CHECK(s->items.cap <= 16 && s->items.stride == sizeof(c.slots[0]));
    memcpy(c.slots, s->items.slots, s->items.cap * sizeof(c.slots[0]));
    memcpy(c.gens, s->items.gens, s->items.cap * sizeof(c.gens[0]));
    c.bytes = zorn_domain_bytes(zorn_host_live_domain(t->host));
    c.blocks = zorn_domain_count(zorn_host_live_domain(t->host));
    (void)zorn_host_history(t->host, &c.history);
    c.tick = zorn_host_tick_count(t->host);
    c.status = zorn_host_status(t->host);
    c.dirty = zorn_host_dirty_since_parent(t->host);
    return c;
}

static void unchanged(const test_host_t *t, state_copy_t c)
{
    const unit_state_t *s = live(t);
    /* The clone relocates the two buffers; all other bytes must round trip unchanged. */
    c.root.items.slots = s->items.slots;
    c.root.items.gens = s->items.gens;
    CHECK(memcmp(&c.root, s, sizeof(*s)) == 0);
    CHECK(memcmp(c.slots, s->items.slots, s->items.cap * sizeof(c.slots[0])) == 0);
    CHECK(memcmp(c.gens, s->items.gens, s->items.cap * sizeof(c.gens[0])) == 0);
    CHECK(zorn_domain_bytes(zorn_host_live_domain(t->host)) == c.bytes);
    CHECK(zorn_domain_count(zorn_host_live_domain(t->host)) == c.blocks);
    CHECK(zorn_host_tick_count(t->host) == c.tick && zorn_host_status(t->host) == c.status);
    CHECK(zorn_host_dirty_since_parent(t->host) == c.dirty && zorn_host_generation(t->host) == 2);
    size_t history;
    (void)zorn_host_history(t->host, &history);
    CHECK(history == c.history);
}

static void typed_eval(test_host_t *t, int64_t amount)
{
    state_copy_t before = save(t);
    const unit_state_t *root = live(t);
    reply_t r = unit(t, "eval", "unit_eval", UNIT_IR2, "");
    CHECK(live(t) == root);
    EXPECT(&r, flag(&r, "ok") && !flag(&r, "result.truncated"));
    EXPECT(&r, text_is(&r, "result.type", "UnitResult") && text_is(&r, "result.type_hash", UNIT_RESULT));
    EXPECT(&r, flag(&r, "result.value.flag") && text_is(&r, "result.value.choice", "High"));
    EXPECT(&r, sint(&r, "result.value.i8") == INT8_MIN && sint(&r, "result.value.i16") == INT16_MIN);
    EXPECT(&r, sint(&r, "result.value.i32") == INT32_MIN && sint(&r, "result.value.i64") == INT64_MIN);
    EXPECT(&r, unum(&r, "result.value.u8") == UINT8_MAX && unum(&r, "result.value.u16") == UINT16_MAX);
    EXPECT(&r, unum(&r, "result.value.u32") == UINT32_MAX && unum(&r, "result.value.u64") == UINT64_MAX);
    EXPECT(&r, unum(&r, "result.value.usize") == 65537);
    EXPECT(&r, real(&r, "result.value.f32") == 0.125 && real(&r, "result.value.f64") == 3.0);
    EXPECT(&r, unum(&r, "result.value.a.64") == 45 && unum(&r, "result.value.b.64") == 67);
    EXPECT(&r, !at(&r, "result.value.a.65") && !at(&r, "result.value.b.65"));
    EXPECT(&r, sint(&r, "result.value.some.some") == amount);
    EXPECT(&r, zorn_json_kind(at(&r, "result.value.none")) == ZORN_JSON_NULL);
    EXPECT(&r, unum(&r, "result.value.handle.index") == 0 && unum(&r, "result.value.handle.gen") == 1);
    drop(&r);
    unchanged(t, before);
}

/* A Copy payload-enum result (DESIGN.md §10.6.3, §8.7), and a unit whose type
 * table has an inconsistent payload-enum entry, refused before it runs. */
static void payload_eval(test_host_t *t, int64_t amount)
{
    state_copy_t before = save(t);
    reply_t r = unit(t, "eval", "unit_eval_payload", UNIT_IR2, "");
    EXPECT(&r, flag(&r, "ok") && !flag(&r, "result.truncated"));
    EXPECT(&r, text_is(&r, "result.type", "ParseResult") && text_is(&r, "result.type_hash", H64("bd000030")));
    EXPECT(&r, sint(&r, "result.value.Ok") == amount && !at(&r, "result.value.Err"));
    drop(&r);
    r = unit(t, "eval", "unit_eval_badtype", UNIT_IR2, "");
    error_is(&r, "E_LOAD_FAILED");
    EXPECT(&r, text_is(&r, "error.message",
                       "malformed unit descriptor: type 2: payload enum variant has an unknown payload type"));
    EXPECT(&r, unum(&r, "error.details.type_index") == 2);
    drop(&r);
    unchanged(t, before);
}

static uint64_t now_ns(void)
{
    struct timespec ts;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}

/* Runs a failing unit and returns the wall-clock time of the request in nanoseconds. */
static uint64_t fault(test_host_t *t, bool exec, const char *code, const char *trap, bool short_deadline)
{
    state_copy_t before = save(t);
    const unit_state_t *root = live(t);
    unsigned logs = t->logs;
    const char *method = exec ? "exec" : "eval";
    uint64_t begin = now_ns();
    reply_t r = unit(t, method, exec ? "unit_exec" : "unit_eval", UNIT_IR2,
                     short_deadline ? ",\"deadline_ms\":25" : "");
    uint64_t elapsed = now_ns() - begin;
    error_is(&r, code);
    if (exec) {
        EXPECT(&r, flag(&r, "error.details.restored"));
    } else {
        EXPECT(&r, !at(&r, "error.details.restored"));
        CHECK(live(t) == root);
    }
    if (trap) {
        EXPECT(&r, text_is(&r, "error.details.fault.trap", trap));
        EXPECT(&r, text_is(&r, "error.details.fault.phase", method));
        if (!strcmp(trap, "TRAP_ASSERT")) {
            EXPECT(&r, unum(&r, "error.details.fault.line") == 2 && unum(&r, "error.details.fault.column") == 3);
            EXPECT(&r, text_is(&r, "error.details.fault.function", exec ? "<exec>" : "<eval>"));
            EXPECT(&r, text_is(&r, "error.details.fault.expr", "assert false"));
        }
    } else {
        EXPECT(&r, text_is(&r, "error.details.fault.invariant", UNIT_INVARIANT));
        EXPECT(&r, unum(&r, "error.details.fault.invariant_index") == 0);
    }
    drop(&r);
    CHECK(t->logs == logs + (unsigned)exec);
    unchanged(t, before);
    return elapsed;
}

/* The same refusal table for exec and eval (DESIGN.md §8.2): every gate refuses
 * before the unit runs, adds no history entry and leaves the state untouched.
 * eval swaps in an eval unit where a row needs one (the gate fixtures are exec
 * units, and the kind is checked before imports) and an exec unit for wrong kind. */
static void gates(test_host_t *t)
{
    static const struct { const char *unit, *eval_unit, *base, *extra, *code; } cases[] = {
        {"unit_eval", NULL, UNIT_IR1, "", "E_UNIT_STALE_BASE"},
        {"unit_stale", NULL, UNIT_IR2, "", "E_UNIT_STALE_BASE"},
        {"unit_wrong_state", NULL, UNIT_IR2, "", "E_STATE_HASH_MISMATCH"},
        {"unit_wrong_cell", NULL, UNIT_IR2, "", "E_CELL_MISMATCH"},
        {"unit_badabi", NULL, UNIT_IR2, "", "E_ABI_MISMATCH"},
        {"unit_badsize", NULL, UNIT_IR2, "", "E_ABI_MISMATCH"},
        {"unit_unknown_import", "unit_eval_unknown_import", UNIT_IR2, "", "E_IMPORT_UNAVAILABLE"},
        {"unit_clock", "unit_eval_clock", UNIT_IR2, "", "E_CAP_NOT_GRANTED"},
        {"unit_eval", "unit_exec", UNIT_IR2, "", "E_LOAD_FAILED"}, /* wrong kind */
        {"unit_cell", NULL, UNIT_IR2, "", "E_LOAD_FAILED"}, /* no unit symbol */
        {"unit_missing", NULL, UNIT_IR2, "", "E_LOAD_FAILED"},
        {"unit_eval_badtype", NULL, UNIT_IR2, "", "E_LOAD_FAILED"}, /* inconsistent type table */
        {"unit_repair", NULL, UNIT_IR2, ",\"deadline_ms\":4294967296", "E_BAD_REQUEST"},
        /* The running generation is 2: a pinned base from another generation (A92). */
        {"unit_repair", NULL, UNIT_IR2, ",\"base_generation\":7", "E_UNIT_STALE_BASE"},
        {"unit_repair", NULL, UNIT_IR2, ",\"base_generation\":\"2\"", "E_BAD_REQUEST"},
    };
    static const char *const methods[] = {"exec", "eval"};
    state_copy_t before = save(t);
    unsigned logs = t->logs, entries = t->exec_entries;
    for (size_t m = 0; m < sizeof(methods) / sizeof(methods[0]); ++m) {
        for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
            const char *name = m && cases[i].eval_unit ? cases[i].eval_unit : cases[i].unit;
            reply_t r = unit(t, methods[m], name, cases[i].base, cases[i].extra);
            error_is(&r, cases[i].code);
            EXPECT(&r, !at(&r, "error.details.restored") && !at(&r, "error.details.fault"));
            drop(&r);
            unchanged(t, before);
        }
    }
    CHECK(t->logs == logs && t->exec_entries == entries);
}

static void test_units(void)
{
    test_host_t t = {0};
    start(&t, "unit_cell", 0);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    CHECK(!zorn_host_dirty_since_parent(t.host));
    size_t snapshot_bytes = zorn_domain_bytes(zorn_host_live_domain(t.host));
    gates(&t);

    /* Each unit uses a different import table from the ordinary step/invariant code. */
    typed_eval(&t, 4);
    payload_eval(&t, 4);
    step(&t, 5);
    fault(&t, true, "E_EXEC_TRAP", "TRAP_ASSERT", false);
    step(&t, 6);
    fault(&t, false, "E_EVAL_TIMEOUT", "TRAP_DEADLINE", false);
    step(&t, 7);
    fault(&t, true, "E_INVARIANT_VIOLATION", NULL, false);
    step(&t, 8);
    typed_eval(&t, 8);
    step(&t, 9);
    fault(&t, false, "E_EVAL_TRAP", "TRAP_ASSERT", false);
    step(&t, 10);
    fault(&t, true, "E_EXEC_TIMEOUT", "TRAP_DEADLINE", true);
    step(&t, 11);
    typed_eval(&t, 11);
    step(&t, 12);
    CHECK(t.logs == 3 && t.exec_entries == 0);

    reply_t r = unit(&t, "exec", "unit_exec", UNIT_IR2, ",\"base_generation\":2");
    EXPECT(&r, flag(&r, "ok") && unum(&r, "result.value") == 9 && !flag(&r, "result.truncated"));
    EXPECT(&r, text_is(&r, "result.type", "usize") && text_is(&r, "result.type_hash", H64("bd000019")));
    drop(&r);
    CHECK(t.logs == 4 && t.exec_entries == 1 && live(&t)->amount == 16);
    const zorn_arena_t *a = &live(&t)->items;
    CHECK(a->cap == 16 && a->len == 9 && a->free_head == ZORN_ARENA_NIL);
    CHECK(a->gens[1] == 3 && a->gens[2] == 3 && *(const int64_t *)zorn_arena_slot(a, 0) == 77);
    CHECK(zorn_domain_count(zorn_host_live_domain(t.host)) == 3);
    CHECK(zorn_domain_bytes(zorn_host_live_domain(t.host)) == sizeof(unit_state_t) + 16 * (8 + 4));
    step(&t, 17);
    zorn_host_tick(t.host);
    CHECK(zorn_host_status(t.host) == ZORN_HOST_PARKED);

    fault(&t, false, "E_EVAL_TRAP", "TRAP_ASSERT", false);
    fault(&t, true, "E_EXEC_TRAP", "TRAP_ASSERT", false);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, "");
    EXPECT(&r, flag(&r, "ok") && zorn_json_kind(at(&r, "result")) == ZORN_JSON_OBJECT && !zorn_json_first(at(&r, "result")));
    drop(&r);
    CHECK(t.logs == 5 && t.exec_entries == 2 && zorn_host_status(t.host) == ZORN_HOST_PARKED);
    typed_eval(&t, 3);
    r = call(t.host, "inspect", "{\"brief\":true}");
    EXPECT(&r, text_is(&r, "result.last_fault.function", "unit_cell.step"));
    EXPECT(&r, unum(&r, "result.memory.snapshots.0.gen") == 1);
    EXPECT(&r, unum(&r, "result.memory.snapshots.0.bytes") == snapshot_bytes);
    EXPECT(&r, unum(&r, "result.memory.snapshots.0.blocks") == 3);
    drop(&r);

    r = call(t.host, "history", "{}");
    EXPECT(&r, text_is(&r, "result.entries.2.source", UNIT_EXEC_SOURCE));
    EXPECT(&r, text_is(&r, "result.entries.3.source", UNIT_REPAIR_SOURCE));
    EXPECT(&r, text_is(&r, "result.entries.2.kind", "exec") && text_is(&r, "result.entries.2.status", "applied"));
    EXPECT(&r, unum(&r, "result.entries.2.gen") == 2 && !at(&r, "result.entries.4"));
    drop(&r);
    r = call(t.host, "resume", "{}");
    EXPECT(&r, flag(&r, "ok"));
    drop(&r);
    step(&t, 4);
    r = call(t.host, "rollback", "{\"generation\":1,\"mode\":\"snapshot\",\"probation_ticks\":0}");
    EXPECT(&r, flag(&r, "ok") && unum(&r, "result.new_gen") == 3);
    drop(&r);
    CHECK(zorn_host_tick_count(t.host) == 0 && live(&t)->amount == 4 && live(&t)->items.len == 2);
    CHECK(live(&t)->items.gens[1] == 2 && *(const int64_t *)zorn_arena_slot(&live(&t)->items, 0) == 11);
    images(&t, 2);
    stop(&t);
}

/* Unit deadlines by elapsed time (DESIGN.md §8.2: `deadline_ms` defaults to 200 for
 * eval and exec; §7.4: the watchdog stops the endless loop at its next safepoint).
 * The endless units (amount % 4 == 2) must stop after no less than the 200 ms default
 * and well within 2 s, and a `deadline_ms: 25` override must stop them well before
 * the default could. A failed eval or exec leaves the state as it was, so the same
 * state drives all four runs. */
static void test_unit_deadlines(void)
{
    static const uint64_t ms = 1000000u;
    test_host_t t = {0};
    start(&t, "unit_cell", 0);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    step(&t, 5);
    step(&t, 6);
    for (int exec = 0; exec < 2; ++exec) {
        const char *code = exec ? "E_EXEC_TIMEOUT" : "E_EVAL_TIMEOUT";
        uint64_t dflt = fault(&t, exec, code, "TRAP_DEADLINE", false);
        uint64_t brief = fault(&t, exec, code, "TRAP_DEADLINE", true);
        fprintf(stderr, "unit deadlines: %s default %.1f ms, deadline_ms 25 %.1f ms\n",
                exec ? "exec" : "eval", (double)dflt / (double)ms, (double)brief / (double)ms);
        CHECK(dflt >= 200 * ms && dflt < 2000 * ms);
        CHECK(brief < 150 * ms);
    }
    CHECK(t.logs == 2 && t.exec_entries == 0 && live(&t)->amount == 6);
    step(&t, 7);
    stop(&t);
}

static void test_quota(void)
{
    test_host_t t = {0};
    start(&t, "unit_cell", sizeof(unit_result_t) + 112);
    step(&t, 5);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    CHECK(!zorn_host_dirty_since_parent(t.host));
    const zorn_cell_descriptor_t *d = zorn_host_active_descriptor(t.host);
    zorn_domain_t *domain = zorn_domain_create(0);
    unit_state_t *state = domain ? zorn_domain_alloc(domain, sizeof(*state), _Alignof(unit_state_t)) : NULL;
    CHECK(state && zorn_reflect_clone(d->types, d->state_type, live(&t), state, domain));
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    CHECK(zorn_host_replace_state(t.host, state, domain, &err));
    fault(&t, false, "E_EVAL_TRAP", "TRAP_OOM", false);
    fault(&t, true, "E_EXEC_TRAP", "TRAP_ASSERT", false);
    reply_t r = unit(&t, "exec", "unit_repair", UNIT_IR2, "");
    EXPECT(&r, flag(&r, "ok"));
    drop(&r);
    CHECK(zorn_host_dirty_since_parent(t.host) && t.exec_entries == 1);
    step(&t, 4);
    stop(&t);
}

static void test_unit_signals(void)
{
    test_host_t t = {0};
    start(&t, "unit_cell", 0);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    state_copy_t before = save(&t);
    reply_t r = unit(&t, "exec", "unit_signal_exec", UNIT_IR2, "");
    error_is(&r, "E_EXEC_TRAP");
    EXPECT(&r, text_is(&r, "error.details.fault.kind", "signal") && flag(&r, "error.details.restored"));
    EXPECT(&r, !flag(&r, "error.details.fault.validation.valid") &&
               text_is(&r, "error.details.fault.validation.reason", "invalid counts"));
    drop(&r);
    unchanged(&t, before);
    typed_eval(&t, 4);

    r = unit(&t, "eval", "unit_signal_eval", UNIT_IR2, "");
    error_is(&r, "E_EVAL_TRAP");
    EXPECT(&r, text_is(&r, "error.details.fault.kind", "signal") &&
               flag(&r, "error.details.fault.validation.valid"));
    drop(&r);
    step(&t, 5);

    r = unit(&t, "eval", "unit_signal_eval", UNIT_IR2, "");
    error_is(&r, "E_EVAL_TRAP");
    EXPECT(&r, !flag(&r, "error.details.fault.validation.valid") &&
               text_is(&r, "error.details.fault.validation.reason", "invalid counts"));
    drop(&r);
    r = call(t.host, "inspect", "{}");
    EXPECT(&r, flag(&r, "ok") && flag(&r, "result.tainted") && text_is(&r, "result.status", "parked"));
    EXPECT(&r, text_is(&r, "result.last_fault.phase", "eval") &&
               !flag(&r, "result.last_fault.validation.valid"));
    drop(&r);
    const char *blocked[] = {"state", "resume", "tick", "eval", "exec"};
    for (size_t i = 0; i < sizeof(blocked) / sizeof(*blocked); ++i) {
        r = call(t.host, blocked[i], "{}");
        error_is(&r, "E_STATE_INVALID");
        drop(&r);
    }

    r = call(t.host, "rollback", "{\"mode\":\"snapshot\",\"probation_ticks\":0}");
    EXPECT(&r, flag(&r, "ok"));
    drop(&r);
    r = call(t.host, "state", "{\"path\":\"amount\"}");
    EXPECT(&r, flag(&r, "ok") && sint(&r, "result.value") == 4);
    drop(&r);
    step(&t, 5);
    r = call(t.host, "inspect", "{}");
    EXPECT(&r, flag(&r, "result.tainted") && text_is(&r, "result.status", "running"));
    drop(&r);
    stop(&t);
}

static reply_t prepare_params(test_host_t *t, const char *name)
{
    char params[1536];
    snprintf(params, sizeof(params), "{\"so_path\":\"%s\",\"base_ir_hash\":\"%s\",\"base_generation\":2}",
             fixture(name), UNIT_IR2);
    return call(t->host, "eval_prepare", params);
}

static reply_t run_params(test_host_t *t, const char *id, const char *args, const char *extra)
{
    char params[1536];
    snprintf(params, sizeof(params), "{\"unit_id\":\"%s\",\"base_ir_hash\":\"%s\","
             "\"base_generation\":2,\"args\":%s%s}", id, UNIT_IR2, args, extra);
    return call(t->host, "eval_run", params);
}

static void test_prepared(void)
{
    test_host_t t = {0}, other = {0};
    start(&t, "unit_cell", 0);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    const char *bad[] = {"unit_params_empty", "unit_params_oversized", "unit_params_invalid", "unit_eval"};
    for (size_t i = 0; i < sizeof(bad)/sizeof(*bad); i++) {
        reply_t r = prepare_params(&t, bad[i]);
        error_is(&r, i == 3 ? "E_ABI_MISMATCH" : "E_LOAD_FAILED");
        drop(&r);
    }
    reply_t r = prepare_params(&t, "unit_params");
    EXPECT(&r, flag(&r, "ok"));
    char id[64];
    snprintf(id, sizeof(id), "%s", zorn_json_get_string(&r.doc, at(&r, "result.unit_id"), NULL));
    drop(&r);
    images(&t, 3);
    {
        zorn_json_doc_t doc = {0};
        zorn_json_t out = {0};
        const char *request = "{\"v\":1,\"id\":\"x\",\"method\":\"eval_run\","
                              "\"\\u006dethod\":\"eval_release\",\"params\":{}}";
        CHECK(zorn_json_parse(&doc, request, strlen(request), NULL));
        zorn_host_request(t.host, &doc, zorn_json_root(&doc), &out);
        CHECK(strstr(zorn_json_data(&out), "E_BAD_REQUEST"));
        zorn_json_destroy(&out); zorn_json_doc_destroy(&doc);
        request = "{\"v\":3,\"id\":\"x\",\"method\":\"eval_prepare\",\"params\":{}}";
        CHECK(zorn_json_parse(&doc, request, strlen(request), NULL));
        zorn_host_request_ex(t.host, &doc, zorn_json_root(&doc), 3, NULL, &out);
        CHECK(strstr(zorn_json_data(&out), "E_UNKNOWN_METHOD"));
        zorn_json_destroy(&out); zorn_json_doc_destroy(&doc);
    }
    for (int i = 0; i < 24; i++) {
        char args[128];
        snprintf(args, sizeof(args), "[%d,%d,%d]", i, -i, i * 2);
        r = run_params(&t, id, args, "");
        EXPECT(&r, flag(&r, "ok") && sint(&r, "result.value") == 4 + 2 * i);
        drop(&r);
    }
    step(&t, 5);
    r = run_params(&t, id, "[1,-2,3]", "");
    EXPECT(&r, flag(&r, "ok") && sint(&r, "result.value") == 7);
    drop(&r);
    const char *invalid[] = {"[]", "[1,2]", "[1,2,3,4]", "[-1,2,3]", "[1,2,9223372036854775808]",
                             "[18446744073709551616,2,3]", "[1,2.0,3]", "[1,2e0,3]", "[1,\"2\",3]"};
    for (size_t i = 0; i < sizeof(invalid)/sizeof(*invalid); i++) {
        r = run_params(&t, id, invalid[i], "");
        error_is(&r, "E_BAD_REQUEST");
        drop(&r);
    }
    r = run_params(&t, id, "[1,2,3]", ",\"\\u0061rgs\":[1,2,3]");
    error_is(&r, "E_BAD_REQUEST"); drop(&r);
    {
        char params[512];
        snprintf(params, sizeof(params), "{\"unit_id\":\"%s\",\"base_ir_hash\":\"%s\","
                 "\"base_generation\":3,\"args\":[1,2,3]}", id, UNIT_IR2);
        r = call(t.host, "eval_run", params);
        error_is(&r, "E_UNIT_STALE_BASE"); drop(&r);
        snprintf(params, sizeof(params), "{\"unit_id\":\"%s\"}", id);
        r = call(t.host, "eval_release", params);
        EXPECT(&r, flag(&r, "ok")); drop(&r);
        r = run_params(&t, id, "[1,2,3]", "");
        error_is(&r, "E_BAD_REQUEST"); drop(&r);
        r = prepare_params(&t, "unit_params");
        EXPECT(&r, flag(&r, "ok"));
        snprintf(id, sizeof(id), "%s", zorn_json_get_string(&r.doc, at(&r, "result.unit_id"), NULL));
        drop(&r);
    }
    r = run_params(&t, id, "[1,2,3]", ",\"unexpected\":1");
    error_is(&r, "E_BAD_REQUEST"); drop(&r);
    r = run_params(&t, id, "[18446744073709551615,-2,3]", "");
    error_is(&r, "E_EVAL_TRAP");
    EXPECT(&r, text_is(&r, "error.details.fault.expr",
                       "unit_cell.arg1(in state, 18446744073709551615u64, -2i64, 3i64)"));
    drop(&r);
    r = run_params(&t, id, "[18446744073709551614,-2,3]", "");
    error_is(&r, "E_EVAL_TRAP");
    EXPECT(&r, text_is(&r, "error.details.fault.expr", "state.amount"));
    drop(&r);
    for (int i = 0; i < 64; i++) {
        r = prepare_params(&t, "unit_params");
        EXPECT(&r, flag(&r, "ok"));
        drop(&r);
    }
    r = run_params(&t, id, "[1,2,3]", "");
    error_is(&r, "E_BAD_REQUEST");
    EXPECT(&r, text_is(&r, "error.details.param", "unit_id") &&
               text_is(&r, "error.details.reason", "unknown"));
    drop(&r);
    r = prepare_params(&t, "unit_params");
    EXPECT(&r, flag(&r, "ok"));
    snprintf(id, sizeof(id), "%s", zorn_json_get_string(&r.doc, at(&r, "result.unit_id"), NULL));
    drop(&r);
    stop(&t);
    start(&other, "unit_cell", 0);
    patch(&other, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    r = run_params(&other, id, "[1,2,3]", "");
    error_is(&r, "E_BAD_REQUEST"); drop(&r);
    stop(&other);
}

typedef struct {
    int fd;
    uint64_t status, sequence;
    size_t size;
    bool wrong_nonce;
} frame_response_t;

static void *frame_responder(void *arg)
{
    frame_response_t *r = arg;
    uint64_t packet[4] = {0, r->status, r->sequence, 0};
    CHECK(recv(r->fd, packet, sizeof(uint64_t), 0) == (ssize_t)sizeof(uint64_t));
    if (r->wrong_nonce) packet[0]++;
    CHECK(send(r->fd, packet, r->size, 0) == (ssize_t)r->size);
    return NULL;
}

static reply_t guarded_patch(test_host_t *t, uint64_t nonce)
{
    char params[1536];
    snprintf(params, sizeof(params), "{\"so_path\":\"%s\",\"ir_hash\":\"%s\","
             "\"base_ir_hash\":\"%s\",\"base_generation\":1,\"probation_ticks\":0,"
             "\"frame_guard_nonce\":%llu}", fixture("unit_cell_next"), UNIT_IR2, UNIT_IR1,
             (unsigned long long)nonce);
    return call(t->host, "patch", params);
}

static void stale_frame(reply_t *r)
{
    error_is(r, "E_NAVIGATION_STALE_SELECTION");
    EXPECT(r, text_is(r, "error.details.reason", "frame"));
    drop(r);
}

static void test_frame_gate(void)
{
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
    char fd[32];
    snprintf(fd, sizeof(fd), "%d", pair[0]);
    CHECK(setenv("ZORN_OBSERVATION_GUARD_FD", fd, 1) == 0);
    test_host_t t = {0};
    start(&t, "unit_cell", 0);
    CHECK(!getenv("ZORN_OBSERVATION_GUARD_FD"));
    CHECK(fcntl(pair[0], F_GETFD) & FD_CLOEXEC);

    char params[256];
    snprintf(params, sizeof(params), "{\"base_ir_hash\":\"%s\",\"base_generation\":1}", UNIT_IR1);
    reply_t r = call(t.host, "observation_watermark", params);
    stale_frame(&r);
    snprintf(params, sizeof(params), "{\"base_ir_hash\":\"%s\",\"base_generation\":2}", UNIT_IR1);
    r = call(t.host, "observation_watermark", params);
    error_is(&r, "E_UNIT_STALE_BASE"); drop(&r);

    frame_response_t response = {pair[1], 0, 0, 3 * sizeof(uint64_t), false};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = guarded_patch(&t, 1);
    CHECK(pthread_join(thread, NULL) == 0);
    stale_frame(&r);
    CHECK(zorn_host_generation(t.host) == 1 && live(&t)->amount == 4);

    response.status = 1;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = guarded_patch(&t, 2);
    CHECK(pthread_join(thread, NULL) == 0);
    EXPECT(&r, flag(&r, "ok") && unum(&r, "result.new_gen") == 2);
    drop(&r);
    r = unit(&t, "eval", "unit_eval", UNIT_IR2, ",\"frame_guard_nonce\":3");
    error_is(&r, "E_BAD_REQUEST"); drop(&r);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2,
             ",\"base_generation\":1,\"frame_guard_nonce\":3");
    error_is(&r, "E_UNIT_STALE_BASE"); drop(&r);
    response.sequence = 42;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":3");
    CHECK(pthread_join(thread, NULL) == 0);
    stale_frame(&r);
    CHECK(live(&t)->amount == 4);
    response.sequence = 0;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":4");
    CHECK(pthread_join(thread, NULL) == 0);
    EXPECT(&r, flag(&r, "ok")); drop(&r);
    CHECK(live(&t)->amount == 3);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":4");
    stale_frame(&r);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":5");
    stale_frame(&r);
    stop(&t);
    close(pair[1]);

    /* Each protocol error permanently retires its channel. */
    for (unsigned mode = 0; mode < 5; mode++) {
        CHECK(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
        snprintf(fd, sizeof(fd), "%d", pair[0]);
        CHECK(setenv("ZORN_OBSERVATION_GUARD_FD", fd, 1) == 0);
        memset(&t, 0, sizeof(t));
        start(&t, "unit_cell", 0);
        response = (frame_response_t){pair[1], mode == 2 ? 2 : 1, 0,
                                     mode == 0 ? 8 : mode == 1 ? 32 : 24, mode == 3};
        if (mode < 4) CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
        else CHECK(close(pair[1]) == 0);
        r = guarded_patch(&t, 1);
        if (mode < 4) CHECK(pthread_join(thread, NULL) == 0);
        stale_frame(&r);
        CHECK(zorn_host_generation(t.host) == 1 && live(&t)->amount == 4);
        r = guarded_patch(&t, 2);
        stale_frame(&r);
        stop(&t);
        if (mode < 4) close(pair[1]);
    }

    CHECK(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
    snprintf(fd, sizeof(fd), "%d", pair[0]);
    CHECK(setenv("ZORN_OBSERVATION_GUARD_FD", fd, 1) == 0);
    memset(&t, 0, sizeof(t));
    start(&t, "unit_cell", 0);
    uint64_t begin = now_ns();
    r = guarded_patch(&t, 1);
    stale_frame(&r);
    CHECK(now_ns() - begin < UINT64_C(2000000000));
    CHECK(zorn_host_generation(t.host) == 1 && live(&t)->amount == 4);
    stop(&t);
    close(pair[1]);
}

static void test_tainted_frame_watermark(void)
{
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
    char fd[32];
    snprintf(fd, sizeof(fd), "%d", pair[0]);
    CHECK(setenv("ZORN_OBSERVATION_GUARD_FD", fd, 1) == 0);
    test_host_t t = {0};
    start(&t, "unit_cell", 0);
    patch(&t, "unit_cell_next", UNIT_IR2, UNIT_IR1);
    CHECK(!zorn_host_tainted(t.host));
    fake_window_watermark = true;

    char params[256];
    snprintf(params, sizeof(params), "{\"base_ir_hash\":\"%s\",\"base_generation\":2}", UNIT_IR2);
    reply_t r = call(t.host, "observation_watermark", params);
    EXPECT(&r, flag(&r, "ok") && unum(&r, "result.sequence") == 42);
    drop(&r);
    frame_response_t response = {pair[1], 1, 42, 3 * sizeof(uint64_t), false};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":1");
    CHECK(pthread_join(thread, NULL) == 0);
    EXPECT(&r, flag(&r, "ok"));
    drop(&r);

    r = unit(&t, "exec", "unit_signal_exec", UNIT_IR2, "");
    error_is(&r, "E_EXEC_TRAP");
    EXPECT(&r, text_is(&r, "error.details.fault.kind", "signal") &&
               flag(&r, "error.details.restored"));
    drop(&r);
    CHECK(zorn_host_tainted(t.host) && live(&t)->amount == 3);
    r = call(t.host, "observation_watermark", params);
    stale_frame(&r);
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":2");
    CHECK(pthread_join(thread, NULL) == 0);
    stale_frame(&r);
    CHECK(live(&t)->amount == 3);

    response.sequence = 0;
    CHECK(pthread_create(&thread, NULL, frame_responder, &response) == 0);
    r = unit(&t, "exec", "unit_repair", UNIT_IR2, ",\"frame_guard_nonce\":3");
    CHECK(pthread_join(thread, NULL) == 0);
    EXPECT(&r, flag(&r, "ok"));
    drop(&r);
    fake_window_watermark = false;
    stop(&t);
    close(pair[1]);
}

static void *run(void *arg)
{
    if (arg) {
        if (!strcmp(arg, "tainted_frame")) test_tainted_frame_watermark();
        else test_frame_gate();
        return NULL;
    }
    test_frame_gate();
    test_units();
    test_unit_deadlines();
    test_quota();
    test_prepared();
    test_tainted_frame_watermark();
    test_unit_signals();
    return NULL;
}

int main(int argc, char **argv)
{
    build = getenv("ZORN_BUILD_DIR");
    if (!build) build = "build";
    CHECK(zorn_host_run_cell_thread(0, run, argc > 1 ? argv[1] : NULL, NULL) == 0);
    return 0;
}
