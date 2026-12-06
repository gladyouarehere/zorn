/* mini_host: run a generated cell bundle without the full host (ticket tk-b077e4).
 *
 *   mini_host CELL.so [--ticks N] [--deadline-ms N] [--dt SECONDS] [--mem-limit BYTES]
 *                     [--poke OFFSET=U32] [--wait]
 *
 * Loads the cell, implements al_host_api_t with the runtime's guard (sigsetjmp traps,
 * safepoints, deadline watchdog) and allocation-domain arenas, resolves the platform imports
 * under the cell's declared capabilities, runs init (and checks the invariants) and N steps on a
 * thread with a fixed stack mapping, and prints one JSON object: the status, the trap with its
 * site, the domain accounting, and the state through the reflective walker.
 *
 * --poke writes a u32 into the state after init (to inject an impossible enum value);
 * --wait prints {"loaded":true} after loading and waits for a line on stdin before running.
 *
 * Patch mode (ticket tk-c935fa) drives the real in-process host instead:
 *
 *   mini_host BASE.so --patch PARAMS [--after N] [--patch PARAMS [--after N]]... [--ticks N]
 *                     [--deadline-ms N] [--mem-limit BYTES]
 *   mini_host BASE.so --query METHOD PARAMS [--ticks N]
 *
 * al_host_create starts BASE.so, al_host_tick runs --ticks steps (default 0), then every PARAMS
 * (a JSON object of patch parameters, DESIGN.md §8.2) is sent as a "patch" request through
 * al_host_request, followed by a "state" request and, with --after, N more ticks and another
 * "state" request. So the gates, the migration, the invariant check, probation and rollback are
 * the host's own. One JSON object is printed: the state before the first patch and, per patch, the
 * replies and an FNV-1a digest of the raw bytes of the pre-patch state (arena buffers included),
 * taken before and after the request, which proves that a migration never writes the old state. */
#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE /* MAP_ANONYMOUS and MAP_STACK */
#include "agentlang_guard.h"
#include "agentlang_host_base.h"
#include "agentlang_resource.h"
#include "agentlang_json.h"
#include "agentlang_mem.h"
#include "agentlang_platform.h"
#include "agentlang_reflect.h"

#include "agentlang_host.h"

#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#define CELL_STACK ((size_t)16 * 1024 * 1024)

typedef struct {
    const char *so_path;
    unsigned long ticks;
    unsigned deadline_ms;
    double dt;
    size_t mem_limit;
    bool poke;
    size_t poke_offset;
    uint32_t poke_value;
    bool wait;

    const al_cell_descriptor_t *d;
    al_ctx_t ctx;
    al_ctx_host_t hctx;
    al_host_api_t api;
    al_domain_t *domain;
    al_fnptr_t *imports;
    void *state;
    int32_t invariant;

    /* Outcome. */
    const char *status, *phase, *error;
    unsigned long ticks_run;
    al_guard_result_t fault;
} run_t;

static al_domain_t *ctx_domain(al_ctx_t *ctx) { return ((al_ctx_host_t *)ctx->host)->domain; }

static void api_arena_init(al_ctx_t *ctx, al_arena_t *a, uint32_t size, uint32_t align)
{
    (void)ctx;
    al_arena_init_in(a, size, align);
}

static void api_arena_destroy(al_ctx_t *ctx, al_arena_t *a) { al_arena_destroy_in(ctx_domain(ctx), a); }

static al_handle_t api_arena_alloc(al_ctx_t *ctx, al_arena_t *a, const void *elem, uint32_t size, uint32_t site)
{
    al_handle_t h;
    if (!al_arena_alloc_in(ctx_domain(ctx), a, elem, size, &h)) al_guard_trap(ctx, AL_TRAP_OOM, site);
    return h;
}

static bool api_arena_free(al_ctx_t *ctx, al_arena_t *a, al_handle_t h)
{
    (void)ctx;
    return al_arena_free_in(a, h);
}

static void api_arena_clone_shape(al_ctx_t *ctx, const al_arena_t *src, al_arena_t *dst, uint32_t size,
                                  uint32_t align, uint32_t site)
{
    if (!al_arena_clone_shape_in(ctx_domain(ctx), src, dst, size, align)) al_guard_trap(ctx, AL_TRAP_OOM, site);
}

