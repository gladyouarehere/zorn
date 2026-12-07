#ifndef AGENTLANG_HOST_H
#define AGENTLANG_HOST_H

/* Live host core (DESIGN.md §7.2-7.7, §7.9, §8.2). Runtime-internal.
 *
 * Every function is called on the cell thread unless it is marked thread-safe.
 * The cell thread must have a fixed stack mapping (see al_host_run_cell_thread);
 * the guard refuses the auto-growing initial thread. */

#include "agentlang_guard.h"
#include "agentlang_json.h"
#include "agentlang_mem.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct al_host al_host_t;
typedef struct al_host_image al_host_image_t;
typedef struct al_host_snapshot al_host_snapshot_t;

enum { AL_HOST_RUNNING, AL_HOST_PAUSED, AL_HOST_PARKED };
typedef enum { AL_DT_NOMINAL, AL_DT_MEASURED } al_host_dt_mode_t;
typedef enum { AL_ON_FAULT_PARK, AL_ON_FAULT_EXIT, AL_ON_FAULT_RESTORE } al_host_on_fault_t;

#define AL_HOST_RING 8           /* committed generations retained besides the active one */
#define AL_HOST_MAX_OBSERVERS 8
#define AL_HOST_MAX_DETAILS 8
#define AL_HOST_EXIT_FAULT 1     /* exit status for on-fault exit and an uncertain store outcome */

/* ---- Structured errors and fault records -------------------------------- */

typedef enum { AL_DETAIL_STRING, AL_DETAIL_U64, AL_DETAIL_BOOL, AL_DETAIL_NULL } al_host_detail_kind_t;
typedef struct al_host_detail {
    const char *key; /* static */
    al_host_detail_kind_t kind;
    uint64_t u64;
    char str[160];
} al_host_detail_t;

/* A fault record (DESIGN.md §7.5). Strings are copies: a record outlives the image. */
typedef struct al_host_fault {
    bool present;
    const char *kind;  /* "trap", "signal" or "invariant" (static) */
    const char *phase; /* "init", "step", "migrate", "invariant", "probation", "resume", "destroy", ... */
    bool trapped;      /* code/site/signal fields are meaningful */
    uint32_t code, site;
    int signo;
    bool forced, tainted, has_site;
    char function[128];
    uint32_t line, column;
    char expr[192];
    int32_t invariant_index; /* -1: no invariant involved */
    char invariant[256];
    uint64_t tick, gen;
    bool validated, valid; /* al_reflect_validate after a tier-2 event */
    char validate_reason[64];
} al_host_fault_t;

typedef struct al_host_error {
    const char *code; /* static E_* name; NULL means no error */
    char message[256];
    int rolled_back;  /* -1: absent, 0: false, 1: true */
    al_host_detail_t details[AL_HOST_MAX_DETAILS];
    uint32_t detail_count;
    al_host_fault_t fault;
} al_host_error_t;

void al_host_error_init(al_host_error_t *err);
void al_host_error_set(al_host_error_t *err, const char *code, const char *fmt, ...)
    __attribute__((format(printf, 3, 4)));
void al_host_error_str(al_host_error_t *err, const char *key, const char *value); /* NULL: null */
void al_host_error_u64(al_host_error_t *err, const char *key, uint64_t value);
void al_host_error_bool(al_host_error_t *err, const char *key, bool value);
/* Writes {"code","message","details"} with rolled_back and fault inside details. */
bool al_host_error_write(al_json_t *json, const al_host_error_t *err);
bool al_host_fault_write(al_json_t *json, const al_host_fault_t *fault);
/* Describe a guard result. sites are the trap-site table of the code that ran. */
void al_host_fault_describe(al_host_t *host, const al_trap_site_t *sites, uint32_t site_count,
                            const al_guard_result_t *result, const char *phase,
                            al_host_fault_t *out);
bool al_host_fault_is_timeout(const al_host_fault_t *fault);

/* ---- History, events, commit participants ------------------------------- */

typedef struct al_host_history_entry {
    uint64_t seq, gen, parent_gen;
    bool has_gen, has_parent;
    char ir_hash[65], state_type_hash[65];
    const char *kind;   /* "start", "patch", "rollback", "exec" (static) */
    const char *status; /* "active", "superseded", "rolled_back", "rejected", "applied" (static) */
    int64_t timestamp_ms; /* Unix time */
    char *note, *source, *grant; /* owned by the history; grant is a comma-separated added set */
    const char *error;  /* static E_* code of a failed attempt */
    const char *mode;   /* rollback: "code" or "snapshot" */
    uint64_t target_gen, discarded_ticks, probation_ticks;
    bool migrated;
    al_host_fault_t fault;
} al_host_history_entry_t;

