#define _XOPEN_SOURCE 700
#include "zorn_host.h"
#include "zorn_reflect.h"

#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

/* Measure the very same host clone and migration operations used by a patch,
 * with image loading, validation and destruction outside the timed interval. */
static uint64_t now_ns(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) { perror("clock_gettime"); exit(1); }
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static int fail(const char *phase, const char *why)
{
    fprintf(stderr, "owned_host: %s: %s\n", phase, why ? why : "unknown error");
    return 1;
}

/* Compare the complete logical value across the one intentional schema change.
 * Both trees have already passed reflective validation. This workload's arena
 * has no holes, so every occupied slot and generation is compared. */
static bool same_value(const zorn_type_desc_t *a_types, uint32_t ai, const unsigned char *a,
                       const zorn_type_desc_t *b_types, uint32_t bi, const unsigned char *b)
{
    const zorn_type_desc_t *at = &a_types[ai], *bt = &b_types[bi];
    if (at->kind != bt->kind) return false;
    switch (at->kind) {
    case ZORN_K_STRUCT: {
        bool extra_p = !strcmp(at->name, "P") && !strcmp(bt->name, "P") && bt->count == at->count + 1;
        if (at->count != bt->count && !extra_p) return false;
        for (uint32_t i = 0; i < at->count; i++) {
            const zorn_field_desc_t *af = &at->fields[i], *bf = NULL;
            for (uint32_t j = 0; j < bt->count; j++)
                if (!strcmp(af->name, bt->fields[j].name)) { bf = &bt->fields[j]; break; }
            if (!bf || !same_value(a_types, af->type, a + af->offset,
                                   b_types, bf->type, b + bf->offset)) return false;
        }
        if (extra_p) {
            const zorn_field_desc_t *field = NULL;
            for (uint32_t i = 0; i < bt->count; i++)
                if (!strcmp(bt->fields[i].name, "e")) { field = &bt->fields[i]; break; }
            uint64_t value = UINT64_MAX;
            if (!field || b_types[field->type].kind != ZORN_K_U64) return false;
            memcpy(&value, b + field->offset, sizeof value);
            if (value != 0) return false;
        }
        return true;
    }
    case ZORN_K_ARENA: {
        const zorn_arena_t *aa = (const zorn_arena_t *)(const void *)a;
        const zorn_arena_t *ba = (const zorn_arena_t *)(const void *)b;
        if (aa->high != ba->high || aa->len != ba->len || aa->high != aa->len ||
            aa->free_head != ba->free_head ||
            (aa->high && memcmp(aa->gens, ba->gens, (size_t)aa->high * sizeof(*aa->gens)))) return false;
        for (uint32_t i = 0; i < aa->high; i++) {
            if (!(aa->gens[i] & 1u) ||
                !same_value(a_types, at->elem, (const unsigned char *)aa->slots + (size_t)i * aa->stride,
                            b_types, bt->elem, (const unsigned char *)ba->slots + (size_t)i * ba->stride)) return false;
        }
        return true;
    }
    case ZORN_K_BYTES:
    case ZORN_K_STRING: {
        const zorn_bytes_t *aa = (const zorn_bytes_t *)(const void *)a;
        const zorn_bytes_t *ba = (const zorn_bytes_t *)(const void *)b;
        return aa->len == ba->len && (!aa->len || !memcmp(aa->data, ba->data, aa->len));
    }
    case ZORN_K_SEQ: {
        const zorn_seq_t *aa = (const zorn_seq_t *)(const void *)a;
        const zorn_seq_t *ba = (const zorn_seq_t *)(const void *)b;
        if (aa->len != ba->len) return false;
        for (uint32_t i = 0; i < aa->len; i++)
            if (!same_value(a_types, at->elem, aa->data + (size_t)i * a_types[at->elem].size,
                            b_types, bt->elem, ba->data + (size_t)i * b_types[bt->elem].size)) return false;
        return true;
    }
    case ZORN_K_PAYLOAD_ENUM: {
        uint32_t av, bv;
        memcpy(&av, a, sizeof av); memcpy(&bv, b, sizeof bv);
        if (av != bv || av >= at->count || bv >= bt->count ||
            strcmp(at->variants[av], bt->variants[bv])) return false;
        uint32_t ae = at->fields[av].type, be = bt->fields[bv].type;
        if (ae == UINT32_MAX || be == UINT32_MAX) return ae == be;
        return same_value(a_types, ae, a + at->payload_offset, b_types, be, b + bt->payload_offset);
    }
    case ZORN_K_ARRAY:
        if (at->count != bt->count) return false;
        for (uint32_t i = 0; i < at->count; i++)
            if (!same_value(a_types, at->elem, a + (size_t)i * a_types[at->elem].size,
                            b_types, bt->elem, b + (size_t)i * b_types[bt->elem].size)) return false;
        return true;
    case ZORN_K_OPTION:
        if (*a != *b) return false;
        return !*a || same_value(a_types, at->elem, a + at->payload_offset,
                                 b_types, bt->elem, b + bt->payload_offset);
    default:
        return at->size == bt->size && !memcmp(a, b, at->size);
    }
}