static void api_bytes_grow(al_ctx_t *ctx, al_bytes_t *b, uint32_t site)
{
    if (!al_bytes_grow_in(ctx_domain(ctx), b)) al_guard_trap(ctx, AL_TRAP_OOM, site);
}

static void api_bytes_destroy(al_ctx_t *ctx, al_bytes_t *b) { al_bytes_destroy_in(ctx_domain(ctx), b); }

static void api_bytes_clone(al_ctx_t *ctx, const al_bytes_t *src, al_bytes_t *dst, uint32_t site)
{
    if (!al_bytes_clone_in(ctx_domain(ctx), src, dst)) al_guard_trap(ctx, AL_TRAP_OOM, site);
}

static void *api_seq_append(al_ctx_t *ctx, al_seq_t *s, size_t size, uint32_t site)
{
    void *slot = al_seq_append_in(ctx_domain(ctx), s, size);
    if (!slot) al_guard_trap(ctx, AL_TRAP_OOM, site);
    return slot;
}

static void api_seq_remove(al_ctx_t *ctx, al_seq_t *s, size_t i, size_t size, void *out, uint32_t site)
{
    if (!al_seq_remove_in(s, i, size, out)) al_guard_trap(ctx, AL_TRAP_INDEX_OOB, site);
}

static void call_init(al_ctx_t *ctx, void *arg)
{
    run_t *r = arg;
    r->d->init(ctx, r->state);
}

static void call_step(al_ctx_t *ctx, void *arg)
{
    run_t *r = arg;
    r->d->step(ctx, r->state, r->dt);
}

static void call_invariants(al_ctx_t *ctx, void *arg)
{
    run_t *r = arg;
    r->invariant = r->d->check_invariants(ctx, r->state);
}

static bool guarded(run_t *r, al_guard_t *g, al_guard_fn fn, const char *phase)
{
    al_guard_result_t res;
    al_guard_run(g, fn, r, r->deadline_ms, &res);
    if (res.kind == AL_GUARD_OK) return true;
    r->fault = res;
    r->phase = phase;
    return false;
}

static void *cell_thread(void *arg)
{
    run_t *r = arg;
    al_guard_t *g = al_guard_create(&r->ctx, 0);
    if (!g) {
        r->error = "cannot arm the guard";
        return NULL;
    }
    const al_type_desc_t *st = &r->d->types[r->d->state_type];
    r->state = al_domain_alloc(r->domain, st->size, st->align);
    if (!r->state) {
        r->error = "cannot allocate the state";
        al_guard_destroy(g);
        return NULL;
    }
    memset(r->state, 0, st->size);
    if (!guarded(r, g, call_init, "init")) {
        r->status = "init_failed";
    } else if (!guarded(r, g, call_invariants, "invariant")) {
        r->status = "init_failed";
    } else if (r->invariant >= 0) {
        r->status = "init_failed";
        r->phase = "invariant";
    } else {
        if (r->poke) memcpy((unsigned char *)r->state + r->poke_offset, &r->poke_value, sizeof r->poke_value);
        r->status = "running";
        for (r->ticks_run = 0; r->ticks_run < r->ticks; r->ticks_run++) {
            if (!guarded(r, g, call_step, "step")) {
                r->status = "parked";
                break;
            }
        }
    }
    al_guard_destroy(g);
    return NULL;
}

static int run_on_cell_thread(run_t *r)
{
    long page = sysconf(_SC_PAGESIZE);
    if (page <= 0) return EINVAL;
    size_t p = (size_t)page;
    size_t guard = (AL_STACK_FRAME_MAX + p - 1) / p * p;
    size_t total = CELL_STACK + 2 * guard;
    unsigned char *map = mmap(NULL, total, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK, -1, 0);
    if (map == MAP_FAILED) return errno;
    int rc = mprotect(map + guard, CELL_STACK, PROT_READ | PROT_WRITE) ? errno : 0;
    pthread_attr_t attr;
    pthread_t thread;
    if (!rc) rc = pthread_attr_init(&attr);
    if (!rc) {
        rc = pthread_attr_setstack(&attr, map + guard, CELL_STACK);
        if (!rc) rc = pthread_create(&thread, &attr, cell_thread, r);
        pthread_attr_destroy(&attr);
        if (!rc) rc = pthread_join(thread, NULL);
    }
    munmap(map, total);
    return rc;
}

