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
/* Host side, before starting cells: resolve provider endpoints from the final
 * environment. Idempotent; never called on a cell stack. */
void zorn_platform_init_endpoints(void);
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

/* Resolve into a candidate's own slots. Use them only on success. Error strings
 * borrow from the registry and wanted; expected_sig is NULL for an unknown name. */
bool zorn_platform_resolve(const zorn_import_t *wanted, uint32_t wanted_count,
                         const char *const *granted, uint32_t granted_count,
                         bool allow_run_once, zorn_fnptr_t *slots_out, zorn_platform_error_t *err);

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
