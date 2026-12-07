#ifndef AGENTLANG_RPC_H
#define AGENTLANG_RPC_H

/* Control plane of agentlang-host (DESIGN.md §7.2, §8.1-8.2). Runtime-internal.
 *
 * Threads: the cell thread (a fixed-stack thread of al_host_run_cell_thread)
 * owns the host and runs al_rpc_run; the RPC thread owns the control streams
 * and, in standalone mode, the listener. The two meet in a mutex-protected FIFO queue:
 * the RPC thread parses a request line, the cell thread executes it at an
 * update point, the RPC thread writes the reply. ping and interrupt never
 * enter the queue.
 *
 * Wire limits: a request line may hold at most AL_RPC_MAX_REQUEST bytes, not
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
 * A managed stream may negotiate private wire 3 instead (agentlang_transfer.h);
 * its shared transfer verbs run on the RPC thread like ping. */

#include "agentlang_host.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#define AL_RPC_PATH_MAX 108 /* sizeof(sun_path): a socket path has at most 107 bytes */
#define AL_RPC_MAX_REQUEST (1024 * 1024)
#define AL_RPC_DEFAULT_TIMEOUT_MS 5000

/* ---- Discovery and paths (DESIGN.md §8.1) ---------------------------------- */

/* Only the same user may connect. */
bool al_rpc_peer_allowed(uid_t peer, uid_t self);
/* SO_PEERCRED of a connected Unix stream socket. */
bool al_rpc_peer_uid(int fd, uid_t *uid);
/* Before startup: require a connected Unix stream and set nonblocking and close-on-exec. */
bool al_rpc_prepare_control_fd(int fd, al_host_error_t *err);

/* explicit (--socket-dir), else $AGENTLANG_RUNTIME_DIR, else $XDG_RUNTIME_DIR/agentlang,
 * else /tmp/agentlang-<uid>. Errors are E_INIT_FAILED with details.reason. */
bool al_rpc_runtime_dir(const char *explicit_dir, char *out, size_t cap, al_host_error_t *err);
/* Creates dir with mode 0700 when missing (not its parents), then verifies with
 * lstat that it is a directory, not a symlink, owned by this user and closed to
 * group and others. */
bool al_rpc_prepare_dir(const char *dir, al_host_error_t *err);
/* <dir>/<cell>-<pid>.sock; refuses a path of AL_RPC_PATH_MAX bytes or more. */
bool al_rpc_socket_path(const char *dir, const char *cell, long pid, char out[AL_RPC_PATH_MAX],
                        al_host_error_t *err);
/* Creates the private generation directory <dir>/host-<pid>.d (0700). A stale
 * directory of a dead process with the same pid is emptied and reused. */
bool al_rpc_make_gen_dir(const char *dir, long pid, char *out, size_t cap, al_host_error_t *err);
/* Unlinks the regular files left in a generation directory, then the directory. */
void al_rpc_remove_gen_dir(const char *path);

/* ---- Signals ------------------------------------------------------------------ */

/* Call on the initial thread before any other thread exists: ignores SIGPIPE,
 * installs SIGINT/SIGTERM handlers that only record the signal, and blocks both
 * so that only the RPC thread receives them (inside ppoll). The first signal
 * requests an orderly shutdown at the next update point; a further one also
 * interrupts a running entry. */
bool al_rpc_signals_install(void);

/* ---- Server --------------------------------------------------------------------- */

typedef struct al_rpc al_rpc_t;

typedef struct al_rpc_config {
    const char *dir;             /* verified runtime directory, or NULL for a managed stream */
    int control_fd;              /* prepared inherited stream, used only when dir is NULL */
    uint32_t request_timeout_ms; /* 0: wait for the update point without limit */
    const char *project_dir;     /* sidecar: working directory at launch */
    const char *store_dir;       /* sidecar: NULL without a store */
    void (*after_tick)(al_host_t *host); /* optional: cell thread, after each loop tick */
    /* Managed wire 3 (agentlang_transfer.h); NULL: the stream speaks wire 1 only. */
    struct al_transfer *transfers;
    bool wire3;                  /* the stream already negotiated wire 3 (--await-seed) */
    const char *initial_reply;   /* a reply line (without LF) sent before anything else, or NULL */
    const char *initial_input;   /* bytes already read from the stream past the last served line */
    size_t initial_input_len;
} al_rpc_config_t;

/* On the cell thread after al_host_create: starts the RPC thread after publishing
 * standalone discovery, or takes ownership of the managed stream (also on failure). */
al_rpc_t *al_rpc_start(al_host_t *host, const al_rpc_config_t *cfg, al_host_error_t *err);
/* Discovery paths are NULL for a managed stream. */
const char *al_rpc_socket(const al_rpc_t *rpc);
const char *al_rpc_sidecar(const al_rpc_t *rpc);
/* The cell-thread loop of DESIGN.md §7.2 until host exit, a signal or managed
 * peer loss, followed by finalization at an update point. Returns the exit status. */
int al_rpc_run(al_rpc_t *rpc);
/* Answers requests still queued with E_SHUTTING_DOWN, flushes replies (bounded),
 * stops the RPC thread, removes socket and sidecar and frees the server.
 * Call before al_host_destroy. */
void al_rpc_stop(al_rpc_t *rpc);

#endif