static bool kv_str(al_json_t *j, const char *k, const char *v)
{
    return al_json_key(j, k) && (v ? al_json_string(j, v) : al_json_null(j));
}

static int report(run_t *r)
{
    al_json_t j = {0};
    bool ok = al_json_object_begin(&j) && kv_str(&j, "status", r->status) &&
              al_json_key(&j, "ticks") && al_json_u64(&j, r->ticks_run) && al_json_key(&j, "trap");
    if (ok && r->phase && r->fault.kind != AL_GUARD_OK) {
        const al_trap_site_t *s = r->fault.site < r->d->trap_site_count ? &r->d->trap_sites[r->fault.site] : NULL;
        ok = al_json_object_begin(&j) && kv_str(&j, "code", al_trap_name(r->fault.code)) &&
             kv_str(&j, "phase", r->phase) && al_json_key(&j, "site") &&
             (s ? al_json_u64(&j, r->fault.site) : al_json_null(&j)) && kv_str(&j, "fn", s ? s->fn : NULL) &&
             al_json_key(&j, "line") && al_json_u64(&j, s ? s->line : 0) && al_json_key(&j, "col") &&
             al_json_u64(&j, s ? s->col : 0) && kv_str(&j, "what", s ? s->what : NULL) &&
             al_json_key(&j, "signal") && al_json_bool(&j, r->fault.kind == AL_GUARD_SIGNAL) &&
             al_json_object_end(&j);
    } else if (ok) {
        ok = al_json_null(&j);
    }
    ok = ok && al_json_key(&j, "invariant") && al_json_i64(&j, r->invariant) &&
         al_json_key(&j, "domain_blocks") && al_json_u64(&j, al_domain_count(r->domain)) &&
         al_json_key(&j, "domain_bytes") && al_json_u64(&j, al_domain_bytes(r->domain)) && al_json_key(&j, "state");
    /* The state is encoded separately: an invalid value (an injected enum) is reported as
     * "state": null with "state_valid": false instead of failing the whole report. */
    al_json_t sj = {0};
    bool valid = false;
    if (r->state && strcmp(r->status, "init_failed") != 0) {
        al_reflect_options_t opts = AL_REFLECT_UNPAGED;
        al_reflect_page_t page;
        valid = al_reflect_write(r->d->types, r->d->state_type, r->state, &opts, &sj, &page);
    }
    if (ok) ok = valid ? al_json_raw(&j, al_json_data(&sj), al_json_size(&sj)) : al_json_null(&j);
    al_json_destroy(&sj);
    ok = ok && al_json_key(&j, "state_valid") && al_json_bool(&j, valid);
    ok = ok && al_json_object_end(&j);
    if (!ok) {
        fprintf(stderr, "mini_host: cannot encode the result\n");
        al_json_destroy(&j);
        return 3;
    }
    fwrite(al_json_data(&j), 1, al_json_size(&j), stdout);
    fputc('\n', stdout);
    al_json_destroy(&j);
    return 0;
}

static int fail(const char *message, const char *detail)
{
    printf("{\"error\":\"%s\",\"detail\":\"%s\"}\n", message, detail ? detail : "");
    return 2;
}

/* ==== Patch mode ============================================================ */

#define MAX_PATCHES 8
/* The whole state, unpaginated. */
#define STATE_PARAMS "{\"limit\":4294967295}"

typedef struct {
    const char *base_so;
    const char *params[MAX_PATCHES];
    unsigned long after[MAX_PATCHES];
    int count;
    unsigned long ticks;
    unsigned deadline_ms;
    size_t mem_limit;
    char gen_dir[256];
    al_json_t out;
    const char *error;
    const char *query, *query_params;
} patch_run_t;

