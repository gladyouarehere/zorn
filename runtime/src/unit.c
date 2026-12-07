#include "agentlang_unit.h"
#include "agentlang_native.h"
#include "agentlang_platform.h"
#include "agentlang_reflect.h"
#include "agentlang_resource.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool bad_param(al_host_reply_t *reply, const char *key, const char *expected)
{
    char message[128];
    snprintf(message, sizeof(message), "parameter %s must be %s", key, expected);
    al_json_t *j = al_host_reply_error(reply, "E_BAD_REQUEST", message);
    (void)(al_json_key(j, "param") && al_json_string(j, key) &&
           al_json_key(j, "expected") && al_json_string(j, expected));
    return false;
}

static bool required_string(const al_host_req_t *req, al_host_reply_t *reply,
                            const char *key, const char **out)
{
    size_t len;
    *out = al_json_get_string(req->doc, al_json_get(req->doc, req->params, key), &len);
    return (*out && len && !memchr(*out, '\0', len)) ||
           bad_param(reply, key, "a nonempty string without NULs");
}

static bool unit_gates(const al_unit_descriptor_t *d, const al_cell_descriptor_t *active,
                       const char *base, bool exec, al_host_error_t *err)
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
    if (!d->cell_name || !d->base_ir_hash || !d->state_type_hash || !d->source ||
        (d->import_count && !d->imports) || (d->trap_site_count && !d->trap_sites)) {
        al_host_error_set(err, "E_LOAD_FAILED", "the unit descriptor is missing a required field");
        return false;
    }
    if (strcmp(d->cell_name, active->cell_name)) {
        al_host_error_set(err, "E_CELL_MISMATCH", "unit is for cell %s, this host runs %s",
                          d->cell_name, active->cell_name);
        al_host_error_str(err, "expected", active->cell_name);
        al_host_error_str(err, "actual", d->cell_name);
        return false;
    }
    if (strcmp(base, active->ir_hash) || strcmp(d->base_ir_hash, active->ir_hash)) {
        al_host_error_set(err, "E_UNIT_STALE_BASE", "the unit was not built against the running program");
        al_host_error_str(err, "active_ir_hash", active->ir_hash);
        al_host_error_str(err, "request_base_ir_hash", base);
        al_host_error_str(err, "unit_base_ir_hash", d->base_ir_hash);
        return false;
    }
    if (strcmp(d->state_type_hash, active->state_type_hash)) {
        al_host_error_set(err, "E_STATE_HASH_MISMATCH", "the unit expects a different state type");
        al_host_error_str(err, "active_state_type_hash", active->state_type_hash);
        al_host_error_str(err, "state_type_hash", d->state_type_hash);
        return false;
    }
    if (d->kind != (exec ? AL_UNIT_EXEC : AL_UNIT_EVAL) ||
        (exec ? !d->run_exec : !d->run_eval)) {
        al_host_error_set(err, "E_LOAD_FAILED", "the unit does not implement %s", exec ? "exec" : "eval");
        return false;
    }
    uint32_t index;
    const char *problem = al_reflect_types_problem(d->types, d->type_count, &index);
    if (problem) {
        al_host_error_set(err, "E_LOAD_FAILED", "malformed unit descriptor: type %u: %s", index, problem);
        al_host_error_u64(err, "type_index", index);
        return false;
    }
    if (d->result_type == UINT32_MAX) {
        if (exec) return true;
    } else if (d->types && d->result_type < d->type_count) {
        const al_type_desc_t *t = &d->types[d->result_type];
        if (t->is_copy && t->size && t->align && t->align <= 64 && !(t->align & (t->align - 1)) &&
            ((t->kind >= AL_K_BOOL && t->kind < AL_K_ARENA) || t->kind == AL_K_PAYLOAD_ENUM) &&
            t->name && t->type_hash)
            return true;
    }
    al_host_error_set(err, "E_LOAD_FAILED", "the unit has no valid Copy result layout");
    return false;
}

