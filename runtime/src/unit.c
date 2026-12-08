#define _XOPEN_SOURCE 700
#include "zorn_unit.h"
#include "zorn_native.h"
#include "zorn_platform.h"
#include "zorn_reflect.h"
#include "zorn_resource.h"

#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static bool bad_param(zorn_host_reply_t *reply, const char *key, const char *expected)
{
    char message[128];
    snprintf(message, sizeof(message), "parameter %s must be %s", key, expected);
    zorn_json_t *j = zorn_host_reply_error(reply, "E_BAD_REQUEST", message);
    (void)(zorn_json_key(j, "param") && zorn_json_string(j, key) &&
           zorn_json_key(j, "expected") && zorn_json_string(j, expected));
    return false;
}

static bool required_string(const zorn_host_req_t *req, zorn_host_reply_t *reply,
                            const char *key, const char **out)
{
    size_t len;
    *out = zorn_json_get_string(req->doc, zorn_json_get(req->doc, req->params, key), &len);
    return (*out && len && !memchr(*out, '\0', len)) ||
           bad_param(reply, key, "a nonempty string without NULs");
}

static bool unit_gates(const zorn_unit_descriptor_t *d, const zorn_cell_descriptor_t *active,
                       const char *base, bool exec, bool parameterized, zorn_host_error_t *err)
{
    size_t expected = parameterized ? sizeof(zorn_param_unit_descriptor_t) : sizeof(*d);
    if (d->abi_version != ZORN_RT_ABI_VERSION || d->descriptor_size != expected) {
        zorn_host_error_set(err, "E_ABI_MISMATCH", "descriptor ABI %u (size %u), host ABI %u (size %zu)",
                          d->abi_version, d->descriptor_size, ZORN_RT_ABI_VERSION, expected);
        zorn_host_error_u64(err, "abi_version", d->abi_version);
        zorn_host_error_u64(err, "expected_abi_version", ZORN_RT_ABI_VERSION);
        zorn_host_error_u64(err, "descriptor_size", d->descriptor_size);
        zorn_host_error_u64(err, "expected_descriptor_size", expected);
        return false;
    }
    if (!d->cell_name || !d->base_ir_hash || !d->state_type_hash || !d->source ||
        (d->import_count && !d->imports) || (d->trap_site_count && !d->trap_sites)) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "the unit descriptor is missing a required field");
        return false;
    }
    if (strcmp(d->cell_name, active->cell_name)) {
        zorn_host_error_set(err, "E_CELL_MISMATCH", "unit is for cell %s, this host runs %s",
                          d->cell_name, active->cell_name);
        zorn_host_error_str(err, "expected", active->cell_name);
        zorn_host_error_str(err, "actual", d->cell_name);
        return false;
    }
    if (strcmp(base, active->ir_hash) || strcmp(d->base_ir_hash, active->ir_hash)) {
        zorn_host_error_set(err, "E_UNIT_STALE_BASE", "the unit was not built against the running program");
        zorn_host_error_str(err, "active_ir_hash", active->ir_hash);
        zorn_host_error_str(err, "request_base_ir_hash", base);
        zorn_host_error_str(err, "unit_base_ir_hash", d->base_ir_hash);
        return false;
    }
    if (strcmp(d->state_type_hash, active->state_type_hash)) {
        zorn_host_error_set(err, "E_STATE_HASH_MISMATCH", "the unit expects a different state type");
        zorn_host_error_str(err, "active_state_type_hash", active->state_type_hash);
        zorn_host_error_str(err, "state_type_hash", d->state_type_hash);
        return false;
    }
    if (d->kind != (exec ? ZORN_UNIT_EXEC : ZORN_UNIT_EVAL) ||
        (parameterized ? (d->run_eval || d->run_exec) : (exec ? !d->run_exec : !d->run_eval))) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "the unit does not implement %s", exec ? "exec" : "eval");
        return false;
    }
    if (parameterized) {
        const zorn_param_unit_descriptor_t *p = (const zorn_param_unit_descriptor_t *)d;
        if (!p->param_count || p->param_count > 128 || !p->param_types || !p->run_eval_params) {
            zorn_host_error_set(err, "E_LOAD_FAILED", "invalid parameterized unit descriptor");
            return false;
        }
        for (uint32_t i = 0; i < p->param_count; i++)
            if (p->param_types[i] != ZORN_UNIT_ARG_U64 && p->param_types[i] != ZORN_UNIT_ARG_I64) {
                zorn_host_error_set(err, "E_LOAD_FAILED", "invalid unit parameter type");
                return false;
            }
    }
    uint32_t index;
    const char *problem = zorn_reflect_types_problem(d->types, d->type_count, &index);
    if (problem) {
        zorn_host_error_set(err, "E_LOAD_FAILED", "malformed unit descriptor: type %u: %s", index, problem);
        zorn_host_error_u64(err, "type_index", index);
        return false;
    }
    if (d->result_type == UINT32_MAX) {
        if (exec) return true;
    } else if (d->types && d->result_type < d->type_count) {
        const zorn_type_desc_t *t = &d->types[d->result_type];
        if (t->is_copy && t->size && t->align && t->align <= 64 && !(t->align & (t->align - 1)) &&
            ((t->kind >= ZORN_K_BOOL && t->kind < ZORN_K_ARENA) || t->kind == ZORN_K_PAYLOAD_ENUM) &&
            t->name && t->type_hash)
            return true;
    }
    zorn_host_error_set(err, "E_LOAD_FAILED", "the unit has no valid Copy result layout");
    return false;
}

