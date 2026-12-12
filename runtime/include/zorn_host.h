#ifndef ZORN_HOST_H
#define ZORN_HOST_H

/* Live host core (DESIGN.md §7.2-7.7, §7.9, §8.2). Runtime-internal.
 *
 * Every function is called on the cell thread unless it is marked thread-safe.
 * The cell thread must have a fixed stack mapping (see zorn_host_run_cell_thread);
 * the guard refuses the auto-growing initial thread. */

#include "zorn_guard.h"
#include "zorn_json.h"
#include "zorn_mem.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct zorn_host zorn_host_t;
typedef struct zorn_host_image zorn_host_image_t;
typedef struct zorn_host_snapshot zorn_host_snapshot_t;

enum { ZORN_HOST_RUNNING, ZORN_HOST_PAUSED, ZORN_HOST_PARKED };
typedef enum { ZORN_DT_NOMINAL, ZORN_DT_MEASURED } zorn_host_dt_mode_t;
typedef enum { ZORN_ON_FAULT_PARK, ZORN_ON_FAULT_EXIT, ZORN_ON_FAULT_RESTORE } zorn_host_on_fault_t;

#define ZORN_HOST_RING 8           /* committed generations retained besides the active one */
#define ZORN_HOST_MAX_OBSERVERS 8
#define ZORN_HOST_MAX_DETAILS 8
#define ZORN_HOST_EXIT_FAULT 1     /* exit status for on-fault exit and an uncertain store outcome */

/* ---- Structured errors and fault records -------------------------------- */

typedef enum { ZORN_DETAIL_STRING, ZORN_DETAIL_U64, ZORN_DETAIL_BOOL, ZORN_DETAIL_NULL } zorn_host_detail_kind_t;
typedef struct zorn_host_detail {
    const char *key; /* static */
    zorn_host_detail_kind_t kind;
    uint64_t u64;
    char str[160];
} zorn_host_detail_t;

/* A fault record (DESIGN.md §7.5). Strings are copies: a record outlives the image. */
typedef struct zorn_host_fault {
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
    bool validated, valid; /* zorn_reflect_validate after a tier-2 event */
    char validate_reason[64];
} zorn_host_fault_t;

typedef struct zorn_host_error {
    const char *code; /* static E_* name; NULL means no error */
    char message[256];
    int rolled_back;  /* -1: absent, 0: false, 1: true */
    zorn_host_detail_t details[ZORN_HOST_MAX_DETAILS];
    uint32_t detail_count;
    zorn_host_fault_t fault;
} zorn_host_error_t;

void zorn_host_error_init(zorn_host_error_t *err);
void zorn_host_error_set(zorn_host_error_t *err, const char *code, const char *fmt, ...)
    __attribute__((format(printf, 3, 4)));
void zorn_host_error_str(zorn_host_error_t *err, const char *key, const char *value); /* NULL: null */
void zorn_host_error_u64(zorn_host_error_t *err, const char *key, uint64_t value);
void zorn_host_error_bool(zorn_host_error_t *err, const char *key, bool value);
/* Writes {"code","message","details"} with rolled_back and fault inside details. */
bool zorn_host_error_write(zorn_json_t *json, const zorn_host_error_t *err);
bool zorn_host_fault_write(zorn_json_t *json, const zorn_host_fault_t *fault);
/* Describe a guard result. sites are the trap-site table of the code that ran. */
void zorn_host_fault_describe(zorn_host_t *host, const zorn_trap_site_t *sites, uint32_t site_count,
                            const zorn_guard_result_t *result, const char *phase,
                            zorn_host_fault_t *out);
bool zorn_host_fault_is_timeout(const zorn_host_fault_t *fault);

/* ---- History, events, commit participants ------------------------------- */

typedef struct zorn_host_history_entry {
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
    zorn_host_fault_t fault;
} zorn_host_history_entry_t;