static uint64_t fnv(uint64_t h, const void *p, size_t n)
{
    const unsigned char *b = p;
    for (size_t i = 0; i < n; i++) h = (h ^ b[i]) * UINT64_C(1099511628211);
    return h;
}

/* The raw bytes of a value and of every arena buffer it owns. */
static uint64_t digest_value(uint64_t h, const al_type_desc_t *types, uint32_t type, const unsigned char *p)
{
    const al_type_desc_t *t = &types[type];
    switch (t->kind) {
    case AL_K_ARENA: {
        const al_arena_t *a = (const al_arena_t *)(const void *)p;
        if (a->cap) {
            h = fnv(h, a->slots, (size_t)a->cap * a->stride);
            h = fnv(h, a->gens, (size_t)a->cap * sizeof(uint32_t));
        }
        return h;
    }
    case AL_K_BYTES:
    case AL_K_STRING: {
        const al_bytes_t *b = (const al_bytes_t *)(const void *)p;
        return b->cap ? fnv(h, b->data, b->cap) : h;
    }
    case AL_K_SEQ: {
        const al_seq_t *s = (const al_seq_t *)(const void *)p;
        size_t size = types[t->elem].size;
        if (s->len) h = fnv(h, s->data, (size_t)s->len * size);
        for (uint32_t i = 0; i < s->len; ++i)
            h = digest_value(h, types, t->elem, s->data + (size_t)i * size);
        return h;
    }
    case AL_K_OPTION:
        return *p == 1 ? digest_value(h, types, t->elem, p + t->payload_offset) : h;
    case AL_K_PAYLOAD_ENUM: {
        uint32_t tag;
        memcpy(&tag, p, sizeof tag);
        if (tag < t->count && t->fields[tag].type != UINT32_MAX)
            return digest_value(h, types, t->fields[tag].type, p + t->payload_offset);
        return h;
    }
    case AL_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++)
            h = digest_value(h, types, t->fields[i].type, p + t->fields[i].offset);
        return h;
    case AL_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++)
            h = digest_value(h, types, t->elem, p + (size_t)i * types[t->elem].size);
        return h;
    default:
        return h;
    }
}

static uint64_t digest(const al_cell_descriptor_t *d, const void *state)
{
    const al_type_desc_t *st = &d->types[d->state_type];
    return digest_value(fnv(UINT64_C(14695981039346656037), state, st->size), d->types, d->state_type, state);
}

/* Sends one request and appends the raw reply under key. */
static bool request(patch_run_t *r, al_host_t *h, const char *key, const char *method, const char *params)
{
    size_t n = strlen(method) + strlen(params) + 64;
    char *text = malloc(n);
    if (!text) return false;
    snprintf(text, n, "{\"v\":1,\"id\":1,\"method\":\"%s\",\"params\":%s}", method, params);
    al_json_doc_t doc = {0};
    bool ok = al_json_parse(&doc, text, strlen(text), NULL);
    free(text);
    if (!ok) {
        r->error = "patch parameters are not a JSON object";
        return false;
    }
    al_json_t reply = {0};
    al_host_request(h, &doc, al_json_root(&doc), &reply);
    al_json_doc_destroy(&doc);
    ok = al_json_data(&reply) && al_json_key(&r->out, key) &&
         al_json_raw(&r->out, al_json_data(&reply), al_json_size(&reply));
    al_json_destroy(&reply);
    return ok;
}

static bool hex_digest(al_json_t *j, const char *key, uint64_t v)
{
    char buf[17];
    snprintf(buf, sizeof buf, "%016llx", (unsigned long long)v);
    return al_json_key(j, key) && al_json_string(j, buf);
}