typedef enum {
    AL_HOST_EV_HISTORY,  /* an entry was appended (entry) or a generation was superseded */
    AL_HOST_EV_ACTIVATE, /* a candidate became active for probation (gen) */
    AL_HOST_EV_STATUS,   /* the status changed (status, fault when parked) */
} al_host_event_kind_t;

typedef struct al_host_event {
    al_host_event_kind_t kind;
    const al_host_history_entry_t *entry;
    uint64_t gen;
    int status;
    const al_host_fault_t *fault;
    /* HISTORY event of al_host_history_publish: an observer that journals the entry
     * reports a failure here, and calls al_host_stop_service when the outcome is
     * uncertain (DESIGN.md §7.8 "Publication"). NULL for every other event. */
    al_host_error_t *publish;
    const al_json_t *journal_record; /* prepared exec record, when a store is configured */
} al_host_event_t;

typedef enum {
    AL_HOST_TR_START, AL_HOST_TR_PATCH, AL_HOST_TR_ROLLBACK_CODE, AL_HOST_TR_ROLLBACK_SNAPSHOT
} al_host_transition_t;
const char *al_host_transition_name(al_host_transition_t t); /* "start", "patch", "rollback-code", ... */

/* Everything a commit decision needs. Pointers are valid only during the callback. */
typedef struct al_host_commit {
    al_host_transition_t transition;
    uint64_t gen, seq;               /* reserved generation; seq becomes the commit id */
    uint64_t parent_gen, parent_seq; /* active commit superseded; 0 for start */
    uint64_t target_gen, target_seq; /* rollback target occurrence; 0 otherwise */
    const char *artifact_path;       /* the private loaded copy */
    const al_cell_descriptor_t *desc;
    const void *state;               /* candidate state, desc->types[desc->state_type] */
    uint64_t tick;
    bool dirty_since_parent;         /* live state mutated since the parent commit */
    uint32_t probation_ticks;
    const char *const *grants;       /* proposed full grant set */
    uint32_t grant_count;
    const char *note;
} al_host_commit_t;

typedef struct al_host_observer {
    void (*on_event)(void *user, al_host_t *host, const al_host_event_t *event);
    /* Optional veto before the terminal participant: return false and fill veto. */
    bool (*on_commit)(void *user, al_host_t *host, const al_host_commit_t *commit,
                      al_host_error_t *veto);
    void *user;
} al_host_observer_t;

typedef enum {
    AL_HOST_STORE_COMMITTED,    /* durable; no later veto */
    AL_HOST_STORE_VETO,         /* refused before journal publication */
    AL_HOST_STORE_INDETERMINATE /* append/sync uncertain: the host stops serving */
} al_host_store_outcome_t;

typedef struct al_host_recovery {
    const al_cell_descriptor_t *desc; /* in: the loaded active artifact */
    size_t mem_limit;                 /* in: quota for the state domain */
    void *state;                      /* out: state block allocated in domain; ownership passes */
    al_domain_t *domain;
    uint64_t gen, commit_seq, tick;   /* out: committed identity */
    uint64_t next_gen, next_seq;      /* out: high-water marks (next numbers to hand out) */
    const char *const *grants;        /* out: committed grants (copied) */
    uint32_t grant_count;
    bool grants_set, dirty;
} al_host_recovery_t;

/* The single terminal store participant. Every member is optional. */
typedef struct al_host_store {
    bool (*reserve_gen)(void *user, al_host_t *host, uint64_t gen, al_host_error_t *err);
    al_host_store_outcome_t (*commit)(void *user, al_host_t *host, const al_host_commit_t *commit,
                                      al_host_error_t *err);
    bool (*before_destroy)(void *user, al_host_t *host, al_host_error_t *err);
    bool (*fault_restore)(void *user, al_host_t *host);   /* on-fault restore without a snapshot */
    bool (*load_state)(void *user, al_host_t *host, al_host_recovery_t *rec, al_host_error_t *err);
    /* Fresh start (no load_state): the first generation to hand out, above every generation
     * the store already reserved (a failed root commit leaves a reservation). 0: 1. */
    uint64_t (*first_gen)(void *user, al_host_t *host);
    void *user;
    /* Successful non-probation step. Report a manual batch failure in err; NULL for scheduled steps. */
    void (*after_step)(void *user, al_host_t *host, al_host_error_t *err);
    /* Publish a validated recovery candidate at the live tick before installing it. */
    bool (*publish_fault_restore)(void *user, al_host_t *host, const void *state, al_host_error_t *err);
    void (*history_summary)(void *user, uint64_t *entries, uint64_t *last_seq);
    bool (*prepare_exec)(void *user, al_host_t *host, const al_host_history_entry_t *entry,
                         al_json_t *record, al_host_error_t *err);
} al_host_store_t;