typedef enum {
    ZORN_HOST_EV_HISTORY,  /* an entry was appended (entry) or a generation was superseded */
    ZORN_HOST_EV_ACTIVATE, /* a candidate became active for probation (gen) */
    ZORN_HOST_EV_STATUS,   /* the status changed (status, fault when parked) */
} zorn_host_event_kind_t;

typedef struct zorn_host_event {
    zorn_host_event_kind_t kind;
    const zorn_host_history_entry_t *entry;
    uint64_t gen;
    int status;
    const zorn_host_fault_t *fault;
    /* HISTORY event of zorn_host_history_publish: an observer that journals the entry
     * reports a failure here, and calls zorn_host_stop_service when the outcome is
     * uncertain (DESIGN.md §7.8 "Publication"). NULL for every other event. */
    zorn_host_error_t *publish;
    const zorn_json_t *journal_record; /* prepared exec record, when a store is configured */
} zorn_host_event_t;

typedef enum {
    ZORN_HOST_TR_START, ZORN_HOST_TR_PATCH, ZORN_HOST_TR_ROLLBACK_CODE, ZORN_HOST_TR_ROLLBACK_SNAPSHOT
} zorn_host_transition_t;
const char *zorn_host_transition_name(zorn_host_transition_t t); /* "start", "patch", "rollback-code", ... */

/* Everything a commit decision needs. Pointers are valid only during the callback. */
typedef struct zorn_host_commit {
    zorn_host_transition_t transition;
    uint64_t gen, seq;               /* reserved generation; seq becomes the commit id */
    uint64_t parent_gen, parent_seq; /* active commit superseded; 0 for start */
    uint64_t target_gen, target_seq; /* rollback target occurrence; 0 otherwise */
    const char *artifact_path;       /* the private loaded copy */
    const zorn_cell_descriptor_t *desc;
    const void *state;               /* candidate state, desc->types[desc->state_type] */
    uint64_t tick;
    bool dirty_since_parent;         /* live state mutated since the parent commit */
    uint32_t probation_ticks;
    const char *const *grants;       /* proposed full grant set */
    uint32_t grant_count;
    const char *note;
} zorn_host_commit_t;

typedef struct zorn_host_observer {
    void (*on_event)(void *user, zorn_host_t *host, const zorn_host_event_t *event);
    /* Optional veto before the terminal participant: return false and fill veto. */
    bool (*on_commit)(void *user, zorn_host_t *host, const zorn_host_commit_t *commit,
                      zorn_host_error_t *veto);
    void *user;
} zorn_host_observer_t;

typedef enum {
    ZORN_HOST_STORE_COMMITTED,    /* durable; no later veto */
    ZORN_HOST_STORE_VETO,         /* refused before journal publication */
    ZORN_HOST_STORE_INDETERMINATE /* append/sync uncertain: the host stops serving */
} zorn_host_store_outcome_t;

typedef struct zorn_host_recovery {
    const zorn_cell_descriptor_t *desc; /* in: the loaded active artifact */
    size_t mem_limit;                 /* in: quota for the state domain */
    void *state;                      /* out: state block allocated in domain; ownership passes */
    zorn_domain_t *domain;
    uint64_t gen, commit_seq, tick;   /* out: committed identity */
    uint64_t next_gen, next_seq;      /* out: high-water marks (next numbers to hand out) */
    const char *const *grants;        /* out: committed grants (copied) */
    uint32_t grant_count;
    bool grants_set, dirty;
} zorn_host_recovery_t;

