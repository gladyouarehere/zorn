#ifndef ZORN_PLATFORM_H
#define ZORN_PLATFORM_H

#include "zorn_rt.h"
#include "zorn_json.h"
#include "zorn_callback.h"

typedef struct {
    const char *mode, *type;
} zorn_platform_param_t;

typedef struct zorn_platform_import {
    const char *name, *sig, *cap; /* NULL cap means pure. */
    zorn_fnptr_t fn;
    const char *doc;
    const zorn_platform_param_t *params; /* NULL or terminated by a null mode. */
    const char *ret;
    bool run_once;
} zorn_platform_import_t;

const zorn_platform_import_t *zorn_platform_imports(size_t *count);
const char *const *zorn_platform_caps(size_t *count);
const char *zorn_platform_cap_doc(const char *name);
bool zorn_platform_write_manifest(zorn_json_t *json);
/* Startup-only trusted standalone adapter. Its code is outside the qualified
 * native-service closure and remains loaded for the life of the process. */
bool zorn_platform_load_native(const char *path, const char **error);
bool zorn_platform_has_native(void);
/* 0: initialized or absent, nonzero: adapter rejected initialization. */
int zorn_platform_init_callbacks(const zorn_callback_host_t *host, bool *present);

typedef struct {
    const char *code, *name, *expected_sig, *actual_sig;
} zorn_platform_error_t;

/* ==== Trusted native adapter generations (A109/A110) ======================== */

/* An adapter exports `uint32_t zorn_native_adapter_abi(void)` returning this
 * value to declare that it is reload-capable: every opaque identity lives in
 * the runtime handle table below, no process-lifetime callback is registered,
 * and no DSO-global mutable state carries identity across a replacement. A
 * legacy adapter without the symbol still loads at startup but cannot be
 * replaced. */
#define ZORN_NATIVE_ADAPTER_ABI 2u
#define ZORN_NATIVE_ADAPTER_ABI_SYMBOL "zorn_native_adapter_abi"
#define ZORN_NATIVE_IMPORTS_SYMBOL "zorn_native_imports_v1"
#define ZORN_NATIVE_CALLBACKS_SYMBOL "zorn_native_callbacks_init"

#if defined(__GNUC__)
#define ZORN_NATIVE_ADAPTER_EXPORT __attribute__((visibility("default")))
#else
#define ZORN_NATIVE_ADAPTER_EXPORT
#endif

/* Defined by the adapter. zorn_native_imports_v1 is required; the ABI marker is
 * optional and is what allows live replacement. */
ZORN_NATIVE_ADAPTER_EXPORT const zorn_platform_import_t *zorn_native_imports_v1(size_t *count);
ZORN_NATIVE_ADAPTER_EXPORT uint32_t zorn_native_adapter_abi(void);

/* Adapter generations are process-local, start at 1 and never repeat. 0 means
 * no adapter is loaded. `zorn_platform_native_generation` is the published
 * generation; a staged candidate is visible only through its own number. */
uint64_t zorn_platform_native_generation(void);
/* True only while the published adapter is reload-capable, exports no callback
 * initialization, and no callback was ever bound for this process. */
bool zorn_platform_native_patch_supported(void);
/* Load a candidate replacement without publishing it. Fails closed for a
 * legacy or callback-bound current adapter, a non-reload-capable candidate, a
 * candidate that exports callbacks, a stale base_generation, or a candidate
 * already staged. On success the candidate is retained for the process
 * lifetime even if it is later discarded, so addresses it handed to foreign
 * code and handles it issued stay valid. */
bool zorn_platform_native_stage(const char *path, uint64_t base_generation,
                                uint64_t *generation, const char **error);
/* Publish the staged generation, or redirect resolution to an already
 * published one (code rollback). Old generations are never unloaded. */
bool zorn_platform_native_publish(uint64_t generation);
bool zorn_platform_native_select(uint64_t generation);
/* Drop a staged generation that was not published. Its DSO stays loaded. */
void zorn_platform_native_discard(uint64_t generation);

/* Resolve into a candidate's own slots. Use them only on success. Error strings
 * borrow from the registry and wanted; expected_sig is NULL for an unknown name.
 * generation 0 resolves against the published adapter; any other value resolves
 * against that loaded generation, staged or published. */