/* ---- Configuration and life cycle ---------------------------------------- */

typedef struct al_host_config {
    const char *so_path;   /* initial cell; copied into gen_dir before loading */
    const char *gen_dir;   /* private generation directory (0700, created by the embedder) */
    bool start_paused;
    /* Called after loading the initial descriptor and before running cell code. */
    bool (*initial_loaded)(void *user, bool run_once, al_host_error_t *err);
    void *initial_loaded_user;
    bool controlled;      /* source-only private control channel; no native child execution */
    const char *const *grants; /* used when grants_set; otherwise the cell's declared caps */
    uint32_t grant_count;
    bool grants_set;
    uint32_t tick_ms;      /* nominal period (default 16) */
    al_host_dt_mode_t dt_mode;
    uint32_t step_deadline_ms; /* 0: off */
    al_host_on_fault_t on_fault;
    uint32_t check_invariants; /* 0: never, N: every N ticks */
    uint32_t snapshots;    /* retained pre-commit snapshots (default 1) */
    size_t mem_limit;      /* per-domain quota, 0: unlimited */
    uint64_t max_ticks;    /* 0: unlimited */
    size_t stack_bytes;    /* guard budget; 0: the whole cell-thread stack */
    const char *store_dir; /* informational (sidecar) */
    al_host_observer_t observers[AL_HOST_MAX_OBSERVERS];
    uint32_t observer_count;
    al_host_store_t store;
} al_host_config_t;

void al_host_config_init(al_host_config_t *cfg);
bool al_host_config_add_observer(al_host_config_t *cfg, const al_host_observer_t *observer);

/* Loads the initial cell, resolves imports, runs init (or load_state) and the invariants.
 * On failure returns NULL and writes {"ok":false,"error":{...}} to err (if non-NULL). */
al_host_t *al_host_create(const al_host_config_t *cfg, al_json_t *err);
/* One update point plus one step when running (requests are executed by the embedder). */
void al_host_tick(al_host_t *host);
/* Executes one request {"v":1,"id":..,"method":..,"params":{..}} and writes the full
 * response object of DESIGN.md §8.2 into a fresh writer. */
void al_host_request(al_host_t *host, const al_json_doc_t *doc, const al_json_value_t *request,
                     al_json_t *reply);
/* al_host_request for envelope version wire (1, or 3 on a negotiated managed stream,
 * runtime/include/agentlang_transfer.h): the request must carry "v":wire and the
 * reply carries it too. On wire 3 a method registered as "wire3.<name>" takes
 * precedence over <name>. ctx is handed to the method in al_host_req_t. */
void al_host_request_ex(al_host_t *host, const al_json_doc_t *doc, const al_json_value_t *request,
                        uint32_t wire, void *ctx, al_json_t *reply);
/* Run remaining orderly shutdown work unless the service already stopped. A failed
 * final checkpoint skips destroy; a known veto leaves the host available for retry. */
bool al_host_finalize(al_host_t *host, al_host_error_t *err);
/* Orderly shutdown if not done yet (destroy hook unless parked), unload, free. */
void al_host_destroy(al_host_t *host);

/* ---- Thread-safe accessors ------------------------------------------------ */

al_guard_t *al_host_guard(al_host_t *host);
uint64_t al_host_step_started_ns(const al_host_t *host); /* CLOCK_MONOTONIC; 0 when idle */
bool al_host_should_exit(const al_host_t *host, int *exit_status);
const char *al_host_cell_name(const al_host_t *host);
/* A run-once program (descriptor without step, DESIGN.md §10.6.1): the host has requested its exit. */
bool al_host_run_once(const al_host_t *host);
uint32_t al_host_tick_ms(const al_host_t *host);

/* ---- Methods ---------------------------------------------------------------- */