/* The single terminal store participant. Every member is optional. */
typedef struct zorn_host_store {
    bool (*reserve_gen)(void *user, zorn_host_t *host, uint64_t gen, zorn_host_error_t *err);
    zorn_host_store_outcome_t (*commit)(void *user, zorn_host_t *host, const zorn_host_commit_t *commit,
                                      zorn_host_error_t *err);
    bool (*before_destroy)(void *user, zorn_host_t *host, zorn_host_error_t *err);
    bool (*fault_restore)(void *user, zorn_host_t *host);   /* on-fault restore without a snapshot */
    bool (*load_state)(void *user, zorn_host_t *host, zorn_host_recovery_t *rec, zorn_host_error_t *err);
    /* Fresh start (no load_state): the first generation to hand out, above every generation
     * the store already reserved (a failed root commit leaves a reservation). 0: 1. */
    uint64_t (*first_gen)(void *user, zorn_host_t *host);
    void *user;
    /* Successful non-probation step. Report a manual batch failure in err; NULL for scheduled steps. */
    void (*after_step)(void *user, zorn_host_t *host, zorn_host_error_t *err);
    /* Publish a validated recovery candidate at the live tick before installing it. */
    bool (*publish_fault_restore)(void *user, zorn_host_t *host, const void *state, zorn_host_error_t *err);
    void (*history_summary)(void *user, uint64_t *entries, uint64_t *last_seq);
    bool (*prepare_exec)(void *user, zorn_host_t *host, const zorn_host_history_entry_t *entry,
                         zorn_json_t *record, zorn_host_error_t *err);
} zorn_host_store_t;

/* ---- Configuration and life cycle ---------------------------------------- */

typedef struct zorn_host_config {
    const char *so_path;   /* initial cell; copied into gen_dir before loading */
    const char *gen_dir;   /* private generation directory (0700, created by the embedder) */
    bool start_paused;
    /* Called after loading the initial descriptor and before running cell code. */
    bool (*initial_loaded)(void *user, bool run_once, zorn_host_error_t *err);
    void *initial_loaded_user;
    bool controlled;      /* source-only private control channel; no native child execution */
    const char *const *grants; /* used when grants_set; otherwise the cell's declared caps */
    uint32_t grant_count;
    bool grants_set;
    uint32_t tick_ms;      /* nominal period (default 16) */
    zorn_host_dt_mode_t dt_mode;
    uint32_t step_deadline_ms; /* 0: off */
    zorn_host_on_fault_t on_fault;
    uint32_t check_invariants; /* 0: never, N: every N ticks */
    uint32_t snapshots;    /* retained pre-commit snapshots (default 1) */
    size_t mem_limit;      /* per-domain quota, 0: unlimited */
    uint64_t max_ticks;    /* 0: unlimited */
    size_t stack_bytes;    /* guard budget; 0: the whole cell-thread stack */
    const char *store_dir; /* informational (sidecar) */
    zorn_host_observer_t observers[ZORN_HOST_MAX_OBSERVERS];
    uint32_t observer_count;
    zorn_host_store_t store;
} zorn_host_config_t;

void zorn_host_config_init(zorn_host_config_t *cfg);
bool zorn_host_config_add_observer(zorn_host_config_t *cfg, const zorn_host_observer_t *observer);

/* Loads the initial cell, resolves imports, runs init (or load_state) and the invariants.
 * On failure returns NULL and writes {"ok":false,"error":{...}} to err (if non-NULL). */
zorn_host_t *zorn_host_create(const zorn_host_config_t *cfg, zorn_json_t *err);
/* One update point plus one step when running (requests are executed by the embedder). */
void zorn_host_tick(zorn_host_t *host);
/* Executes one request {"v":1,"id":..,"method":..,"params":{..}} and writes the full
 * response object of DESIGN.md §8.2 into a fresh writer. */
void zorn_host_request(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                     zorn_json_t *reply);
/* zorn_host_request for envelope version wire (1, or 3 on a negotiated managed stream,
 * runtime/include/zorn_transfer.h): the request must carry "v":wire and the
 * reply carries it too. On wire 3 a method registered as "wire3.<name>" takes
 * precedence over <name>. ctx is handed to the method in zorn_host_req_t. */
void zorn_host_request_ex(zorn_host_t *host, const zorn_json_doc_t *doc, const zorn_json_value_t *request,
                        uint32_t wire, void *ctx, zorn_json_t *reply);
/* Run remaining orderly shutdown work unless the service already stopped. A failed
 * final checkpoint skips destroy; a known veto leaves the host available for retry. */
