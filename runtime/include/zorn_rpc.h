#ifndef ZORN_RPC_H
#define ZORN_RPC_H

/* Control plane of zorn-host (DESIGN.md §7.2, §8.1-8.2). Runtime-internal.
 *
 * Threads: the cell thread (a fixed-stack thread of zorn_host_run_cell_thread)
 * owns the host and runs zorn_rpc_run; the RPC thread owns the control streams
 * and, in standalone mode, the listener. The two meet in a mutex-protected FIFO queue:
 * the RPC thread parses a request line, the cell thread executes it at an
 * update point, the RPC thread writes the reply. ping and interrupt never
 * enter the queue.
 *
 * Wire limits: a request line may hold at most ZORN_RPC_MAX_REQUEST bytes, not
 * counting its terminating "\n"; a longer line is answered with E_BAD_REQUEST
 * and the connection is closed. Blank lines are ignored. A connection executes
 * its own requests one at a time in order; use several connections for
 * concurrent requests (for example ping or interrupt while a patch runs).
 * EOF on the managed stream stops the host at the next update point.
 *
 * Request timeout: --request-timeout-ms, or a top-level "timeout_ms" of the
 * request; 0 means no limit. It runs from the moment the request enters the
 * queue (a later line of the same connection enters it after the earlier
 * reply). The RPC thread and the cell thread compete for a queued request
 * under the queue mutex: if the timeout wins, the reply is E_CELL_BUSY and the
 * request never runs; once the cell thread has taken it, the reply reports
 * the outcome however long it takes.
 *
 * ping reports, besides pid, cell_name, status and step_running_ms (0 when no
 * guarded call runs), "queued": the requests waiting for the cell thread.
 *
 * A managed stream may negotiate private wire 3 instead (zorn_transfer.h);
 * its shared transfer verbs run on the RPC thread like ping. */

#include "zorn_host.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#define ZORN_RPC_PATH_MAX 108 /* sizeof(sun_path): a socket path has at most 107 bytes */
#define ZORN_RPC_MAX_REQUEST (1024 * 1024)
#define ZORN_RPC_DEFAULT_TIMEOUT_MS 5000

/* ---- Discovery and paths (DESIGN.md §8.1) ---------------------------------- */

/* Only the same user may connect. */
bool zorn_rpc_peer_allowed(uid_t peer, uid_t self);
/* SO_PEERCRED of a connected Unix stream socket. */
bool zorn_rpc_peer_uid(int fd, uid_t *uid);
/* Before startup: require a connected Unix stream and set nonblocking and close-on-exec. */
bool zorn_rpc_prepare_control_fd(int fd, zorn_host_error_t *err);

/* explicit (--socket-dir), else $ZORN_RUNTIME_DIR, else $XDG_RUNTIME_DIR/zorn,
 * else /tmp/zorn-<uid>. Errors are E_INIT_FAILED with details.reason. */
bool zorn_rpc_runtime_dir(const char *explicit_dir, char *out, size_t cap, zorn_host_error_t *err);
/* Creates dir with mode 0700 when missing (not its parents), then verifies with
 * lstat that it is a directory, not a symlink, owned by this user and closed to
 * group and others. */
bool zorn_rpc_prepare_dir(const char *dir, zorn_host_error_t *err);
/* <dir>/<cell>-<pid>.sock; refuses a path of ZORN_RPC_PATH_MAX bytes or more. */
bool zorn_rpc_socket_path(const char *dir, const char *cell, long pid, char out[ZORN_RPC_PATH_MAX],
                        zorn_host_error_t *err);
/* Creates the private generation directory <dir>/host-<pid>.d (0700). A stale
 * directory of a dead process with the same pid is emptied and reused. */
bool zorn_rpc_make_gen_dir(const char *dir, long pid, char *out, size_t cap, zorn_host_error_t *err);
/* Unlinks the regular files left in a generation directory, then the directory. */
void zorn_rpc_remove_gen_dir(const char *path);

/* ---- Signals ------------------------------------------------------------------ */

/* Call on the initial thread before any other thread exists: ignores SIGPIPE,
 * installs SIGINT/SIGTERM handlers that only record the signal, and blocks both
 * so that only the RPC thread receives them (inside ppoll). The first signal
 * requests an orderly shutdown at the next update point; a further one also
 * interrupts a running entry. */
bool zorn_rpc_signals_install(void);

/* ---- Server --------------------------------------------------------------------- */

typedef struct zorn_rpc zorn_rpc_t;

typedef struct zorn_rpc_config {
    const char *dir;             /* verified runtime directory, or NULL for a managed stream */
    int control_fd;              /* prepared inherited stream, used only when dir is NULL */
    uint32_t request_timeout_ms; /* 0: wait for the update point without limit */
    const char *project_dir;     /* sidecar: working directory at launch */
    const char *store_dir;       /* sidecar: NULL without a store */
    void (*after_tick)(zorn_host_t *host); /* optional: cell thread, after each loop tick */
    /* Managed wire 3 (zorn_transfer.h); NULL: the stream speaks wire 1 only. */
    struct zorn_transfer *transfers;
    bool wire3;                  /* the stream already negotiated wire 3 (--await-seed) */
    const char *initial_reply;   /* a reply line (without LF) sent before anything else, or NULL */
    const char *initial_input;   /* bytes already read from the stream past the last served line */
    size_t initial_input_len;
} zorn_rpc_config_t;

/* On the cell thread after zorn_host_create: starts the RPC thread after publishing
 * standalone discovery, or takes ownership of the managed stream (also on failure). */
zorn_rpc_t *zorn_rpc_start(zorn_host_t *host, const zorn_rpc_config_t *cfg, zorn_host_error_t *err);
/* Discovery paths are NULL for a managed stream. */
const char *zorn_rpc_socket(const zorn_rpc_t *rpc);
const char *zorn_rpc_sidecar(const zorn_rpc_t *rpc);
/* The cell-thread loop of DESIGN.md §7.2 until host exit, a signal or managed
 * peer loss, followed by finalization at an update point. Returns the exit status. */
int zorn_rpc_run(zorn_rpc_t *rpc);
/* Answers requests still queued with E_SHUTTING_DOWN, flushes replies (bounded),
 * stops the RPC thread, removes socket and sidecar and frees the server.
 * Call before zorn_host_destroy. */
void zorn_rpc_stop(zorn_rpc_t *rpc);

#endif