static bool resolve_imports(al_host_t *host, const al_unit_descriptor_t *d, bool exec,
                            al_fnptr_t *slots, al_host_error_t *err)
{
    uint32_t n = 0;
    const char *const *grants = exec ? al_host_grants(host, &n) : NULL;
    al_platform_error_t pe;
    if (al_platform_resolve(d->imports, d->import_count, grants, n, false, slots, &pe)) return true;
    bool denied = strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0;
    al_host_error_set(err, pe.code, "import %s: %s", pe.name ? pe.name : "<unnamed>",
                      denied ? "its capability is not granted for this unit" :
                      "not provided by the platform with this signature and capability");
    al_host_error_str(err, "import", pe.name);
    al_host_error_str(err, "sig", pe.actual_sig);
    if (denied) {
        for (uint32_t i = 0; i < d->import_count; i++)
            if (d->imports[i].name && strcmp(d->imports[i].name, pe.name) == 0) {
                al_host_error_str(err, "cap", d->imports[i].cap);
                break;
            }
    } else {
        al_host_error_str(err, "expected_sig", pe.expected_sig);
    }
    return false;
}

typedef struct unit_call {
    const al_unit_descriptor_t *unit;
    void *state, *result;
} unit_call_t;

/* Keep separate native dispatch edges so qualification can bound each frame. */
AL_SERVICE static void call_eval(al_ctx_t *ctx, void *arg)
{
    unit_call_t *c = arg;
    c->unit->run_eval(ctx, c->state, c->result);
}

AL_SERVICE static void call_exec(al_ctx_t *ctx, void *arg)
{
    unit_call_t *c = arg;
    c->unit->run_exec(ctx, c->state, c->result);
}

static bool write_result(al_host_reply_t *reply, const al_unit_descriptor_t *d,
                         const void *value, al_host_error_t *err)
{
    al_json_t *j = al_host_reply_result(reply);
    if (!value) {
        if (!j->failed) return true;
        al_host_error_set(err, "E_OOM", "cannot build the unit reply");
        return false;
    }
    const al_type_desc_t *t = &d->types[d->result_type];
    al_reflect_options_t opts = AL_REFLECT_UNPAGED;
    al_reflect_page_t page;
    if (al_json_key(j, "type") && al_json_string(j, t->name) &&
        al_json_key(j, "type_hash") && al_json_string(j, t->type_hash) &&
        al_json_key(j, "value") && al_reflect_write(d->types, d->result_type, value, &opts, j, &page) &&
        al_json_key(j, "truncated") && al_json_bool(j, page.truncated))
        return true;
    al_host_error_set(err, j->failed ? "E_OOM" : "E_INTERNAL", "cannot encode the unit result");
    return false;
}