bool zorn_host_finalize(zorn_host_t *host, zorn_host_error_t *err);
/* Orderly shutdown if not done yet (destroy hook unless parked), unload, free. */
void zorn_host_destroy(zorn_host_t *host);

/* ---- Thread-safe accessors ------------------------------------------------ */

zorn_guard_t *zorn_host_guard(zorn_host_t *host);
uint64_t zorn_host_step_started_ns(const zorn_host_t *host); /* CLOCK_MONOTONIC; 0 when idle */
bool zorn_host_should_exit(const zorn_host_t *host, int *exit_status);
const char *zorn_host_cell_name(const zorn_host_t *host);
/* A run-once program (descriptor without step, DESIGN.md §10.6.1): the host has requested its exit. */
bool zorn_host_run_once(const zorn_host_t *host);
uint32_t zorn_host_tick_ms(const zorn_host_t *host);

/* ---- Methods ---------------------------------------------------------------- */

typedef struct zorn_host_req {
    const zorn_json_doc_t *doc;
    const zorn_json_value_t *params; /* object or NULL */
    const char *method;
    uint32_t wire; /* envelope version of the request: 1, or 3 (zorn_host_request_ex) */
    void *ctx;     /* embedder context of zorn_host_request_ex, else NULL */
} zorn_host_req_t;
typedef struct zorn_host_reply zorn_host_reply_t;
typedef void (*zorn_host_method_fn)(zorn_host_t *host, const zorn_host_req_t *req,
                                  zorn_host_reply_t *reply, void *user);

/* Adds a method or replaces one of the same name. */
bool zorn_host_register_method(zorn_host_t *host, const char *name, zorn_host_method_fn fn, void *user);
/* Attach extension-owned data to this host, freed before its images and directory. */
bool zorn_host_set_unit_data(zorn_host_t *host, void *data, void (*destroy)(zorn_host_t *, void *));
/* Open the result object (write members into it) or an error's details object. */
zorn_json_t *zorn_host_reply_result(zorn_host_reply_t *reply);
zorn_json_t *zorn_host_reply_error(zorn_host_reply_t *reply, const char *code, const char *message);
void zorn_host_reply_host_error(zorn_host_reply_t *reply, const zorn_host_error_t *err);
/* Parameter readers: false (and an E_BAD_REQUEST reply) on a wrong type. */
bool zorn_host_param_u64(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                       uint64_t fallback, uint64_t *out);
bool zorn_host_param_bool(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                        bool fallback, bool *out);
bool zorn_host_param_string(const zorn_host_req_t *req, zorn_host_reply_t *reply, const char *key,
                          const char *fallback, const char **out);
/* Optional `base_generation` precondition (DESIGN.md §8.2, A92): true when the parameter is absent
 * or names the active generation; otherwise replies `code` with both generations and returns false. */
bool zorn_host_check_base_generation(const zorn_host_t *host, const zorn_host_req_t *req,
                                   zorn_host_reply_t *reply, const char *code);
/* Parse an optional standalone guard and perform its cell-thread handshake. */
bool zorn_host_guard_nonce(const zorn_host_req_t *req, zorn_host_reply_t *reply, bool allowed, uint64_t *nonce);
bool zorn_host_frame_gate(zorn_host_t *host, uint64_t nonce, zorn_host_error_t *err);

/* ---- Building blocks for units and the store ------------------------------ */

/* Copies so_path into the private directory under a unique name, dlopens the copy
 * (RTLD_NOW | RTLD_LOCAL) and calls symbol() to obtain the descriptor. */
zorn_host_image_t *zorn_host_image_load(zorn_host_t *host, const char *so_path, const char *symbol,
                                    zorn_host_error_t *err);
const void *zorn_host_image_descriptor(const zorn_host_image_t *image);
const char *zorn_host_image_path(const zorn_host_image_t *image);
void zorn_host_image_unload(zorn_host_t *host, zorn_host_image_t *image); /* dlclose + unlink */