static bool resolve_imports(zorn_host_t *host, const zorn_unit_descriptor_t *d, bool exec,
                            zorn_fnptr_t *slots, zorn_host_error_t *err)
{
    uint32_t n = 0;
    const char *const *grants = exec ? zorn_host_grants(host, &n) : NULL;
    zorn_platform_error_t pe;
    if (zorn_platform_resolve(d->imports, d->import_count, grants, n, false, slots, &pe)) return true;
    bool denied = strcmp(pe.code, "E_CAP_NOT_GRANTED") == 0;
    zorn_host_error_set(err, pe.code, "import %s: %s", pe.name ? pe.name : "<unnamed>",
                      denied ? "its capability is not granted for this unit" :
                      "not provided by the platform with this signature and capability");
    zorn_host_error_str(err, "import", pe.name);
    zorn_host_error_str(err, "sig", pe.actual_sig);
    if (denied) {
        for (uint32_t i = 0; i < d->import_count; i++)
            if (d->imports[i].name && strcmp(d->imports[i].name, pe.name) == 0) {
                zorn_host_error_str(err, "cap", d->imports[i].cap);
                break;
            }
    } else {
        zorn_host_error_str(err, "expected_sig", pe.expected_sig);
    }
    return false;
}

typedef struct unit_call {
    const zorn_unit_descriptor_t *unit;
    void *state, *result;
    const zorn_unit_arg_t *args;
} unit_call_t;

/* Keep separate native dispatch edges so qualification can bound each frame. */
ZORN_SERVICE static void call_eval(zorn_ctx_t *ctx, void *arg)
{
    unit_call_t *c = arg;
    if (c->args) {
        const zorn_param_unit_descriptor_t *p = (const zorn_param_unit_descriptor_t *)c->unit;
        p->run_eval_params(ctx, c->state, c->args, c->result);
    } else {
        c->unit->run_eval(ctx, c->state, c->result);
    }
}


ZORN_SERVICE static void call_exec(zorn_ctx_t *ctx, void *arg)
{
    unit_call_t *c = arg;
    c->unit->run_exec(ctx, c->state, c->result);
}

static bool write_result(zorn_host_reply_t *reply, const zorn_unit_descriptor_t *d,
                         const void *value, zorn_host_error_t *err)
{
    zorn_json_t *j = zorn_host_reply_result(reply);
    if (!value) {
        if (!j->failed) return true;
        zorn_host_error_set(err, "E_OOM", "cannot build the unit reply");
        return false;
    }
    const zorn_type_desc_t *t = &d->types[d->result_type];
    zorn_reflect_options_t opts = ZORN_REFLECT_UNPAGED;
    zorn_reflect_page_t page;
    if (zorn_json_key(j, "type") && zorn_json_string(j, t->name) &&
        zorn_json_key(j, "type_hash") && zorn_json_string(j, t->type_hash) &&
        zorn_json_key(j, "value") && zorn_reflect_write(d->types, d->result_type, value, &opts, j, &page) &&
        zorn_json_key(j, "truncated") && zorn_json_bool(j, page.truncated))
        return true;
    zorn_host_error_set(err, j->failed ? "E_OOM" : "E_INTERNAL", "cannot encode the unit result");
    return false;
}