static void m_unit(al_host_t *host, const al_host_req_t *req, al_host_reply_t *reply, void *user)
{
    (void)user;
    bool exec = strcmp(req->method, "exec") == 0;
    const char *phase = exec ? "exec" : "eval";
    const char *path, *base;
    uint64_t deadline;
    if (!required_string(req, reply, "so_path", &path) ||
        !required_string(req, reply, "base_ir_hash", &base) ||
        !al_host_param_u64(req, reply, "deadline_ms", 200, &deadline)) return;
    if (deadline > UINT32_MAX) {
        bad_param(reply, "deadline_ms", "an integer below 2^32");
        return;
    }
    if (!al_host_check_base_generation(host, req, reply, "E_UNIT_STALE_BASE")) return;

    al_host_error_t err;
    al_host_error_init(&err);
    al_host_snapshot_t *snapshot = NULL;
    al_domain_t *scratch = NULL;
    al_fnptr_t *imports = NULL;
    bool uncertain = false;
    al_host_history_entry_t entry = {0};
    al_json_t journal = {0};
    al_host_image_t *image = al_host_image_load(host, path, AL_UNIT_DESCRIBE_SYMBOL, &err);
    if (!image) goto done;
    const al_unit_descriptor_t *d = al_host_image_descriptor(image);
    if (!unit_gates(d, al_host_active_descriptor(host), base, exec, &err)) goto done;
    if (d->import_count) {
        imports = malloc((size_t)d->import_count * sizeof(*imports));
        if (!imports) goto oom;
        if (!resolve_imports(host, d, exec, imports, &err)) goto done;
    }
    if (exec) {
        entry = (al_host_history_entry_t){.kind = "exec", .status = "applied", .has_gen = true,
                                         .gen = al_host_generation(host), .source = (char *)d->source};
        snprintf(entry.ir_hash, sizeof(entry.ir_hash), "%s", d->base_ir_hash);
        snprintf(entry.state_type_hash, sizeof(entry.state_type_hash), "%s", d->state_type_hash);
        if (!al_host_history_prepare_exec(host, &entry, &journal, &err)) goto done;
    }

    al_domain_t *live = al_host_live_domain(host);
    unit_call_t c = {.unit = d, .state = al_host_live_state(host)};
    if (d->result_type != UINT32_MAX) {
        const al_type_desc_t *t = &d->types[d->result_type];
        scratch = al_domain_create(al_domain_quota(live));
        if (!scratch || !(c.result = al_domain_alloc(scratch, t->size, t->align))) goto oom;
    }

    al_guard_result_t r;
    if (exec) {
        snapshot = al_host_snapshot_take(host, &err);
        if (!snapshot) goto done;
        al_resources_begin(al_host_resources(host));
        al_host_run_guarded(host, live, imports, call_exec, &c, (uint32_t)deadline, &r);
    } else {
        al_host_run_guarded(host, scratch, imports, call_eval, &c, (uint32_t)deadline, &r);
    }
    if (r.kind != AL_GUARD_OK) {
        al_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, phase, &err.fault);
        al_host_after_unit_trap(host, &r, snapshot != NULL, &err.fault);
        if (al_host_fault_is_timeout(&err.fault))
            al_host_error_set(&err, exec ? "E_EXEC_TIMEOUT" : "E_EVAL_TIMEOUT", "%s exceeded its deadline", phase);
        else
            al_host_error_set(&err, exec ? "E_EXEC_TRAP" : "E_EVAL_TRAP", "%s trapped", phase);
        goto done;
    }
    if (exec && !al_host_check_invariants(host, NULL, NULL, c.state, live, (uint32_t)deadline, &err.fault)) {
        if (al_host_fault_is_timeout(&err.fault))
            al_host_error_set(&err, "E_EXEC_TIMEOUT", "the invariant check exceeded its deadline");
        else
            al_host_error_set(&err, "E_INVARIANT_VIOLATION", "invariant violated by exec: %s",
                              err.fault.invariant[0] ? err.fault.invariant : "invariant check trapped");
        goto done;
    }
    if (write_result(reply, d, c.result, &err) && exec) {
        al_host_store_outcome_t o = al_host_history_publish(host, &entry, &journal, &err);
        if (o != AL_HOST_STORE_VETO) al_host_mark_dirty(host);
        uncertain = o == AL_HOST_STORE_INDETERMINATE;
    }
    goto done;

oom:
    al_host_error_set(&err, "E_OOM", "cannot allocate unit resources");
done:
    if (snapshot) {
        /* An uncertain record allows no definite rollback: the service has stopped. */
        al_resources_finish(al_host_resources(host), !err.code || uncertain);
        if (err.code && !uncertain) {
            al_host_snapshot_restore(host, snapshot);
            al_host_error_bool(&err, "restored", true);
        } else {
            al_host_snapshot_discard(host, snapshot);
        }
    }
    al_json_destroy(&journal);
    if (scratch) al_domain_destroy(scratch);
    free(imports);
    al_host_image_unload(host, image);
    if (err.code) al_host_reply_host_error(reply, &err);
}

static bool post_create(al_host_t *host, al_host_error_t *err)
{
    if (al_host_register_method(host, "eval", m_unit, NULL) &&
        al_host_register_method(host, "exec", m_unit, NULL)) return true;
    al_host_error_set(err, "E_OOM", "cannot register unit methods");
    return false;
}

const al_host_ext_t al_ext_unit = {.name = "unit", .post_create = post_create};