/* The §7.3 patch of the patch method with explicit policy, for an embedder that
 * supplies a private artifact path (managed wire 3). Unknown capabilities in
 * grant are E_BAD_REQUEST; a stopped host E_SHUTTING_DOWN; quarantined live
 * state E_STATE_INVALID. Otherwise exactly the gates and outcomes of patch. */
typedef struct zorn_host_patch_args {
    const char *so_path, *ir_hash, *base_ir_hash, *note;
    uint32_t probation_ticks, deadline_ms;
    bool snapshot_full;
    const char *const *grant; /* capabilities added to the grant set */
    uint32_t grant_count;
} zorn_host_patch_args_t;
bool zorn_host_patch(zorn_host_t *host, const zorn_host_patch_args_t *args, zorn_host_error_t *err,
                   uint64_t *old_gen, uint64_t *new_gen, bool *migrated);

/* ---- Retained staging (DESIGN.md §7.3, stage/publish/abort) ---------------- */

/* A verified candidate held beside the active generation. `stage` runs every
 * patch gate, migrates or clones the pinned live state into a private instance,
 * checks invariants and runs a bounded replay on that instance only. The active
 * generation, its state, grants, status, tick and history are untouched. The
 * caller may stage several candidates; publish one and abort the rest.
 *
 * Replay batches are exact provider payloads (a world.events batch or another
 * delegated-contract document). During the trial every provider submit is
 * captured in the host's trial output instead of reaching its endpoint; the
 * result carries the output identity and the final state identity. */
#define ZORN_HOST_CANDIDATE_ID_MAX 40
#define ZORN_HOST_TRIAL_TICKS_MAX 64
#define ZORN_HOST_TRIAL_BATCHES_MAX 64
#define ZORN_HOST_TRIAL_BYTES_MAX (256u * 1024u)
#define ZORN_HOST_TRIAL_PROTOCOL "zorn.trial/v1"
#define ZORN_HOST_CATCHUP_TICKS_MAX 256
#define ZORN_HOST_CANDIDATES_MAX 4
#define ZORN_HOST_RECEIPTS_MAX 8

typedef struct zorn_host_stage_args {
    const char *candidate_id; /* optional; the host assigns one when NULL/empty */
    const char *so_path, *ir_hash, *base_ir_hash, *note;
    uint64_t base_generation; /* exact active generation the candidate extends */
    uint64_t base_commit;     /* opaque supervisor commit, echoed in the receipt */
    uint64_t cursor, epoch;   /* pinned world identity, rechecked by publish */
    uint32_t trial_ticks;     /* bounded replay steps on the private instance */
    uint32_t deadline_ms;
    const char **grant; /* capabilities added to the grant set */
    uint32_t grant_count;
    const char **trial_batch; /* optional exact replay payloads */
    const uint64_t *trial_batch_len;
    uint32_t trial_batch_count;
    bool binary; /* retain packet boundaries and require a matching trial_id at publish */
} zorn_host_stage_args_t;

typedef struct zorn_host_trial_result {
    char candidate_id[ZORN_HOST_CANDIDATE_ID_MAX];
    uint64_t ran_ticks, tick, cursor, epoch, submissions;
    uint64_t trial_id; /* nonzero for the exact binary pass */
    bool invariants;
    char state_type_hash[65];
    char state_digest[65];  /* sha256 over the reflective state JSON, when available */
    char output_digest[65]; /* sha256 over the bounded trial output, always set */
} zorn_host_trial_result_t;

typedef struct zorn_host_publish_args {
    const char *candidate_id;
    uint64_t base_commit; /* must equal the candidate's staged commit */
    const char *base_ir_hash;
    uint64_t cursor, epoch; /* must equal the candidate's pinned identity */
    const char *idempotency_key; /* optional; duplicate publishes replay the receipt */
    uint32_t deadline_ms;
    uint32_t catch_up_ticks; /* 0: the default bound (ZORN_HOST_CATCHUP_TICKS_MAX) */
    const char **catch_up_batch; /* exact replay payloads applied before the swap */
    const uint64_t *catch_up_batch_len;
    uint32_t catch_up_batch_count;
    uint64_t trial_id; /* binary: last inspected pass. No further replay at publish. */
} zorn_host_publish_args_t;