/* Prove the comparison notices an interior byte and sequence corruption, not
 * only the endpoints already covered by the cell's invariants. */
static bool checker_rejects_corruption(const zorn_cell_descriptor_t *old, const void *old_state,
                                       const zorn_cell_descriptor_t *next, void *state)
{
    uint32_t type = 0;
    const void *ptr = NULL;
    zorn_path_error_t error = {0};
    if (!zorn_reflect_resolve(next->types, next->type_count, next->state_type, state,
                            "chunk.raw", &type, &ptr, &error) || next->types[type].kind != ZORN_K_BYTES) return false;
    const zorn_bytes_t *raw = ptr;
    if (raw->len < 3) return false;
    raw->data[raw->len / 2] ^= 1u;
    bool rejected = !same_value(old->types, old->state_type, old_state, next->types, next->state_type, state);
    raw->data[raw->len / 2] ^= 1u;
    if (!rejected || !zorn_reflect_resolve(next->types, next->type_count, next->state_type, state,
                                         "chunk.values", &type, &ptr, &error) ||
        next->types[type].kind != ZORN_K_SEQ) return false;
    const zorn_seq_t *seq = ptr;
    if (seq->len < 3 || next->types[next->types[type].elem].size != sizeof(uint64_t)) return false;
    size_t index = (size_t)(seq->len / 2) * sizeof(uint64_t);
    seq->data[index] ^= 1u;
    rejected = !same_value(old->types, old->state_type, old_state, next->types, next->state_type, state);
    seq->data[index] ^= 1u;
    return rejected;
}

typedef struct { uint64_t gen, start, elapsed; } commit_clock_t;

/* The callback is the final veto before a no-store commit. The matching
 * history event arrives after state, grants and the active entry are published. */
static bool on_commit(void *user, zorn_host_t *host, const zorn_host_commit_t *c, zorn_host_error_t *veto)
{
    (void)host; (void)veto;
    commit_clock_t *clock = user;
    if (c->transition == ZORN_HOST_TR_PATCH) {
        clock->gen = c->gen;
        clock->elapsed = 0;
        clock->start = now_ns();
    }
    return true;
}

static void on_event(void *user, zorn_host_t *host, const zorn_host_event_t *event)
{
    (void)host;
    commit_clock_t *clock = user;
    if (clock->start && event->kind == ZORN_HOST_EV_HISTORY && event->entry &&
        event->gen == clock->gen && !strcmp(event->entry->kind, "patch") &&
        !strcmp(event->entry->status, "active")) {
        clock->elapsed = now_ns() - clock->start;
        clock->start = 0;
    }
}