typedef struct al_host_req {
    const al_json_doc_t *doc;
    const al_json_value_t *params; /* object or NULL */
    const char *method;
    uint32_t wire; /* envelope version of the request: 1, or 3 (al_host_request_ex) */
    void *ctx;     /* embedder context of al_host_request_ex, else NULL */
} al_host_req_t;
typedef struct al_host_reply al_host_reply_t;
typedef void (*al_host_method_fn)(al_host_t *host, const al_host_req_t *req,
                                  al_host_reply_t *reply, void *user);

/* Adds a method or replaces one of the same name. */
bool al_host_register_method(al_host_t *host, const char *name, al_host_method_fn fn, void *user);
/* Open the result object (write members into it) or an error's details object. */
al_json_t *al_host_reply_result(al_host_reply_t *reply);
al_json_t *al_host_reply_error(al_host_reply_t *reply, const char *code, const char *message);
void al_host_reply_host_error(al_host_reply_t *reply, const al_host_error_t *err);
/* Parameter readers: false (and an E_BAD_REQUEST reply) on a wrong type. */
bool al_host_param_u64(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                       uint64_t fallback, uint64_t *out);
bool al_host_param_bool(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                        bool fallback, bool *out);
bool al_host_param_string(const al_host_req_t *req, al_host_reply_t *reply, const char *key,
                          const char *fallback, const char **out);
/* Optional `base_generation` precondition (DESIGN.md §8.2, A92): true when the parameter is absent
 * or names the active generation; otherwise replies `code` with both generations and returns false. */
bool al_host_check_base_generation(const al_host_t *host, const al_host_req_t *req,
                                   al_host_reply_t *reply, const char *code);

/* ---- Building blocks for units and the store ------------------------------ */

/* Copies so_path into the private directory under a unique name, dlopens the copy
 * (RTLD_NOW | RTLD_LOCAL) and calls symbol() to obtain the descriptor. */
al_host_image_t *al_host_image_load(al_host_t *host, const char *so_path, const char *symbol,
                                    al_host_error_t *err);
const void *al_host_image_descriptor(const al_host_image_t *image);
const char *al_host_image_path(const al_host_image_t *image);
void al_host_image_unload(al_host_t *host, al_host_image_t *image); /* dlclose + unlink */

/* The §7.3 patch of the patch method with explicit policy, for an embedder that
 * supplies a private artifact path (managed wire 3). Unknown capabilities in
 * grant are E_BAD_REQUEST; a stopped host E_SHUTTING_DOWN; quarantined live
 * state E_STATE_INVALID. Otherwise exactly the gates and outcomes of patch. */
typedef struct al_host_patch_args {
    const char *so_path, *ir_hash, *base_ir_hash, *note;
    uint32_t probation_ticks, deadline_ms;
    bool snapshot_full;
    const char *const *grant; /* capabilities added to the grant set */
    uint32_t grant_count;
} al_host_patch_args_t;
bool al_host_patch(al_host_t *host, const al_host_patch_args_t *args, al_host_error_t *err,
                   uint64_t *old_gen, uint64_t *new_gen, bool *migrated);

/* Runs fn under the guard with allocations charged to domain and the given imports. */
void al_host_run_guarded(al_host_t *host, al_domain_t *domain, const al_fnptr_t *imports,
                         al_guard_fn fn, void *arg, uint32_t deadline_ms, al_guard_result_t *out);
/* Checks the invariants of desc (NULL: active code) on state under the guard; a trap
 * counts as a violation. Returns true when they hold. */
bool al_host_check_invariants(al_host_t *host, const al_cell_descriptor_t *desc,
                              const al_fnptr_t *imports, const void *state, al_domain_t *domain,
                              uint32_t deadline_ms, al_host_fault_t *fault);

/* Gates 1-2 of DESIGN.md §7.3 for a cell image against an explicit parent, for
 * recovery replay: ABI and descriptor, cell name, ir_hash, lineage and migration
 * source (skipped when base_ir_hash is NULL), then imports and declared caps
 * resolved into slots (import_count entries). Changes no host state. */
typedef struct al_host_lineage {
    const char *ir_hash;         /* program the image must contain */
    const char *base_ir_hash;    /* parent program, or NULL for a root artifact */
    const char *state_type_hash; /* parent state type */
    const char *const *grants;
    uint32_t grant_count;
} al_host_lineage_t;
bool al_host_cell_gates(al_host_t *host, const al_host_image_t *image, const al_host_lineage_t *lineage,
                        al_fnptr_t *slots, al_host_error_t *err);
/* Runs desc->migrate under the guard on a read-only old state, building the new
 * state in a fresh domain (quota mem_limit) that the caller then owns. */