typedef struct zorn_host_receipt {
    char candidate_id[ZORN_HOST_CANDIDATE_ID_MAX];
    char ir_hash[65], state_type_hash[65], trial_digest[65];
    uint64_t old_gen, new_gen, commit_id, generation;
    uint64_t base_commit, cursor, epoch, ran_ticks;
    uint64_t trial_id;
    bool replayed;
} zorn_host_receipt_t;

bool zorn_host_stage(zorn_host_t *host, const zorn_host_stage_args_t *args,
                     zorn_host_trial_result_t *result, zorn_host_error_t *err);
/* Rechecks the candidate's base commit/IR, grants, cursor, epoch and generation,
 * applies bounded catch-up replay, then swaps code, state and grants together
 * under the next generation and commits through the store. A failure leaves the
 * active generation and the retained candidate intact. */
bool zorn_host_publish(zorn_host_t *host, const zorn_host_publish_args_t *args,
                       zorn_host_receipt_t *receipt, zorn_host_error_t *err);
/* Releases a retained candidate's state, code and grants and records the
 * attempt as rejected with E_ABORTED. A published candidate cannot be aborted. */
bool zorn_host_abort(zorn_host_t *host, const char *candidate_id, zorn_host_error_t *err);

/* Runs fn under the guard with allocations charged to domain and the given imports. */
void zorn_host_run_guarded(zorn_host_t *host, zorn_domain_t *domain, const zorn_fnptr_t *imports,
                         zorn_guard_fn fn, void *arg, uint32_t deadline_ms, zorn_guard_result_t *out);
/* Checks the invariants of desc (NULL: active code) on state under the guard; a trap
 * counts as a violation. Returns true when they hold. */
bool zorn_host_check_invariants(zorn_host_t *host, const zorn_cell_descriptor_t *desc,
                              const zorn_fnptr_t *imports, const void *state, zorn_domain_t *domain,
                              uint32_t deadline_ms, zorn_host_fault_t *fault);

/* Gates 1-2 of DESIGN.md §7.3 for a cell image against an explicit parent, for
 * recovery replay: ABI and descriptor, cell name, ir_hash, lineage and migration
 * source (skipped when base_ir_hash is NULL), then imports and declared caps
 * resolved into slots (import_count entries). Changes no host state. */
typedef struct zorn_host_lineage {
    const char *ir_hash;         /* program the image must contain */
    const char *base_ir_hash;    /* parent program, or NULL for a root artifact */
    const char *state_type_hash; /* parent state type */
    const char *const *grants;
    uint32_t grant_count;
} zorn_host_lineage_t;
bool zorn_host_cell_gates(zorn_host_t *host, const zorn_host_image_t *image, const zorn_host_lineage_t *lineage,
                        zorn_fnptr_t *slots, zorn_host_error_t *err);
/* Runs desc->migrate under the guard on a read-only old state, building the new
 * state in a fresh domain (quota mem_limit) that the caller then owns. */
bool zorn_host_migrate(zorn_host_t *host, const zorn_cell_descriptor_t *desc, const zorn_fnptr_t *imports,
                     const void *old_state, uint32_t deadline_ms, void **state_out,
                     zorn_domain_t **domain_out, zorn_host_error_t *err);

const zorn_cell_descriptor_t *zorn_host_active_descriptor(const zorn_host_t *host);
const zorn_fnptr_t *zorn_host_active_imports(const zorn_host_t *host);
void *zorn_host_live_state(const zorn_host_t *host);
zorn_domain_t *zorn_host_live_domain(const zorn_host_t *host);
uint64_t zorn_host_generation(const zorn_host_t *host);
uint64_t zorn_host_tick_count(const zorn_host_t *host);
int zorn_host_status(const zorn_host_t *host);
const char *const *zorn_host_grants(const zorn_host_t *host, uint32_t *count);
size_t zorn_host_images_loaded(const zorn_host_t *host);
bool zorn_host_tainted(const zorn_host_t *host);
struct zorn_resources *zorn_host_resources(zorn_host_t *host);