static bool transition(zorn_host_t *host, const char *patch_path, const zorn_cell_descriptor_t *next,
                       const zorn_cell_descriptor_t *old, bool rollback)
{
    zorn_json_t request = {0}, reply = {0};
    zorn_json_doc_t doc = {0}, response = {0};
    zorn_json_error_t error = {0};
    bool ok = zorn_json_object_begin(&request) && zorn_json_key(&request, "v") && zorn_json_u64(&request, 1) &&
              zorn_json_key(&request, "id") && zorn_json_string(&request, "sample") &&
              zorn_json_key(&request, "method") && zorn_json_string(&request, rollback ? "rollback" : "patch") &&
              zorn_json_key(&request, "params") && zorn_json_object_begin(&request);
    if (ok && rollback) {
        ok = zorn_json_key(&request, "mode") && zorn_json_string(&request, "snapshot");
    } else if (ok) {
        ok = zorn_json_key(&request, "so_path") && zorn_json_string(&request, patch_path) &&
             zorn_json_key(&request, "ir_hash") && zorn_json_string(&request, next->ir_hash) &&
             zorn_json_key(&request, "base_ir_hash") && zorn_json_string(&request, old->ir_hash) &&
             zorn_json_key(&request, "snapshot") && zorn_json_string(&request, "none");
    }
    ok = ok && zorn_json_key(&request, "probation_ticks") && zorn_json_u64(&request, 0) &&
         zorn_json_key(&request, "deadline_ms") && zorn_json_u64(&request, 60000) &&
         zorn_json_object_end(&request) && zorn_json_object_end(&request);
    ok = ok && zorn_json_parse(&doc, zorn_json_data(&request), zorn_json_size(&request), &error);
    if (ok) zorn_host_request(host, &doc, zorn_json_root(&doc), &reply);
    bool succeeded = false;
    ok = ok && zorn_json_parse(&response, zorn_json_data(&reply), zorn_json_size(&reply), &error) &&
         zorn_json_get_bool(zorn_json_get(&response, zorn_json_root(&response), "ok"), &succeeded) && succeeded;
    if (!ok) fprintf(stderr, "owned_host: transition failed: %s\n", zorn_json_data(&reply) ? zorn_json_data(&reply) : "invalid JSON");
    zorn_json_doc_destroy(&response); zorn_json_doc_destroy(&doc);
    zorn_json_destroy(&reply); zorn_json_destroy(&request);
    return ok;
}