static void m_unit(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)user;
    bool exec = strcmp(req->method, "exec") == 0;
    const char *phase = exec ? "exec" : "eval";
    const char *path, *base;
    uint64_t deadline, frame_guard_nonce;
    if (!required_string(req, reply, "so_path", &path) ||
        !required_string(req, reply, "base_ir_hash", &base) ||
        !zorn_host_param_u64(req, reply, "deadline_ms", 200, &deadline)) return;
    if (deadline > UINT32_MAX) {
        bad_param(reply, "deadline_ms", "an integer below 2^32");
        return;
    }
    if (!zorn_host_guard_nonce(req, reply, exec, &frame_guard_nonce)) return;
    if (!zorn_host_check_base_generation(host, req, reply, "E_UNIT_STALE_BASE")) return;

    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_snapshot_t *snapshot = NULL;
    zorn_domain_t *scratch = NULL;
    zorn_fnptr_t *imports = NULL;
    bool uncertain = false;
    zorn_host_history_entry_t entry = {0};
    zorn_json_t journal = {0};
    zorn_host_image_t *image = zorn_host_image_load(host, path, ZORN_UNIT_DESCRIBE_SYMBOL, &err);
    if (!image) goto done;
    const zorn_unit_descriptor_t *d = zorn_host_image_descriptor(image);
    if (!unit_gates(d, zorn_host_active_descriptor(host), base, exec, false, &err)) goto done;
    if (d->import_count) {
        imports = malloc((size_t)d->import_count * sizeof(*imports));
        if (!imports) goto oom;
        if (!resolve_imports(host, d, exec, imports, &err)) goto done;
    }
    if (exec) {
        entry = (zorn_host_history_entry_t){.kind = "exec", .status = "applied", .has_gen = true,
                                         .gen = zorn_host_generation(host), .source = (char *)d->source};
        snprintf(entry.ir_hash, sizeof(entry.ir_hash), "%s", d->base_ir_hash);
        snprintf(entry.state_type_hash, sizeof(entry.state_type_hash), "%s", d->state_type_hash);
        if (!zorn_host_history_prepare_exec(host, &entry, &journal, &err)) goto done;
    }

    zorn_domain_t *live = zorn_host_live_domain(host);
    unit_call_t c = {.unit = d, .state = zorn_host_live_state(host)};
    if (d->result_type != UINT32_MAX) {
        const zorn_type_desc_t *t = &d->types[d->result_type];
        scratch = zorn_domain_create(zorn_domain_quota(live));
        if (!scratch || !(c.result = zorn_domain_alloc(scratch, t->size, t->align))) goto oom;
    }

    zorn_guard_result_t r;
    if (exec) {
        if (!zorn_host_frame_gate(host, frame_guard_nonce, &err)) goto done;
        snapshot = zorn_host_snapshot_take(host, &err);
        if (!snapshot) goto done;
        zorn_resources_begin(zorn_host_resources(host));
        zorn_host_run_guarded(host, live, imports, call_exec, &c, (uint32_t)deadline, &r);
    } else {
        zorn_host_run_guarded(host, scratch, imports, call_eval, &c, (uint32_t)deadline, &r);
    }
    if (r.kind != ZORN_GUARD_OK) {
        zorn_host_fault_describe(host, d->trap_sites, d->trap_site_count, &r, phase, &err.fault);
        zorn_host_after_unit_trap(host, &r, snapshot != NULL, &err.fault);
        if (zorn_host_fault_is_timeout(&err.fault))
            zorn_host_error_set(&err, exec ? "E_EXEC_TIMEOUT" : "E_EVAL_TIMEOUT", "%s exceeded its deadline", phase);
        else
            zorn_host_error_set(&err, exec ? "E_EXEC_TRAP" : "E_EVAL_TRAP", "%s trapped", phase);
        goto done;
    }
    if (exec && !zorn_host_check_invariants(host, NULL, NULL, c.state, live, (uint32_t)deadline, &err.fault)) {
        if (zorn_host_fault_is_timeout(&err.fault))
            zorn_host_error_set(&err, "E_EXEC_TIMEOUT", "the invariant check exceeded its deadline");
        else
            zorn_host_error_set(&err, "E_INVARIANT_VIOLATION", "invariant violated by exec: %s",
                              err.fault.invariant[0] ? err.fault.invariant : "invariant check trapped");
        goto done;
    }
    if (write_result(reply, d, c.result, &err) && exec) {
        zorn_host_store_outcome_t o = zorn_host_history_publish(host, &entry, &journal, &err);
        if (o != ZORN_HOST_STORE_VETO) zorn_host_mark_dirty(host);
        uncertain = o == ZORN_HOST_STORE_INDETERMINATE;
    }
    goto done;

oom:
    zorn_host_error_set(&err, "E_OOM", "cannot allocate unit resources");
done:
    if (snapshot) {
        /* An uncertain record allows no definite rollback: the service has stopped. */
        zorn_resources_finish(zorn_host_resources(host), !err.code || uncertain);
        if (err.code && !uncertain) {
            zorn_host_snapshot_restore(host, snapshot);
            zorn_host_error_bool(&err, "restored", true);
        } else {
            zorn_host_snapshot_discard(host, snapshot);
        }
    }
    zorn_json_destroy(&journal);
    if (scratch) zorn_domain_destroy(scratch);
    free(imports);
    zorn_host_image_unload(host, image);
    if (err.code) zorn_host_reply_host_error(reply, &err);
}

#include "unit_params.inc"

static bool post_create(zorn_host_t *host, zorn_host_error_t *err)
{
    unit_store_t *s = calloc(1, sizeof(*s));
    if (s && zorn_host_set_unit_data(host, s, destroy_units)) {
        if (zorn_host_register_method(host, "eval", m_unit, NULL) &&
            zorn_host_register_method(host, "exec", m_unit, NULL) &&
            zorn_host_register_method(host, "eval_prepare", m_prepared, s) &&
            zorn_host_register_method(host, "eval_run", m_prepared, s) &&
            zorn_host_register_method(host, "eval_release", m_prepared, s)) return true;
    } else {
        free(s);
    }
    zorn_host_error_set(err, "E_OOM", "cannot register unit methods");
    return false;
}

const zorn_host_ext_t zorn_ext_unit = {.name = "unit", .post_create = post_create};