bool zorn_platform_resolve_at(uint64_t generation, const zorn_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, zorn_fnptr_t *slots_out, zorn_platform_error_t *err);
bool zorn_platform_resolve(const zorn_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, zorn_fnptr_t *slots_out, zorn_platform_error_t *err);

/* ==== Stable opaque native handles ========================================= */

/* One process-wide table, shared by every adapter generation. It copies the
 * nominal type name, so identity does not depend on an adapter's string
 * literals and survives replacement or rollback; the pointer itself stays
 * owned by the provider, which must clear or replace an inout Handle<T> when it
 * destroys the object. A nonzero handle is process-local: it is not portable
 * across processes, hosts or restarts. Lookup of a stale or mistyped handle traps. */
zorn_handle_t zorn_native_handle_put(zorn_ctx_t *ctx, void *ptr, const char *type);
void *zorn_native_handle_get(zorn_ctx_t *ctx, zorn_handle_t handle, const char *type);
void zorn_native_handle_invalidate(zorn_ctx_t *ctx, zorn_handle_t handle, const char *type);

/* The host passes this table to an adapter at load/stage time, so a generated
 * adapter needs no undefined runtime symbol at link time (adapter builds use
 * -z defs) and every generation uses the same handle identity. */
#define ZORN_NATIVE_HANDLE_ABI 1u
#define ZORN_NATIVE_HANDLES_SYMBOL "zorn_native_handles_init"
typedef struct zorn_native_handle_api {
    uint32_t abi_version, size;
    zorn_handle_t (*put)(zorn_ctx_t *, void *, const char *);
    void *(*get)(zorn_ctx_t *, zorn_handle_t, const char *);
    void (*invalidate)(zorn_ctx_t *, zorn_handle_t, const char *);
} zorn_native_handle_api_t;
/* Optional adapter export: nonzero refuses the adapter. */
ZORN_NATIVE_ADAPTER_EXPORT int zorn_native_handles_init(const zorn_native_handle_api_t *api);

/* Log (DESIGN.md §8.5). The zorn_log_* providers never call the sink: each
 * appends one typed record to a fixed 64 KiB buffer of the calling thread. The
 * first record that does not fit is dropped and counted, and so is every later
 * record until the next flush, so the delivered records are a gap-free prefix of
 * the issued ones. A record is committed atomically with respect to a nonlocal
 * exit (a trap), so an interrupted call leaves no partial record. */
typedef void (*zorn_platform_log_sink_t)(void *user, const char *bytes, size_t len);

/* Configure the process-wide sink before starting cells or while quiescent;
 * NULL restores stderr. The sink receives one record per call, without its
 * terminating newline, and is called only from zorn_platform_log_flush. */
void zorn_platform_set_log_sink(zorn_platform_log_sink_t fn, void *user);

/* Host side, never from cell code: deliver the calling thread's buffered
 * records in order through the sink (integers as "%" PRId64, floats as "%.*g"
 * with DBL_DECIMAL_DIG), then, if any were dropped, one record
 * "zorn: <N> log records dropped"; then empty the buffer and reset the
 * count. zorn_host_run_guarded calls it after every guarded activation, whatever
 * its outcome, before the host acts on that outcome. */
void zorn_platform_log_flush(void);

/* Standard output of the program (DESIGN.md §10.6.1). zorn_stdout_line stages an
 * output record in the same buffer, under the same budget and prefix rule, as a
 * log record; zorn_platform_log_flush writes it, in issue order, as its bytes
 * followed by "\n" to this descriptor (default STDOUT_FILENO) with write(2),
 * ignoring failures. Set it before starting cells or while quiescent. */
void zorn_platform_set_output_fd(int fd);
/* Binary application stderr, independent of the host's diagnostic stream. */
void zorn_platform_set_stderr_fd(int fd);

/* Program arguments (DESIGN.md §10.6.5): the host's --arg values in order, read by the
 * zorn_arg_count, zorn_arg_len and zorn_arg_byte providers under the `args` capability. values must
 * stay valid while cells run (argv does). Host side, before starting cells; false when out of
 * memory, keeping the previous arguments. */
bool zorn_platform_set_args(size_t count, const char *const *values);

/* Clock. The clock import samples CLOCK_MONOTONIC on each call and publishes
 * successful samples; on failure it returns the last published value or 0.
 * The host also publishes before each activation and on watchdog wakes.
 * Refresh returns its own sample without overwriting a later one. */
uint64_t zorn_platform_clock_refresh(void);

#endif