static int run(int argc, char **argv)
{
    if (argc != 5) return fail("usage", "owned_host INITIAL.so PATCH.so PRIVATE_DIR RUNS");
    errno = 0;
    char *end = NULL;
    unsigned long runs = strtoul(argv[4], &end, 10);
    if (errno || !*argv[4] || *end || !runs || runs > 10000)
        return fail("runs", "expected an integer from 1 to 10000");

    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.so_path = argv[1];
    cfg.gen_dir = argv[3];
    cfg.start_paused = true;
    commit_clock_t clock = {0};
    zorn_host_observer_t observer = {.on_event = on_event, .on_commit = on_commit, .user = &clock};
    if (!zorn_host_config_add_observer(&cfg, &observer)) return fail("observer", "cannot register");
    zorn_json_t json_error = {0};
    zorn_host_t *host = zorn_host_create(&cfg, &json_error);
    if (!host) {
        int rc = fail("start", zorn_json_data(&json_error));
        zorn_json_destroy(&json_error);
        return rc;
    }
    zorn_json_destroy(&json_error);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_image_t *image = zorn_host_image_load(host, argv[2], ZORN_CELL_DESCRIBE_SYMBOL, &err);
    if (!image) { zorn_host_destroy(host); return fail("load patch", err.message); }
    const zorn_cell_descriptor_t *next = zorn_host_image_descriptor(image);
    const zorn_cell_descriptor_t *old = zorn_host_active_descriptor(host);
    uint32_t grant_count = 0;
    const char *const *grants = zorn_host_grants(host, &grant_count);
    zorn_host_lineage_t lineage = {next->ir_hash, old->ir_hash, old->state_type_hash, grants, grant_count};
    zorn_fnptr_t *slots = calloc(next->import_count ? next->import_count : 1, sizeof(*slots));
    if (!slots || !zorn_host_cell_gates(host, image, &lineage, slots, &err)) {
        free(slots); zorn_host_image_unload(host, image); zorn_host_destroy(host);
        return fail("patch gates", err.message);
    }

    uint64_t *clone = calloc(runs, sizeof(*clone));
    uint64_t *migrate = calloc(runs, sizeof(*migrate));
    uint64_t *commit = calloc(runs, sizeof(*commit));
    int rc = 0;
    if (!clone || !migrate || !commit) { rc = fail("samples", "out of memory"); goto done; }
    for (unsigned long i = 0; i < runs; i++) {
        zorn_host_error_init(&err);
        uint64_t start = now_ns();
        zorn_host_snapshot_t *snapshot = zorn_host_snapshot_take(host, &err);
        clone[i] = now_ns() - start;
        if (!snapshot) { rc = fail("clone", err.message); goto done; }
        zorn_host_snapshot_discard(host, snapshot);

        void *state = NULL;
        zorn_domain_t *domain = NULL;
        zorn_host_error_init(&err);
        start = now_ns();
        bool ok = zorn_host_migrate(host, next, slots, zorn_host_live_state(host), 60000, &state, &domain, &err);
        migrate[i] = now_ns() - start;
        if (!ok) { rc = fail("migration", err.message); goto done; }
        const char *reason = NULL;
        zorn_host_fault_t fault = {0};
        if (!zorn_reflect_validate(next->types, next->state_type, state, &reason) ||
            !zorn_host_check_invariants(host, next, slots, state, domain, 60000, &fault) ||
            !zorn_reflect_validate(old->types, old->state_type, zorn_host_live_state(host), &reason)) {
            zorn_domain_destroy(domain);
            rc = fail("state validation", reason ? reason : "candidate invariant failed");
            goto done;
        }
        if (!same_value(old->types, old->state_type, zorn_host_live_state(host), next->types, next->state_type, state)) {
            zorn_domain_destroy(domain);
            rc = fail("state validation", "migration changed a preserved value");
            goto done;
        }
        if (i == 0 && !checker_rejects_corruption(old, zorn_host_live_state(host), next, state)) {
            zorn_domain_destroy(domain);
            rc = fail("state validation", "comparison accepted corrupted nested data");
            goto done;
        }
        zorn_domain_destroy(domain);
        if (!transition(host, argv[2], next, old, false) || !clock.elapsed) {
            rc = fail("commit", "patch or publication observation failed"); goto done;
        }
        commit[i] = clock.elapsed;
        if (!transition(host, NULL, NULL, NULL, true) ||
            strcmp(zorn_host_active_descriptor(host)->ir_hash, old->ir_hash) != 0) {
            rc = fail("rollback", "could not restore the old program"); goto done;
        }
    }
    printf("{\"clone_ns\":[");
    for (unsigned long i = 0; i < runs; i++) printf("%s%" PRIu64, i ? "," : "", clone[i]);
    printf("],\"migrate_ns\":[");
    for (unsigned long i = 0; i < runs; i++) printf("%s%" PRIu64, i ? "," : "", migrate[i]);
    printf("],\"commit_ns\":[");
    for (unsigned long i = 0; i < runs; i++) printf("%s%" PRIu64, i ? "," : "", commit[i]);
    puts("]}");
done:
    free(clone); free(migrate); free(commit); free(slots);
    zorn_host_image_unload(host, image);
    zorn_host_destroy(host);
    return rc;
}

typedef struct { int argc; char **argv; int result; } thread_args_t;

static void *cell_thread(void *arg)
{
    thread_args_t *a = arg;
    a->result = run(a->argc, a->argv);
    return NULL;
}

int main(int argc, char **argv)
{
    thread_args_t args = {argc, argv, 1};
    int rc = zorn_host_run_cell_thread(0, cell_thread, &args, NULL);
    if (rc) return fail("cell thread", strerror(rc));
    return args.result;
}