bool al_host_migrate(al_host_t *host, const al_cell_descriptor_t *desc, const al_fnptr_t *imports,
                     const void *old_state, uint32_t deadline_ms, void **state_out,
                     al_domain_t **domain_out, al_host_error_t *err);

const al_cell_descriptor_t *al_host_active_descriptor(const al_host_t *host);
const al_fnptr_t *al_host_active_imports(const al_host_t *host);
void *al_host_live_state(const al_host_t *host);
al_domain_t *al_host_live_domain(const al_host_t *host);
uint64_t al_host_generation(const al_host_t *host);
uint64_t al_host_tick_count(const al_host_t *host);
int al_host_status(const al_host_t *host);
const char *const *al_host_grants(const al_host_t *host, uint32_t *count);
size_t al_host_images_loaded(const al_host_t *host);
bool al_host_tainted(const al_host_t *host);
struct al_resources *al_host_resources(al_host_t *host);

/* Validate the affected live state after a unit signal. Park if invalid and not
 * about to be replaced by the unit's independent snapshot. */
void al_host_after_unit_trap(al_host_t *host, const al_guard_result_t *result,
                             bool restores_state, al_host_fault_t *fault);

/* Clone the live state (E_STATE_INVALID if quarantined, E_OOM on allocation failure). */
al_host_snapshot_t *al_host_snapshot_take(al_host_t *host, al_host_error_t *err);
/* Make the snapshot the live state again; consumes it and allocates nothing. */
void al_host_snapshot_restore(al_host_t *host, al_host_snapshot_t *snapshot);
void al_host_snapshot_discard(al_host_t *host, al_host_snapshot_t *snapshot);
/* Apply the host's domain quota, publish through the configured store, then install
 * the replacement state. Ownership passes only on success. */
bool al_host_replace_state(al_host_t *host, void *state, al_domain_t *domain, al_host_error_t *err);
/* Copies the entry, assigns seq and timestamp, notifies observers; returns 0 on allocation failure. */
uint64_t al_host_history_append(al_host_t *host, const al_host_history_entry_t *entry);
/* Prepares an exec record without publishing it; the caller owns the writer. */
bool al_host_history_prepare_exec(al_host_t *host, al_host_history_entry_t *entry,
                                  al_json_t *record, al_host_error_t *err);
/* Like al_host_history_append for an entry whose success reply must wait for its journal
 * record (an applied exec): observers get event->publish = err and stop at the first one
 * that fills it. COMMITTED: published (or nobody journals). VETO: definitely not published;
 * the entry is removed again and err says why. INDETERMINATE: an observer stopped the
 * service; err is set and no success or definite rollback may be replied. err must be
 * initialized and empty. */
al_host_store_outcome_t al_host_history_publish(al_host_t *host, const al_host_history_entry_t *entry,
                                                const al_json_t *record, al_host_error_t *err);
/* An uncertain journal outcome (DESIGN.md §7.8): stop serving without further mutations.
 * Later requests get E_SHUTTING_DOWN, no tick, shutdown checkpoint or destroy runs, and
 * al_host_should_exit reports AL_HOST_EXIT_FAULT. Called on the cell thread. */
void al_host_stop_service(al_host_t *host);
const al_host_history_entry_t *al_host_history(const al_host_t *host, size_t *count);
void al_host_mark_dirty(al_host_t *host);
bool al_host_dirty_since_parent(const al_host_t *host);
bool al_host_add_observer(al_host_t *host, const al_host_observer_t *observer);

/* ---- Embedding -------------------------------------------------------------- */

/* Runs fn(arg) on a new thread whose stack is a private mapping with inaccessible
 * guard pages (stack_bytes 0: 16 MiB), joins it and unmaps. Returns 0 or an errno. */
int al_host_run_cell_thread(size_t stack_bytes, void *(*fn)(void *), void *arg, void **result);

/* An extension listed in agentlang-host's table (tk-8274c3). */
typedef struct al_host_ext {
    const char *name, *usage;
    /* 0: not this extension's flag, 1: consumed the flag, 2: flag and value, -1: invalid */
    int (*parse_flag)(const char *flag, const char *value);
    bool (*pre_create)(al_host_config_t *cfg, al_host_error_t *err);
    bool (*post_create)(al_host_t *host, al_host_error_t *err);
    /* Optional: extra members of the ready line, written into its open object. */
    bool (*ready)(al_json_t *ready);
    /* Optional: runs at the update point after each tick of the host loop. */
    void (*tick)(al_host_t *host);
} al_host_ext_t;

#endif