static void *patch_thread(void *arg)
{
    patch_run_t *r = arg;
    al_host_config_t cfg;
    al_host_config_init(&cfg);
    cfg.so_path = r->base_so;
    cfg.gen_dir = r->gen_dir;
    cfg.tick_ms = 16;
    cfg.step_deadline_ms = r->deadline_ms;
    cfg.mem_limit = r->mem_limit;
    al_json_t err = {0};
    al_host_t *h = al_host_create(&cfg, &err);
    al_json_t *j = &r->out;
    bool ok = al_json_object_begin(j);
    if (!h) {
        ok = ok && al_json_key(j, "create") &&
             (al_json_data(&err) ? al_json_raw(j, al_json_data(&err), al_json_size(&err)) : al_json_null(j)) &&
             al_json_object_end(j);
        al_json_destroy(&err);
        if (!ok) r->error = "cannot encode the result";
        return NULL;
    }
    al_json_destroy(&err);
    for (unsigned long i = 0; i < r->ticks; i++) al_host_tick(h);
    ok = ok && request(r, h, "before", "state", STATE_PARAMS) && al_json_key(j, "patches") && al_json_array_begin(j);
    for (int i = 0; ok && i < r->count; i++) {
        const al_cell_descriptor_t *d = al_host_active_descriptor(h);
        const void *old = al_host_live_state(h);
        uint64_t before = digest(d, old);
        ok = al_json_object_begin(j) && request(r, h, "reply", "patch", r->params[i]);
        /* The pre-patch state is still mapped when it is live (rejected, rolled back, or a
         * code-only swap that uses it in place) or when a migration superseded it: it is then
         * the retained snapshot (cfg.snapshots == 1). A rolled-back code-only swap restores its
         * clone and frees the state it used, so there is nothing to compare. */
        bool live = al_host_live_state(h) == old;
        const al_cell_descriptor_t *now = al_host_active_descriptor(h);
        ok = ok && hex_digest(j, "old_digest_before", before);
        if (live || (now != d && now->migrate)) ok = ok && hex_digest(j, "old_digest_after", digest(d, old));
        else ok = ok && al_json_key(j, "old_digest_after") && al_json_null(j);
        ok = ok && al_json_key(j, "old_state_is_live") && al_json_bool(j, live) && request(r, h, "state", "state", STATE_PARAMS);
        if (ok && r->after[i]) {
            for (unsigned long k = 0; k < r->after[i]; k++) al_host_tick(h);
            ok = request(r, h, "state_later", "state", STATE_PARAMS);
        }
        ok = ok && al_json_key(j, "generation") && al_json_u64(j, al_host_generation(h)) &&
             al_json_key(j, "status") && al_json_u64(j, (uint64_t)al_host_status(h)) && al_json_object_end(j);
    }
    ok = ok && al_json_array_end(j);
    if (ok && r->query) ok = request(r, h, "query", r->query, r->query_params);
    ok = ok && al_json_object_end(j);
    if (!ok && !r->error) r->error = "cannot encode the result";
    al_host_destroy(h);
    return NULL;
}

static int patch_main(patch_run_t *r)
{
    const char *tmp = getenv("TMPDIR");
    snprintf(r->gen_dir, sizeof r->gen_dir, "%s/mini_host-gen-XXXXXX", tmp && *tmp ? tmp : "/tmp");
    if (!mkdtemp(r->gen_dir)) return fail("gen_dir", strerror(errno));
    int rc = al_host_run_cell_thread(0, patch_thread, r, NULL);
    rmdir(r->gen_dir);
    if (rc) return fail("thread", strerror(rc));
    if (r->error) {
        al_json_destroy(&r->out);
        return fail("patch", r->error);
    }
    fwrite(al_json_data(&r->out), 1, al_json_size(&r->out), stdout);
    fputc('\n', stdout);
    al_json_destroy(&r->out);
    return 0;
}