/* Validate the affected live state after a unit signal. Park if invalid and not
 * about to be replaced by the unit's independent snapshot. */
void zorn_host_after_unit_trap(zorn_host_t *host, const zorn_guard_result_t *result,
                             bool restores_state, zorn_host_fault_t *fault);

/* Clone the live state (E_STATE_INVALID if quarantined, E_OOM on allocation failure). */
zorn_host_snapshot_t *zorn_host_snapshot_take(zorn_host_t *host, zorn_host_error_t *err);
/* Make the snapshot the live state again; consumes it and allocates nothing. */
void zorn_host_snapshot_restore(zorn_host_t *host, zorn_host_snapshot_t *snapshot);
void zorn_host_snapshot_discard(zorn_host_t *host, zorn_host_snapshot_t *snapshot);
/* Apply the host's domain quota, publish through the configured store, then install
 * the replacement state. Ownership passes only on success. */
bool zorn_host_replace_state(zorn_host_t *host, void *state, zorn_domain_t *domain, zorn_host_error_t *err);
/* Copies the entry, assigns seq and timestamp, notifies observers; returns 0 on allocation failure. */
uint64_t zorn_host_history_append(zorn_host_t *host, const zorn_host_history_entry_t *entry);
/* Prepares an exec record without publishing it; the caller owns the writer. */
bool zorn_host_history_prepare_exec(zorn_host_t *host, zorn_host_history_entry_t *entry,
                                  zorn_json_t *record, zorn_host_error_t *err);
/* Like zorn_host_history_append for an entry whose success reply must wait for its journal
 * record (an applied exec): observers get event->publish = err and stop at the first one
 * that fills it. COMMITTED: published (or nobody journals). VETO: definitely not published;
 * the entry is removed again and err says why. INDETERMINATE: an observer stopped the
 * service; err is set and no success or definite rollback may be replied. err must be
 * initialized and empty. */
zorn_host_store_outcome_t zorn_host_history_publish(zorn_host_t *host, const zorn_host_history_entry_t *entry,
                                                const zorn_json_t *record, zorn_host_error_t *err);
/* An uncertain journal outcome (DESIGN.md §7.8): stop serving without further mutations.
 * Later requests get E_SHUTTING_DOWN, no tick, shutdown checkpoint or destroy runs, and
 * zorn_host_should_exit reports ZORN_HOST_EXIT_FAULT. Called on the cell thread. */
void zorn_host_stop_service(zorn_host_t *host);
const zorn_host_history_entry_t *zorn_host_history(const zorn_host_t *host, size_t *count);
void zorn_host_mark_dirty(zorn_host_t *host);
bool zorn_host_dirty_since_parent(const zorn_host_t *host);
bool zorn_host_add_observer(zorn_host_t *host, const zorn_host_observer_t *observer);

/* ---- Embedding -------------------------------------------------------------- */

/* Runs fn(arg) on a new thread whose stack is a private mapping with inaccessible
 * guard pages (stack_bytes 0: 16 MiB), joins it and unmaps. Returns 0 or an errno. */
int zorn_host_run_cell_thread(size_t stack_bytes, void *(*fn)(void *), void *arg, void **result);

/* An extension listed in zorn-host's table (tk-8274c3). */
typedef struct zorn_host_ext {
    const char *name, *usage;
    /* 0: not this extension's flag, 1: consumed the flag, 2: flag and value, -1: invalid */
    int (*parse_flag)(const char *flag, const char *value);
    bool (*pre_create)(zorn_host_config_t *cfg, zorn_host_error_t *err);
    bool (*post_create)(zorn_host_t *host, zorn_host_error_t *err);
    /* Optional: extra members of the ready line, written into its open object. */
    bool (*ready)(zorn_json_t *ready);
    /* Optional: runs at the update point after each tick of the host loop. */
    void (*tick)(zorn_host_t *host);
} zorn_host_ext_t;

#endif