int main(int argc, char **argv)
{
    run_t r = {.ticks = 1, .dt = 0.016, .invariant = -1};
    static patch_run_t pr;
    bool ticks_given = false;
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        const char *next = i + 1 < argc ? argv[i + 1] : NULL;
        if (!strcmp(a, "--patch") && next) {
            if (pr.count == MAX_PATCHES) return fail("usage", "too many --patch");
            pr.params[pr.count++] = next;
            i++;
        }
        else if (!strcmp(a, "--query") && i + 2 < argc) { pr.query = argv[++i]; pr.query_params = argv[++i]; }
        else if (!strcmp(a, "--after") && next && pr.count) { pr.after[pr.count - 1] = strtoul(next, NULL, 10); i++; }
        else if (!strcmp(a, "--ticks") && next) { r.ticks = strtoul(next, NULL, 10); ticks_given = true; i++; }
        else if (!strcmp(a, "--deadline-ms") && next) { r.deadline_ms = (unsigned)strtoul(next, NULL, 10); i++; }
        else if (!strcmp(a, "--dt") && next) { r.dt = strtod(next, NULL); i++; }
        else if (!strcmp(a, "--mem-limit") && next) { r.mem_limit = strtoul(next, NULL, 10); i++; }
        else if (!strcmp(a, "--poke") && next) {
            char *eq;
            r.poke_offset = strtoul(next, &eq, 10);
            if (*eq != '=') return fail("usage", "--poke OFFSET=U32");
            r.poke_value = (uint32_t)strtoul(eq + 1, NULL, 10);
            r.poke = true;
            i++;
        }
        else if (!strcmp(a, "--wait")) r.wait = true;
        else if (a[0] != '-' && !r.so_path) r.so_path = a;
        else return fail("usage", a);
    }
    if (!r.so_path) return fail("usage", "mini_host CELL.so [--ticks N] [--deadline-ms N] [--dt S] [--poke OFF=V] [--wait]");
    if (pr.count || pr.query) {
        pr.base_so = r.so_path;
        pr.ticks = ticks_given ? r.ticks : 0;
        pr.deadline_ms = r.deadline_ms;
        pr.mem_limit = r.mem_limit;
        return patch_main(&pr);
    }

    void *dl = dlopen(r.so_path, RTLD_NOW | RTLD_LOCAL);
    if (!dl) return fail("dlopen", dlerror());
    const al_cell_descriptor_t *(*describe)(void);
    *(void **)&describe = dlsym(dl, AL_CELL_DESCRIBE_SYMBOL);
    if (!describe) return fail("dlsym", AL_CELL_DESCRIBE_SYMBOL);
    r.d = describe();
    if (!r.d || r.d->abi_version != AL_RT_ABI_VERSION || r.d->descriptor_size != sizeof(al_cell_descriptor_t))
        return fail("abi", "descriptor mismatch");
    if (r.poke && r.poke_offset + sizeof(uint32_t) > r.d->types[r.d->state_type].size)
        return fail("usage", "--poke outside the state");

    r.imports = calloc(r.d->import_count ? r.d->import_count : 1, sizeof(al_fnptr_t));
    al_platform_error_t perr = {0};
    if (!r.imports || !al_platform_resolve(r.d->imports, r.d->import_count, r.d->caps, r.d->cap_count,
                                          false, r.imports, &perr))
        return fail("imports", perr.code ? perr.code : "allocation");
    if (!(r.domain = al_domain_create(r.mem_limit))) return fail("domain", "allocation");
    r.api = (al_host_api_t){
        .abi_version = AL_RT_ABI_VERSION, .api_size = sizeof(al_host_api_t),
        .trap = al_guard_trap, .safepoint = al_guard_safepoint,
        .arena_init = api_arena_init, .arena_destroy = api_arena_destroy,
        .arena_alloc = api_arena_alloc, .arena_free = api_arena_free,
        .arena_clone_shape = api_arena_clone_shape,
        .bytes_grow = api_bytes_grow, .bytes_destroy = api_bytes_destroy, .bytes_clone = api_bytes_clone,
        .seq_append = api_seq_append, .seq_remove = api_seq_remove,
    };
    r.ctx.api = &r.api;
    atomic_init(&r.ctx.poll, 0);
    r.ctx.imports = r.imports;
    r.ctx.host = &r.hctx;
    r.hctx.domain = r.domain;
    al_resources_t resources = {0};
    r.hctx.resources = &resources;

    if (r.wait) {
        printf("{\"loaded\":true}\n");
        fflush(stdout);
        char line[64];
        if (!fgets(line, sizeof line, stdin)) return fail("wait", "stdin closed");
    }
    int rc = run_on_cell_thread(&r);
    al_resources_destroy(&resources);
    if (rc) return fail("thread", strerror(rc));
    if (r.error) return fail("cell", r.error);
    rc = report(&r);
    al_domain_destroy(r.domain);
    free(r.imports);
    dlclose(dl);
    return rc;
}
