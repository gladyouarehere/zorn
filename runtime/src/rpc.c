#define _XOPEN_SOURCE 700
#define _GNU_SOURCE /* SO_PEERCRED, struct ucred and ppoll */
#include "zorn_rpc.h"
#include "zorn_resource.h"
#include "zorn_transfer.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define NS_PER_MS UINT64_C(1000000)
#define NS_PER_SEC UINT64_C(1000000000)
#define IN_MAX ((size_t)ZORN_RPC_MAX_REQUEST + 1) /* one maximal line plus its newline */
#define OUT_SOFT ((size_t)ZORN_RPC_MAX_REQUEST)   /* stop executing a client's lines while it lags */
/* Private v1 envelope allowance above the 16 MiB public managed frame. */
#define MANAGED_FRAME_MAX (((size_t)16 << 20) + 32)
#define FLUSH_NS (2 * NS_PER_SEC)               /* bound on flushing replies at shutdown */
#define ACCEPT_RETRY_NS (100 * NS_PER_MS)       /* accept paused after running out of descriptors */
#define DIR_MAX 4096

_Static_assert(sizeof(((struct sockaddr_un *)0)->sun_path) == ZORN_RPC_PATH_MAX,
               "ZORN_RPC_PATH_MAX must equal sizeof(sun_path)");

static uint64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * NS_PER_SEC + (uint64_t)t.tv_nsec;
}

static int64_t wall_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* ==== Discovery and paths (DESIGN.md §8.1) =================================== */

static bool env_error(zorn_host_error_t *err, const char *reason, const char *path, int errnum,
                      const char *message)
{
    if (errnum)
        zorn_host_error_set(err, "E_INIT_FAILED", "%s: %s", message, strerror(errnum));
    else
        zorn_host_error_set(err, "E_INIT_FAILED", "%s", message);
    zorn_host_error_str(err, "reason", reason);
    if (path) zorn_host_error_str(err, "path", path);
    return false;
}

bool zorn_rpc_peer_allowed(uid_t peer, uid_t self)
{
    return peer == self;
}

bool zorn_rpc_peer_uid(int fd, uid_t *uid)
{
    struct ucred cred;
    socklen_t len = sizeof(cred);
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) != 0 || len != sizeof(cred)) return false;
    *uid = cred.uid;
    return true;
}

static bool configure_fd(int fd)
{
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0 &&
           fcntl(fd, F_SETFD, FD_CLOEXEC) == 0;
}

bool zorn_rpc_prepare_control_fd(int fd, zorn_host_error_t *err)
{
    struct sockaddr_storage peer;
    socklen_t len = sizeof(peer);
    int type;
    socklen_t type_len = sizeof(type);
    if (fd == STDOUT_FILENO || fd == STDERR_FILENO ||
        getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &type_len) != 0 || type != SOCK_STREAM ||
        getpeername(fd, (struct sockaddr *)&peer, &len) != 0 || peer.ss_family != AF_UNIX)
        return env_error(err, "invalid_control_fd", NULL, 0,
                         "--control-fd must be a connected Unix stream separate from stdout and stderr");
    struct pollfd control = {.fd = fd, .events = POLLRDHUP};
    int n = poll(&control, 1, 0);
    if (n < 0 || (control.revents & (POLLRDHUP | POLLHUP | POLLERR | POLLNVAL)))
        return env_error(err, "invalid_control_fd", NULL, n < 0 ? errno : 0,
                         "the inherited control stream has no live supervisor");
    if (!configure_fd(fd))
        return env_error(err, "invalid_control_fd", NULL, errno, "cannot configure --control-fd");
    return true;
}

bool zorn_rpc_runtime_dir(const char *explicit_dir, char *out, size_t cap, zorn_host_error_t *err)
{
    const char *env;
    int n;
    if (explicit_dir && *explicit_dir)
        n = snprintf(out, cap, "%s", explicit_dir);
    else if ((env = getenv("ZORN_RUNTIME_DIR")) && *env)
        n = snprintf(out, cap, "%s", env);
    else if ((env = getenv("XDG_RUNTIME_DIR")) && *env)
        n = snprintf(out, cap, "%s/zorn", env);
    else
        n = snprintf(out, cap, "/tmp/zorn-%lu", (unsigned long)getuid());
    if (n < 0 || (size_t)n >= cap) return env_error(err, "path_too_long", NULL, 0, "the runtime directory path is too long");
    /* Clients need an absolute socket path. */
    if (out[0] != '/') {
        char cwd[DIR_MAX], rel[DIR_MAX];
        if (!getcwd(cwd, sizeof(cwd))) return env_error(err, "getcwd_failed", out, errno, "cannot resolve the runtime directory");
        snprintf(rel, sizeof(rel), "%s", out);
        n = snprintf(out, cap, "%s/%s", cwd, rel);
        if (n < 0 || (size_t)n >= cap) return env_error(err, "path_too_long", NULL, 0, "the runtime directory path is too long");
    }
    size_t len = strlen(out);
    while (len > 1 && out[len - 1] == '/') out[--len] = '\0';
    return true;
}

static bool private_dir(const char *dir, zorn_host_error_t *err, const char *what)
{
    struct stat st;
    char message[160];
    if (lstat(dir, &st) != 0) {
        snprintf(message, sizeof(message), "cannot inspect the %s", what);
        return env_error(err, "stat_failed", dir, errno, message);
    }
    if (S_ISLNK(st.st_mode)) {
        snprintf(message, sizeof(message), "the %s is a symbolic link", what);
        return env_error(err, "symlink", dir, 0, message);
    }
    if (!S_ISDIR(st.st_mode)) {
        snprintf(message, sizeof(message), "the %s is not a directory", what);
        return env_error(err, "not_directory", dir, 0, message);
    }
    if (st.st_uid != geteuid()) {
        snprintf(message, sizeof(message), "the %s is owned by another user", what);
        return env_error(err, "not_owner", dir, 0, message);
    }
    if (st.st_mode & 077) {
        snprintf(message, sizeof(message), "the %s must have mode 0700", what);
        zorn_host_error_u64(err, "mode", (uint64_t)(st.st_mode & 07777));
        return env_error(err, "permissions", dir, 0, message);
    }
    return true;
}

bool zorn_rpc_prepare_dir(const char *dir, zorn_host_error_t *err)
{
    if (mkdir(dir, 0700) != 0 && errno != EEXIST)
        return env_error(err, "mkdir_failed", dir, errno, "cannot create the runtime directory");
    return private_dir(dir, err, "runtime directory");
}

bool zorn_rpc_socket_path(const char *dir, const char *cell, long pid, char out[ZORN_RPC_PATH_MAX],
                        zorn_host_error_t *err)
{
    out[0] = '\0';
    if (!cell || !*cell || cell[0] == '.' || strchr(cell, '/'))
        return env_error(err, "bad_cell_name", NULL, 0, "the cell name cannot form a socket file name");
    int n = snprintf(NULL, 0, "%s/%s-%ld.sock", dir, cell, pid);
    if (n < 0 || n >= ZORN_RPC_PATH_MAX) {
        char path[DIR_MAX];
        snprintf(path, sizeof(path), "%s/%s-%ld.sock", dir, cell, pid);
        env_error(err, "socket_path_too_long", path, 0,
                  "the socket path must be shorter than 108 bytes (UNIX_PATH_MAX); use a shorter --socket-dir");
        zorn_host_error_u64(err, "bytes", n < 0 ? 0 : (uint64_t)n);
        zorn_host_error_u64(err, "max_bytes", ZORN_RPC_PATH_MAX - 1);
        return false;
    }
    snprintf(out, ZORN_RPC_PATH_MAX, "%s/%s-%ld.sock", dir, cell, pid);
    return true;
}

/* Unlinks the regular files of dir; returns false when anything else remains. */
static bool clear_dir(const char *path)
{
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return false;
    DIR *d = fdopendir(fd);
    if (!d) {
        close(fd);
        return false;
    }
    bool empty = true;
    for (struct dirent *e; (e = readdir(d));) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(fd, e->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0 || S_ISDIR(st.st_mode) ||
            unlinkat(fd, e->d_name, 0) != 0)
            empty = false;
    }
    closedir(d);
    return empty;
}

bool zorn_rpc_make_gen_dir(const char *dir, long pid, char *out, size_t cap, zorn_host_error_t *err)
{
    int n = snprintf(out, cap, "%s/host-%ld.d", dir, pid);
    if (n < 0 || (size_t)n >= cap) return env_error(err, "path_too_long", NULL, 0, "the generation directory path is too long");
    if (mkdir(out, 0700) == 0) return true;
    if (errno != EEXIST) return env_error(err, "mkdir_failed", out, errno, "cannot create the generation directory");
    /* Our pid: a leftover of a dead process. */
    if (!private_dir(out, err, "generation directory")) return false;
    if (!clear_dir(out)) return env_error(err, "gen_dir_not_empty", out, 0, "cannot empty a stale generation directory");
    return true;
}

void zorn_rpc_remove_gen_dir(const char *path)
{
    if (!path || !*path) return;
    (void)clear_dir(path);
    (void)rmdir(path);
}

/* ==== Signals ===================================================================== */

static volatile sig_atomic_t signal_count;
static bool signals_installed; /* set before the RPC thread starts */

static void on_signal(int signo)
{
    (void)signo;
    if (signal_count < 1000) signal_count = signal_count + 1; /* only records the signal */
}

bool zorn_rpc_signals_install(void)
{
    struct sigaction ignore = {.sa_handler = SIG_IGN};
    sigemptyset(&ignore.sa_mask);
    struct sigaction action = {.sa_handler = on_signal};
    sigemptyset(&action.sa_mask);
    sigaddset(&action.sa_mask, SIGINT);
    sigaddset(&action.sa_mask, SIGTERM);
    sigset_t block;
    sigemptyset(&block);
    sigaddset(&block, SIGINT);
    sigaddset(&block, SIGTERM);
    signals_installed = sigaction(SIGPIPE, &ignore, NULL) == 0 && sigaction(SIGINT, &action, NULL) == 0 &&
                        sigaction(SIGTERM, &action, NULL) == 0 && pthread_sigmask(SIG_BLOCK, &block, NULL) == 0;
    return signals_installed;
}

/* ==== Server state ================================================================= */

enum { REQ_QUEUED, REQ_RUNNING, REQ_DONE, REQ_CANCELLED };

typedef struct conn conn_t;

typedef struct req {
    struct req *qnext;    /* cell queue (mutex) */
    struct req *anext;    /* outstanding list (RPC thread) */
    conn_t *conn;         /* RPC thread; NULL once the client is gone */
    zorn_json_doc_t doc;
    uint64_t deadline_ns; /* RPC thread; 0: no timeout or already claimed */
    uint64_t timeout_ms;
    int state;            /* mutex */
    zorn_json_t reply;      /* complete before state becomes REQ_DONE */
    uint32_t wire;        /* envelope version: 1, or 3 on a negotiated managed stream */
    zorn_transfer_call_t call; /* wire 3: the transfer context of the host method */
} req_t;

struct conn {
    int fd;
    char *in;
    size_t in_len, in_cap;
    char *out;
    size_t out_len, out_off, out_cap;
    req_t *inflight; /* this client's request in the queue or running */
    bool eof, closing, dead;
    int wire;        /* managed streams: ZORN_WIRE_UNDECIDED, ZORN_WIRE_LEGACY or ZORN_WIRE_3 */
};

struct zorn_rpc {
    zorn_host_t *host;
    char sidecar[DIR_MAX], socket[ZORN_RPC_PATH_MAX];
    int listen_fd, wake[2], cell_wake[2];
    bool bound, sidecar_written, thread_started, sync_ready;
    bool managed;
    zorn_transfer_t *transfers; /* managed wire 3 support, or NULL */
    uint32_t timeout_ms;
    void (*after_tick)(zorn_host_t *host);
    pthread_t thread;

    pthread_mutex_t mu;
    pthread_cond_t cv;
    req_t *qhead, *qtail;  /* mu */
    size_t queued;         /* mu */
    bool shutting_down;    /* mu: no new requests enter the queue */
    unsigned stop_pending; /* mu: PENDING_SIGNAL and/or PENDING_DISCONNECT */
    bool stop_thread;      /* mu: the RPC thread flushes and exits */
    _Atomic unsigned pending; /* written under mu: mirror of qhead and stop_pending */
    _Atomic int status;

    /* RPC thread only */
    conn_t **conns;
    size_t nconns, conns_cap;
    req_t *outstanding;
    struct pollfd *pfds;
    size_t pfd_cap;
    sig_atomic_t seen_signals;
    uint64_t accept_retry_ns; /* nonzero: listen socket not polled until then (out of descriptors) */
};

/* The update point reads only this word (DESIGN.md §2, §7.2): one acquire load,
 * predicted not taken; the mutex is taken only when it is non-zero. Every change
 * of qhead or stop_pending republishes it under mu, so a zero read just before
 * a request arrives cannot lose a wake-up. */
enum { PENDING_REQUEST = 1u, PENDING_SIGNAL = 2u, PENDING_DISCONNECT = 4u };

static void publish_pending(zorn_rpc_t *s) /* mu held */
{
    unsigned p = (s->qhead ? PENDING_REQUEST : 0u) | s->stop_pending;
    atomic_store_explicit(&s->pending, p, memory_order_release);
}

static void wake_cell(zorn_rpc_t *s)
{
    char byte = 1;
    ssize_t n;
    do n = write(s->cell_wake[1], &byte, 1);
    while (n < 0 && errno == EINTR);
}

static void request_stop(zorn_rpc_t *s, unsigned reason)
{
    pthread_mutex_lock(&s->mu);
    s->stop_pending |= reason;
    publish_pending(s);
    pthread_cond_signal(&s->cv);
    wake_cell(s);
    pthread_mutex_unlock(&s->mu);
}

static void wake_rpc(zorn_rpc_t *s)
{
    char byte = 1;
    ssize_t n;
    do n = write(s->wake[1], &byte, 1);
    while (n < 0 && errno == EINTR); /* EAGAIN: a wake-up is already pending */
}

static const char *status_name(int status)
{
    return status == ZORN_HOST_PAUSED ? "paused" : status == ZORN_HOST_PARKED ? "parked" : "running";
}

static uint64_t step_running_ms(const zorn_rpc_t *s)
{
    uint64_t started = zorn_host_step_started_ns(s->host), now = now_ns();
    return started && now > started ? (now - started) / NS_PER_MS : 0;
}

/* ==== Replies built outside the host ============================================== */

static bool write_id(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    int64_t i;
    uint64_t u;
    size_t len;
    const char *str;
    if (id && (str = zorn_json_get_string(doc, id, &len))) return zorn_json_string_n(j, str, len);
    if (id && zorn_json_get_i64(id, &i)) return zorn_json_i64(j, i);
    if (id && zorn_json_get_u64(id, &u)) return zorn_json_u64(j, u);
    return zorn_json_null(j);
}

static bool envelope_v(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id, bool ok)
{
    return zorn_json_object_begin(j) && zorn_json_key(j, "v") && zorn_json_u64(j, v) && zorn_json_key(j, "id") &&
           write_id(j, doc, id) && zorn_json_key(j, "ok") && zorn_json_bool(j, ok);
}

static bool envelope(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id, bool ok)
{
    return envelope_v(j, 1, doc, id, ok);
}

/* Opens {"v","id","ok":false,"error":{"code","message","details":{ for the caller's details. */
static bool error_begin_v(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                          const char *code, const char *message)
{
    zorn_json_destroy(j);
    return envelope_v(j, v, doc, id, false) && zorn_json_key(j, "error") && zorn_json_object_begin(j) &&
           zorn_json_key(j, "code") && zorn_json_string(j, code) && zorn_json_key(j, "message") &&
           zorn_json_string(j, message) && zorn_json_key(j, "details") && zorn_json_object_begin(j);
}

static bool error_begin(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                        const char *code, const char *message)
{
    return error_begin_v(j, 1, doc, id, code, message);
}

static bool error_end(zorn_json_t *j)
{
    return zorn_json_object_end(j) && zorn_json_object_end(j) && zorn_json_object_end(j);
}

static bool kv_u64(zorn_json_t *j, const char *k, uint64_t v)
{
    return zorn_json_key(j, k) && zorn_json_u64(j, v);
}

static void simple_error_v(zorn_json_t *j, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                           const char *code, const char *message)
{
    (void)(error_begin_v(j, v, doc, id, code, message) && error_end(j));
}

static void simple_error(zorn_json_t *j, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                         const char *code, const char *message)
{
    simple_error_v(j, 1, doc, id, code, message);
}

static const zorn_json_value_t *req_id(const req_t *r)
{
    return zorn_json_get(&r->doc, zorn_json_root(&r->doc), "id");
}

/* ==== Connections (RPC thread) ===================================================== */

static bool out_append(conn_t *c, const char *data, size_t len)
{
    if (c->dead) return true;
    if (!data) return false;
    if (c->out_off == c->out_len) c->out_off = c->out_len = 0;
    size_t need = c->out_len + len + 1;
    if (need > c->out_cap) {
        size_t cap = c->out_cap ? c->out_cap : 4096;
        while (cap < need) cap *= 2;
        char *p = realloc(c->out, cap);
        if (!p) {
            c->dead = true; /* cannot answer: drop the client rather than the host */
            return false;
        }
        c->out = p;
        c->out_cap = cap;
    }
    memcpy(c->out + c->out_len, data, len);
    c->out[c->out_len + len] = '\n';
    c->out_len = need;
    return true;
}

static void send_json(conn_t *c, zorn_json_t *j)
{
    if (zorn_json_data(j)) {
        out_append(c, zorn_json_data(j), zorn_json_size(j));
    } else {
        static const char oom[] = "{\"v\":1,\"id\":null,\"ok\":false,\"error\":{\"code\":\"E_OOM\","
                                  "\"message\":\"cannot build the reply\",\"details\":{}}}";
        out_append(c, oom, sizeof(oom) - 1);
    }
    zorn_json_destroy(j);
}

static void conn_flush(conn_t *c)
{
    while (!c->dead && c->out_off < c->out_len) {
        ssize_t n = send(c->fd, c->out + c->out_off, c->out_len - c->out_off, MSG_NOSIGNAL);
        if (n > 0) {
            c->out_off += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            break;
        } else {
            c->dead = true; /* EPIPE, ECONNRESET: the reply is discarded */
        }
    }
    if (c->out_off == c->out_len) c->out_off = c->out_len = 0;
}

static void conn_read(conn_t *c)
{
    while (!c->dead && !c->eof && !c->closing && c->in_len < IN_MAX) {
        if (c->in_len == c->in_cap) {
            size_t cap = c->in_cap ? 2 * c->in_cap : 4096;
            if (cap > IN_MAX) cap = IN_MAX;
            char *p = realloc(c->in, cap);
            if (!p) {
                c->dead = true;
                return;
            }
            c->in = p;
            c->in_cap = cap;
        }
        ssize_t n = recv(c->fd, c->in + c->in_len, c->in_cap - c->in_len, 0);
        if (n > 0) c->in_len += (size_t)n;
        else if (n == 0) c->eof = true;
        else if (errno == EINTR) continue;
        else if (errno == EAGAIN || errno == EWOULDBLOCK) break;
        else c->dead = true;
    }
}

static void free_req(req_t *r)
{
    zorn_transfer_pin_finish(&r->call, NULL, NULL, false, NULL); /* an undelivered pin */
    zorn_json_doc_destroy(&r->doc);
    zorn_json_destroy(&r->reply);
    free(r);
}

static void conn_free(conn_t *c)
{
    if (c->inflight) c->inflight->conn = NULL; /* orphaned: its reply is discarded */
    close(c->fd);
    free(c->in);
    free(c->out);
    free(c);
}

static void reply_ping(zorn_rpc_t *s, conn_t *c, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    pthread_mutex_lock(&s->mu);
    size_t queued = s->queued;
    pthread_mutex_unlock(&s->mu);
    zorn_json_t j = {0};
    (void)(envelope_v(&j, v, doc, id, true) && zorn_json_key(&j, "result") && zorn_json_object_begin(&j) &&
           kv_u64(&j, "pid", (uint64_t)getpid()) && zorn_json_key(&j, "cell_name") &&
           zorn_json_string(&j, zorn_host_cell_name(s->host)) && zorn_json_key(&j, "status") &&
           zorn_json_string(&j, status_name(atomic_load(&s->status))) &&
           kv_u64(&j, "step_running_ms", step_running_ms(s)) && kv_u64(&j, "queued", queued) &&
           zorn_json_object_end(&j) && zorn_json_object_end(&j));
    send_json(c, &j);
}

static void reply_interrupt(zorn_rpc_t *s, conn_t *c, const zorn_json_doc_t *doc, const zorn_json_value_t *id)
{
    bool hit = zorn_guard_request(zorn_host_guard(s->host), ZORN_POLL_INTERRUPT);
    zorn_json_t j = {0};
    (void)(envelope(&j, doc, id, true) && zorn_json_key(&j, "result") && zorn_json_object_begin(&j) &&
           zorn_json_key(&j, "interrupted") && zorn_json_bool(&j, hit) && zorn_json_object_end(&j) &&
           zorn_json_object_end(&j));
    send_json(c, &j);
}

static bool blank(const char *line, size_t len)
{
    for (size_t i = 0; i < len; i++)
        if (line[i] != ' ' && line[i] != '\t' && line[i] != '\r') return false;
    return true;
}

static void bad_request(conn_t *c, const zorn_json_doc_t *doc, const zorn_json_value_t *id, const char *message)
{
    zorn_json_t j = {0};
    simple_error(&j, doc, id, "E_BAD_REQUEST", message);
    send_json(c, &j);
}

/* Takes ownership of doc. */
static void enqueue(zorn_rpc_t *s, conn_t *c, zorn_json_doc_t doc, uint32_t wire, uint64_t timeout_ms)
{
    req_t *r = calloc(1, sizeof(*r));
    if (!r) {
        zorn_json_t j = {0};
        simple_error_v(&j, wire, &doc, zorn_json_get(&doc, zorn_json_root(&doc), "id"), "E_OOM", "cannot queue the request");
        send_json(c, &j);
        zorn_json_doc_destroy(&doc);
        return;
    }
    if (timeout_ms > UINT32_MAX) timeout_ms = UINT32_MAX;
    r->doc = doc;
    r->conn = c;
    r->wire = wire;
    r->call = (zorn_transfer_call_t){.table = s->transfers, .scope = ZORN_TRANSFER_SCOPE_CONTROL};
    r->timeout_ms = timeout_ms;
    r->deadline_ns = timeout_ms ? now_ns() + timeout_ms * NS_PER_MS : 0;
    pthread_mutex_lock(&s->mu);
    bool closed = s->shutting_down;
    if (!closed) {
        r->state = REQ_QUEUED;
        if (s->qtail) s->qtail->qnext = r;
        else s->qhead = r;
        s->qtail = r;
        s->queued++;
        const char *trace = s->managed ? getenv("ZORN_PHASE_TRACE") : NULL;
        const char *method = trace && strcmp(trace, "1") == 0
            ? zorn_json_get_string(&doc, zorn_json_get(&doc, zorn_json_root(&doc), "method"), NULL) : NULL;
        if (method && strcmp(method, "patch") == 0)
            fprintf(stderr, "ZORN_PHASE {\"phase\":\"patch_queue_entry\",\"time_ns\":%llu}\n",
                    (unsigned long long)now_ns());
        publish_pending(s);
        pthread_cond_signal(&s->cv);
        wake_cell(s);
    }
    pthread_mutex_unlock(&s->mu);
    if (closed) {
        zorn_json_t j = {0};
        simple_error_v(&j, wire, &r->doc, req_id(r), "E_SHUTTING_DOWN", "the host is shutting down");
        send_json(c, &j);
        free_req(r);
        return;
    }
    c->inflight = r;
    r->anext = s->outstanding;
    s->outstanding = r;
}

/* A validated wire 3 frame (zorn_transfer.h): transfer verbs and ping run here,
 * the host forms and the wire 3 host methods at the update point. */
static void handle_wire3(zorn_rpc_t *s, conn_t *c, zorn_json_doc_t doc, const zorn_frame_info_t *info)
{
    static const char *const queued[] = {"inspect", "state", "checkpoint", "resume", "shutdown",
                                         "source_open", "patch"};
    const char *method = info->method;
    zorn_json_t j = {0};
    if (strcmp(method, "ping") == 0) {
        reply_ping(s, c, 3, &doc, info->id);
        zorn_json_doc_destroy(&doc);
        return;
    }
    if (zorn_transfer_verb(s->transfers, ZORN_TRANSFER_SCOPE_CONTROL, &doc, zorn_json_root(&doc), method, &j)) {
        send_json(c, &j);
        zorn_json_doc_destroy(&doc);
        return;
    }
    for (size_t i = 0; i < sizeof(queued) / sizeof(queued[0]); i++) {
        if (strcmp(queued[i], method) == 0) {
            enqueue(s, c, doc, 3, info->has_timeout ? info->timeout_ms : s->timeout_ms);
            return;
        }
    }
    (void)(error_begin_v(&j, 3, &doc, info->id, "E_UNKNOWN_METHOD", "unknown method on wire 3") &&
           zorn_json_key(&j, "method") && zorn_json_string(&j, method) && error_end(&j));
    send_json(c, &j);
    zorn_json_doc_destroy(&doc);
}

static void handle_line(zorn_rpc_t *s, conn_t *c, const char *line, size_t len)
{
    if (blank(line, len)) return;
    zorn_json_doc_t doc = {0};
    zorn_json_error_t perr = {0};
    if (!zorn_json_parse(&doc, line, len, &perr)) {
        zorn_json_t j = {0};
        (void)(error_begin_v(&j, c->wire == ZORN_WIRE_3 ? 3 : 1, NULL, NULL, "E_BAD_REQUEST",
                             "the request is not valid JSON") &&
               kv_u64(&j, "offset", perr.offset) && zorn_json_key(&j, "reason") &&
               zorn_json_string(&j, perr.message ? perr.message : "invalid JSON") && error_end(&j));
        send_json(c, &j);
        return;
    }
    if (s->managed && s->transfers) {
        zorn_json_t j = {0};
        zorn_frame_info_t info;
        switch (zorn_wire_frame(&c->wire, true, line, len, &doc, &j, &info)) {
        case ZORN_FRAME_LEGACY:
            break;
        case ZORN_FRAME_CLOSE:
            c->closing = true; /* nothing after this line is served */
            /* fall through */
        case ZORN_FRAME_REPLY:
            send_json(c, &j);
            zorn_json_doc_destroy(&doc);
            return;
        case ZORN_FRAME_WIRE3:
            handle_wire3(s, c, doc, &info);
            return;
        }
    }
    const zorn_json_value_t *root = zorn_json_root(&doc);
    if (zorn_json_kind(root) != ZORN_JSON_OBJECT) {
        bad_request(c, &doc, NULL, "a request is a JSON object {\"v\":1,\"id\",\"method\",\"params\":{...}}");
        zorn_json_doc_destroy(&doc);
        return;
    }
    for (const zorn_json_value_t *a = zorn_json_first(root); a; a = zorn_json_next(root, a)) {
        size_t an;
        const char *ak = zorn_json_get_key(&doc, a, &an);
        for (const zorn_json_value_t *b = zorn_json_next(root, a); b; b = zorn_json_next(root, b)) {
            size_t bn;
            const char *bk = zorn_json_get_key(&doc, b, &bn);
            if (an == bn && !memcmp(ak, bk, an)) {
                bad_request(c, &doc, NULL, "request fields must be unique");
                zorn_json_doc_destroy(&doc);
                return;
            }
        }
    }
    const zorn_json_value_t *id = zorn_json_get(&doc, root, "id");
    const zorn_json_value_t *v = zorn_json_get(&doc, root, "v");
    const zorn_json_value_t *params = zorn_json_get(&doc, root, "params");
    const zorn_json_value_t *timeout = zorn_json_get(&doc, root, "timeout_ms");
    size_t method_len = 0;
    const char *method = zorn_json_get_string(&doc, zorn_json_get(&doc, root, "method"), &method_len);
    uint64_t version = 1, timeout_ms = s->timeout_ms;
    const char *problem = NULL;
    if (!method) problem = "the request has no \"method\" string";
    else if (memchr(method, '\0', method_len)) problem = "\"method\" must not contain NUL";
    else if (v && (!zorn_json_get_u64(v, &version) || version != 1)) problem = "\"v\" must be 1";
    else if (params && zorn_json_kind(params) != ZORN_JSON_OBJECT && zorn_json_kind(params) != ZORN_JSON_NULL)
        problem = "\"params\" must be an object";
    else if (timeout && zorn_json_kind(timeout) != ZORN_JSON_NULL && !zorn_json_get_u64(timeout, &timeout_ms))
        problem = "\"timeout_ms\" must be a non-negative integer";
    if (problem) {
        bad_request(c, &doc, id, problem);
        zorn_json_doc_destroy(&doc);
        return;
    }
    if (strcmp(method, "ping") == 0 || strcmp(method, "interrupt") == 0) {
        if (method[0] == 'p') reply_ping(s, c, 1, &doc, id);
        else reply_interrupt(s, c, &doc, id);
        zorn_json_doc_destroy(&doc);
        return;
    }
    enqueue(s, c, doc, 1, timeout_ms);
}

static void oversized(conn_t *c)
{
    zorn_json_t j = {0};
    (void)(error_begin_v(&j, c->wire == ZORN_WIRE_3 ? 3 : 1, NULL, NULL, "E_BAD_REQUEST",
                       "the request line exceeds 1 MiB (1048576 bytes without its newline); "
                       "the connection is closed") &&
           kv_u64(&j, "limit_bytes", ZORN_RPC_MAX_REQUEST) && error_end(&j));
    send_json(c, &j);
    c->closing = true;
    c->in_len = 0;
}

static void process_lines(zorn_rpc_t *s, conn_t *c)
{
    while (!c->dead && !c->closing && !c->inflight && c->out_len - c->out_off < OUT_SOFT) {
        size_t scan = c->in_len < IN_MAX ? c->in_len : IN_MAX;
        const char *nl = scan ? memchr(c->in, '\n', scan) : NULL;
        size_t len, consume;
        if (nl) {
            len = (size_t)(nl - c->in);
            consume = len + 1;
        } else if (c->in_len > ZORN_RPC_MAX_REQUEST) {
            oversized(c);
            return;
        } else if (c->eof && c->in_len) {
            len = consume = c->in_len; /* an unterminated last line before end of stream */
        } else {
            return;
        }
        handle_line(s, c, c->in, len);
        memmove(c->in, c->in + consume, c->in_len - consume);
        c->in_len -= consume;
    }
}

/* ==== Queue outcomes (RPC thread) ================================================== */

static void deliver_done(zorn_rpc_t *s)
{
    req_t *done = NULL;
    pthread_mutex_lock(&s->mu);
    for (req_t **pp = &s->outstanding; *pp;) {
        req_t *r = *pp;
        if (r->state == REQ_DONE) {
            *pp = r->anext;
            r->anext = done;
            done = r;
        } else {
            pp = &r->anext;
        }
    }
    pthread_mutex_unlock(&s->mu);
    while (done) {
        req_t *r = done;
        done = r->anext;
        if (r->call.pin) zorn_transfer_pin_finish(&r->call, &r->doc, req_id(r), r->conn != NULL, &r->reply);
        if (r->conn) {
            r->conn->inflight = NULL;
            send_json(r->conn, &r->reply);
        }
        free_req(r);
    }
}

/* Timeout and execution compete for a queued request (DESIGN.md §8.2, A27): the
 * side that takes it under the mutex owns it. A cancelled request never runs. */
static void expire_timeouts(zorn_rpc_t *s)
{
    uint64_t now = now_ns();
    for (req_t **pp = &s->outstanding; *pp;) {
        req_t *r = *pp;
        if (!r->deadline_ns || now < r->deadline_ns) {
            pp = &r->anext;
            continue;
        }
        bool cancelled = false;
        pthread_mutex_lock(&s->mu);
        if (r->state == REQ_QUEUED) {
            req_t **q = &s->qhead, *prev = NULL;
            while (*q != r) {
                prev = *q;
                q = &(*q)->qnext;
            }
            *q = r->qnext;
            if (s->qtail == r) s->qtail = prev;
            s->queued--;
            publish_pending(s);
            r->state = REQ_CANCELLED;
            cancelled = true;
        }
        pthread_mutex_unlock(&s->mu);
        r->deadline_ns = 0; /* claimed by the cell thread: the reply reports the outcome */
        if (!cancelled) {
            pp = &r->anext;
            continue;
        }
        *pp = r->anext;
        if (r->conn) {
            zorn_json_t j = {0};
            char message[160];
            snprintf(message, sizeof(message),
                     "the cell did not reach an update point within %llu ms; the request made no change "
                     "(use interrupt)", (unsigned long long)r->timeout_ms);
            (void)(error_begin_v(&j, r->wire, &r->doc, req_id(r), "E_CELL_BUSY", message) &&
                   kv_u64(&j, "step_running_ms", step_running_ms(s)) &&
                   kv_u64(&j, "timeout_ms", r->timeout_ms) && error_end(&j));
            r->conn->inflight = NULL;
            send_json(r->conn, &j);
        }
        free_req(r);
    }
}

static uint64_t next_deadline(const zorn_rpc_t *s)
{
    uint64_t next = 0;
    for (const req_t *r = s->outstanding; r; r = r->anext)
        if (r->deadline_ns && (!next || r->deadline_ns < next)) next = r->deadline_ns;
    return next;
}

/* Takes ownership of fd, including on allocation failure. */
static bool add_conn(zorn_rpc_t *s, int fd)
{
    if (s->nconns == s->conns_cap) {
        size_t cap = s->conns_cap ? 2 * s->conns_cap : 8;
        conn_t **p = realloc(s->conns, cap * sizeof(*p));
        if (!p) {
            close(fd);
            return false;
        }
        s->conns = p;
        s->conns_cap = cap;
    }
    conn_t *c = calloc(1, sizeof(*c));
    if (!c) {
        close(fd);
        return false;
    }
    c->fd = fd;
    s->conns[s->nconns++] = c;
    return true;
}

static void accept_clients(zorn_rpc_t *s)
{
    for (;;) {
        int fd = accept(s->listen_fd, NULL, NULL);
        if (fd < 0) {
            if (errno == EINTR || errno == ECONNABORTED) continue;
            /* Out of descriptors or memory: the pending connection keeps the listen socket
             * readable, so stop polling it for a while instead of spinning. */
            if (errno == EMFILE || errno == ENFILE || errno == ENOBUFS || errno == ENOMEM)
                s->accept_retry_ns = now_ns() + ACCEPT_RETRY_NS;
            return;
        }
        uid_t uid;
        if (!zorn_rpc_peer_uid(fd, &uid) || !zorn_rpc_peer_allowed(uid, geteuid()) || !configure_fd(fd)) {
            close(fd); /* another user, or unusable */
            continue;
        }
        (void)add_conn(s, fd);
    }
}

/* Takes SIGINT and SIGTERM that are still pending. ppoll gives ready descriptors
 * precedence over a pending signal and returns without delivering it, and a second
 * signal of the same kind merges with a pending one: a second SIGTERM sent after
 * the host answered a request would be lost. Collecting pending signals after the
 * descriptors are read means that a reply to a request sent after a signal implies
 * that the signal was counted. Only this thread ever unblocks the two signals, so
 * the handler and this function never write signal_count concurrently. */
static void collect_signals(void)
{
    if (!signals_installed) return; /* an embedder's signals are not ours to take */
    sigset_t set;
    sigemptyset(&set);
    sigaddset(&set, SIGINT);
    sigaddset(&set, SIGTERM);
    const struct timespec zero = {0, 0};
    while (sigtimedwait(&set, NULL, &zero) > 0)
        if (signal_count < 1000) signal_count = signal_count + 1;
}

static void handle_signals(zorn_rpc_t *s)
{
    collect_signals();
    sig_atomic_t seen = signal_count;
    if (seen == s->seen_signals) return;
    request_stop(s, PENDING_SIGNAL);
    if (seen >= 2) (void)zorn_guard_request(zorn_host_guard(s->host), ZORN_POLL_INTERRUPT);
    s->seen_signals = seen;
}

static bool reserve_pfds(zorn_rpc_t *s, size_t n)
{
    if (n <= s->pfd_cap) return true;
    size_t cap = s->pfd_cap ? s->pfd_cap : 16;
    while (cap < n) cap *= 2;
    struct pollfd *p = realloc(s->pfds, cap * sizeof(*p));
    if (!p) return false;
    s->pfds = p;
    s->pfd_cap = cap;
    return true;
}

static void *rpc_main(void *arg)
{
    zorn_rpc_t *s = arg;
    sigset_t mask;
    pthread_sigmask(SIG_SETMASK, NULL, &mask);
    sigdelset(&mask, SIGINT);
    sigdelset(&mask, SIGTERM);
    uint64_t flush_until = 0;
    for (;;) {
        pthread_mutex_lock(&s->mu);
        bool stop = s->stop_thread;
        pthread_mutex_unlock(&s->mu);
        if (stop) {
            deliver_done(s);
            for (size_t i = 0; i < s->nconns; i++) conn_flush(s->conns[i]);
            bool pending = false;
            for (size_t i = 0; i < s->nconns; i++)
                pending |= !s->conns[i]->dead && s->conns[i]->out_len > s->conns[i]->out_off;
            if (!flush_until) flush_until = now_ns() + FLUSH_NS;
            if (!pending || now_ns() >= flush_until) break;
        }

        size_t count = 2 + s->nconns;
        struct pollfd fallback[3]; /* always room for the managed peer */
        struct pollfd *pfds = fallback;
        if (count > 3) {
            if (reserve_pfds(s, count)) pfds = s->pfds;
            else count = 2; /* serve the wake-up pipe until memory returns */
        }
        pfds[0] = (struct pollfd){.fd = s->wake[0], .events = POLLIN};
        if (s->accept_retry_ns && now_ns() >= s->accept_retry_ns) s->accept_retry_ns = 0;
        pfds[1] = (struct pollfd){.fd = stop || s->accept_retry_ns ? -1 : s->listen_fd, .events = POLLIN};
        for (size_t i = 0; i + 2 < count; i++) {
            conn_t *c = s->conns[i];
            short events = 0;
            if (!stop && !c->eof && !c->dead && !c->closing && c->in_len < IN_MAX) events |= POLLIN;
            if (!stop && s->managed) events |= POLLRDHUP;
            if (c->out_len > c->out_off) events |= POLLOUT;
            pfds[2 + i] = (struct pollfd){.fd = c->fd, .events = events};
        }
        uint64_t wake_at = stop ? flush_until : next_deadline(s);
        uint64_t expiry = stop ? 0 : zorn_transfer_next_expiry(s->transfers);
        if (expiry && (!wake_at || expiry < wake_at)) wake_at = expiry;
        if (!stop && s->accept_retry_ns && (!wake_at || s->accept_retry_ns < wake_at)) wake_at = s->accept_retry_ns;
        struct timespec ts, *tsp = NULL;
        if (wake_at) {
            uint64_t now = now_ns(), wait = wake_at > now ? wake_at - now : 0;
            ts = (struct timespec){.tv_sec = (time_t)(wait / NS_PER_SEC), .tv_nsec = (long)(wait % NS_PER_SEC)};
            tsp = &ts;
        }
        int n = ppoll(pfds, (nfds_t)count, tsp, &mask);
        if (n < 0 && errno != EINTR) {
            struct timespec pause = {0, 1000000}; /* unexpected: do not spin */
            nanosleep(&pause, NULL);
        }
        handle_signals(s);
        if (!stop) zorn_transfer_sweep(s->transfers); /* idle transfers expire and lose their files */
        if (n > 0 && (pfds[0].revents & POLLIN)) {
            char buf[64];
            while (read(s->wake[0], buf, sizeof(buf)) > 0) {}
        }
        if (stop) continue;
        if (n > 0 && (pfds[1].revents & POLLIN)) accept_clients(s);
        for (size_t i = 0; i < s->nconns; i++) {
            conn_t *c = s->conns[i];
            /* Watch EOF even when a request is running and its input buffer is full. */
            if (s->managed && n > 0 && (pfds[2 + i].revents & (POLLRDHUP | POLLHUP | POLLERR | POLLNVAL)))
                c->dead = true;
            else
                conn_read(c);
            if (s->managed && c->eof) c->dead = true;
        }
        handle_signals(s); /* before answering anything just read: see collect_signals */
        deliver_done(s);
        expire_timeouts(s);
        size_t keep = 0;
        for (size_t i = 0; i < s->nconns; i++) {
            conn_t *c = s->conns[i];
            process_lines(s, c);
            conn_flush(c);
            bool idle = c->out_off == c->out_len;
            if (c->dead || (c->closing && idle) || (c->eof && !c->inflight && !c->in_len && idle)) {
                if (s->managed) request_stop(s, PENDING_DISCONNECT);
                if (c->closing && !c->dead) shutdown(c->fd, SHUT_RDWR);
                conn_free(c);
                s->accept_retry_ns = 0; /* a descriptor was freed: accept again */
            } else {
                s->conns[keep++] = c;
            }
        }
        s->nconns = keep;
    }
    for (size_t i = 0; i < s->nconns; i++) conn_free(s->conns[i]);
    s->nconns = 0;
    while (s->outstanding) {
        req_t *r = s->outstanding;
        s->outstanding = r->anext;
        free_req(r);
    }
    return NULL;
}

/* ==== Life cycle ==================================================================== */

static bool write_sidecar(zorn_rpc_t *s, const zorn_rpc_config_t *cfg, zorn_host_error_t *err)
{
    zorn_json_t j = {0};
    bool ok = zorn_json_object_begin(&j) && kv_u64(&j, "pid", (uint64_t)getpid()) &&
              zorn_json_key(&j, "cell_name") && zorn_json_string(&j, zorn_host_cell_name(s->host)) &&
              zorn_json_key(&j, "socket") && zorn_json_string(&j, s->socket) &&
              zorn_json_key(&j, "started_at") && zorn_json_i64(&j, wall_ms()) &&
              zorn_json_key(&j, "project_dir") &&
              (cfg->project_dir ? zorn_json_string(&j, cfg->project_dir) : zorn_json_null(&j)) &&
              zorn_json_key(&j, "store_dir") &&
              (cfg->store_dir ? zorn_json_string(&j, cfg->store_dir) : zorn_json_null(&j)) &&
              zorn_json_object_end(&j);
    if (!ok || !zorn_json_data(&j)) {
        zorn_json_destroy(&j);
        zorn_host_error_set(err, "E_OOM", "cannot build the sidecar");
        return false;
    }
    char tmp[DIR_MAX + 8]; /* <sidecar>.tmp: never matches the *.json of discovery */
    int n = snprintf(tmp, sizeof(tmp), "%s.tmp", s->sidecar);
    if (n < 0 || (size_t)n >= sizeof(tmp)) {
        zorn_json_destroy(&j);
        return env_error(err, "path_too_long", s->sidecar, 0, "the sidecar path is too long");
    }
    (void)unlink(tmp);
    int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    int e = fd < 0 ? errno : 0;
    const char *data = zorn_json_data(&j);
    size_t len = zorn_json_size(&j), done = 0;
    while (!e && done <= len) {
        ssize_t n = done < len ? write(fd, data + done, len - done) : write(fd, "\n", 1);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) e = n < 0 ? errno : EIO;
        else done += (size_t)n;
    }
    zorn_json_destroy(&j);
    if (!e && fsync(fd) != 0) e = errno;
    if (fd >= 0 && close(fd) != 0 && !e) e = errno;
    if (!e && rename(tmp, s->sidecar) != 0) e = errno;
    if (e) {
        (void)unlink(tmp);
        return env_error(err, "sidecar_failed", s->sidecar, e, "cannot write the sidecar");
    }
    s->sidecar_written = true;
    return true;
}

static bool open_socket(zorn_rpc_t *s, zorn_host_error_t *err)
{
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    memcpy(addr.sun_path, s->socket, strlen(s->socket) + 1);
    s->listen_fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (s->listen_fd < 0) return env_error(err, "socket_failed", s->socket, errno, "cannot create the socket");
    if (!configure_fd(s->listen_fd))
        return env_error(err, "socket_failed", s->socket, errno, "cannot configure the socket");
    /* Our pid: a socket file here is a leftover of a dead process. */
    struct stat st;
    if (lstat(s->socket, &st) == 0) {
        if (!S_ISSOCK(st.st_mode)) return env_error(err, "socket_path_taken", s->socket, 0, "the socket path is taken by another file");
        (void)unlink(s->socket);
    }
    mode_t old = umask(077); /* the file is never accessible to others, even briefly */
    int rc = bind(s->listen_fd, (const struct sockaddr *)&addr, (socklen_t)sizeof(addr));
    int e = errno;
    umask(old);
    if (rc != 0) return env_error(err, "bind_failed", s->socket, e, "cannot bind the socket");
    s->bound = true;
    if (chmod(s->socket, 0600) != 0) return env_error(err, "chmod_failed", s->socket, errno, "cannot set the socket mode");
    if (listen(s->listen_fd, 64) != 0) return env_error(err, "listen_failed", s->socket, errno, "cannot listen on the socket");
    return true;
}

static void release(zorn_rpc_t *s)
{
    for (size_t i = 0; i < s->nconns; i++) conn_free(s->conns[i]);
    if (s->listen_fd >= 0) close(s->listen_fd);
    if (s->bound) (void)unlink(s->socket);
    if (s->sidecar_written) (void)unlink(s->sidecar);
    for (int i = 0; i < 2; i++)
        if (s->wake[i] >= 0) close(s->wake[i]);
    for (int i = 0; i < 2; i++)
        if (s->cell_wake[i] >= 0) close(s->cell_wake[i]);
    if (s->sync_ready) {
        pthread_cond_destroy(&s->cv);
        pthread_mutex_destroy(&s->mu);
    }
    free(s->conns);
    free(s->pfds);
    free(s);
}

zorn_rpc_t *zorn_rpc_start(zorn_host_t *host, const zorn_rpc_config_t *cfg, zorn_host_error_t *err)
{
    zorn_rpc_t *s = calloc(1, sizeof(*s));
    if (!s) {
        if (!cfg->dir) close(cfg->control_fd);
        zorn_host_error_set(err, "E_OOM", "cannot allocate the server");
        return NULL;
    }
    s->host = host;
    s->managed = cfg->dir == NULL;
    s->transfers = s->managed ? cfg->transfers : NULL;
    s->listen_fd = s->wake[0] = s->wake[1] = s->cell_wake[0] = s->cell_wake[1] = -1;
    s->timeout_ms = cfg->request_timeout_ms;
    s->after_tick = cfg->after_tick;
    atomic_init(&s->status, zorn_host_status(host));
    atomic_init(&s->pending, 0u);
    if (s->managed) {
        if (!add_conn(s, cfg->control_fd)) {
            zorn_host_error_set(err, "E_OOM", "cannot allocate the control connection");
            goto fail;
        }
        conn_t *c = s->conns[0];
        if (s->transfers && cfg->wire3) c->wire = ZORN_WIRE_3;
        if (cfg->initial_input_len) {
            if (cfg->initial_input_len > IN_MAX || !(c->in = malloc(IN_MAX))) {
                zorn_host_error_set(err, "E_OOM", "cannot keep the control stream input");
                goto fail;
            }
            memcpy(c->in, cfg->initial_input, cfg->initial_input_len);
            c->in_len = cfg->initial_input_len;
            c->in_cap = IN_MAX;
        }
        if (cfg->initial_reply) {
            /* Answered before the ready line: a fresh stream has room for one short line. */
            out_append(c, cfg->initial_reply, strlen(cfg->initial_reply));
            conn_flush(c);
        }
    } else {
        const char *cell = zorn_host_cell_name(host);
        long pid = (long)getpid();
        int n = snprintf(s->sidecar, sizeof(s->sidecar), "%s/%s-%ld.json", cfg->dir, cell, pid);
        if (n < 0 || (size_t)n >= sizeof(s->sidecar)) {
            env_error(err, "path_too_long", cfg->dir, 0, "the sidecar path is too long");
            goto fail;
        }
        if (!zorn_rpc_socket_path(cfg->dir, cell, pid, s->socket, err)) goto fail;
    }

    pthread_condattr_t attr;
    bool sync = pthread_condattr_init(&attr) == 0;
    if (sync) {
        sync = pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0 && pthread_cond_init(&s->cv, &attr) == 0;
        pthread_condattr_destroy(&attr);
    }
    if (sync && pthread_mutex_init(&s->mu, NULL) != 0) {
        pthread_cond_destroy(&s->cv);
        sync = false;
    }
    if (!sync) {
        zorn_host_error_set(err, "E_INIT_FAILED", "cannot create the request queue");
        goto fail;
    }
    s->sync_ready = true;
    if (pipe(s->wake) != 0) {
        env_error(err, "pipe_failed", NULL, errno, "cannot create the wake-up pipe");
        goto fail;
    }
    for (int i = 0; i < 2; i++) {
        if (!configure_fd(s->wake[i])) {
            env_error(err, "pipe_failed", NULL, errno, "cannot configure the wake-up pipe");
            goto fail;
        }
    }
    if (pipe(s->cell_wake) != 0) {
        env_error(err, "pipe_failed", NULL, errno, "cannot create the cell wake-up pipe");
        goto fail;
    }
    for (int i = 0; i < 2; i++) {
        if (!configure_fd(s->cell_wake[i])) {
            env_error(err, "pipe_failed", NULL, errno, "cannot configure the cell wake-up pipe");
            goto fail;
        }
    }
    if (!s->managed && (!open_socket(s, err) || !write_sidecar(s, cfg, err))) goto fail;
    int rc = pthread_create(&s->thread, NULL, rpc_main, s);
    if (rc != 0) {
        env_error(err, "thread_failed", NULL, rc, "cannot start the RPC thread");
        goto fail;
    }
    s->thread_started = true;
    return s;
fail:
    release(s);
    return NULL;
}

const char *zorn_rpc_socket(const zorn_rpc_t *s) { return s->managed ? NULL : s->socket; }
const char *zorn_rpc_sidecar(const zorn_rpc_t *s) { return s->managed ? NULL : s->sidecar; }

/* ---- Cell thread ---------------------------------------------------------------- */

static req_t *claim(zorn_rpc_t *s)
{
    pthread_mutex_lock(&s->mu);
    req_t *r = s->stop_pending ? NULL : s->qhead;
    if (r) {
        s->qhead = r->qnext;
        if (!s->qhead) s->qtail = NULL;
        r->qnext = NULL;
        s->queued--;
        r->state = REQ_RUNNING;
        publish_pending(s);
    }
    pthread_mutex_unlock(&s->mu);
    return r;
}

static void execute(zorn_rpc_t *s, req_t *r)
{
    const zorn_json_value_t *root = zorn_json_root(&r->doc);
    if (r->wire == 3) {
        zorn_host_request_ex(s->host, &r->doc, root, 3, &r->call, &r->reply);
        if (zorn_json_size(&r->reply) >= ZORN_WIRE3_REPLY_MAX) { /* with its LF the reply would exceed the frame */
            zorn_transfer_pin_finish(&r->call, NULL, NULL, false, NULL);
            (void)(error_begin_v(&r->reply, 3, &r->doc, req_id(r), "E_BAD_REQUEST",
                                 "the result exceeds the 16 MiB wire 3 frame; request a narrower projection") &&
                   zorn_json_key(&r->reply, "reason") && zorn_json_string(&r->reply, "result_limit") &&
                   error_end(&r->reply));
        }
    } else {
        zorn_host_request(s->host, &r->doc, root, &r->reply);
    }
    if (s->managed && r->wire != 3 && zorn_json_size(&r->reply) >= MANAGED_FRAME_MAX) {
        const zorn_json_value_t *id = zorn_json_get(&r->doc, root, "id");
        (void)(error_begin(&r->reply, &r->doc, id, "E_BAD_REQUEST",
                           "managed result exceeds the response byte limit; request a narrower projection") &&
               zorn_json_key(&r->reply, "reason") && zorn_json_string(&r->reply, "result_limit") &&
               error_end(&r->reply));
    }
    pthread_mutex_lock(&s->mu);
    r->state = REQ_DONE;
    pthread_mutex_unlock(&s->mu);
    wake_rpc(s);
}

/* Sleeps until the next tick; a queued request or a signal wakes it at once. */
static void wait_until(zorn_rpc_t *s, uint64_t deadline)
{
    if (now_ns() >= deadline) return; /* a late tick: no sleep, no lock */
    struct timespec ts = {.tv_sec = (time_t)(deadline / NS_PER_SEC), .tv_nsec = (long)(deadline % NS_PER_SEC)};
    pthread_mutex_lock(&s->mu);
    while (!s->qhead && !s->stop_pending && now_ns() < deadline)
        if (pthread_cond_timedwait(&s->cv, &s->mu, &ts) == ETIMEDOUT) break;
    pthread_mutex_unlock(&s->mu);
}

/* The wake pipe closes the race between checking the request queue and ppoll. */
static void wait_for_poll(zorn_rpc_t *s, zorn_resources_t *resources)
{
    char bytes[128];
    while (read(s->cell_wake[0], bytes, sizeof bytes) > 0) {}
    if (atomic_load_explicit(&s->pending, memory_order_acquire)) return;
    struct pollfd fds[ZORN_POLL_LIMIT + 1];
    fds[0] = (struct pollfd){.fd = s->cell_wake[0], .events = POLLIN};
    uint64_t deadline;
    size_t count = 1 + zorn_resources_poll_fds(resources, fds + 1, &deadline);
    uint64_t now = now_ns(), delay = deadline > now ? deadline - now : 0;
    struct timespec ts = {.tv_sec = (time_t)(delay / NS_PER_SEC), .tv_nsec = (long)(delay % NS_PER_SEC)};
    if (ppoll(fds, (nfds_t)count, &ts, NULL) < 0 && errno != EINTR) {
        struct timespec pause = {0, 1000000};
        nanosleep(&pause, NULL);
    }
}

int zorn_rpc_run(zorn_rpc_t *s)
{
    zorn_host_t *host = s->host;
    zorn_resources_t *resources = zorn_host_resources(host);
    uint32_t tick_ms = zorn_host_tick_ms(host);
    uint64_t period = (uint64_t)tick_ms * NS_PER_MS;
    uint64_t next = now_ns();
    for (;;) {
        int status = 0;
        bool exiting = zorn_host_should_exit(host, &status);
        /* Update point: one predicted-not-taken acquire load (DESIGN.md §7.2). */
        unsigned pending = atomic_load_explicit(&s->pending, memory_order_acquire);
        bool disconnected = (pending & PENDING_DISCONNECT) != 0;
        if (exiting || disconnected || (pending & PENDING_SIGNAL)) {
            if (!exiting && !disconnected) {
                pthread_mutex_lock(&s->mu);
                s->stop_pending &= ~PENDING_SIGNAL;
                publish_pending(s);
                pthread_mutex_unlock(&s->mu);
            }
            zorn_host_error_t err;
            zorn_host_error_init(&err);
            if (zorn_host_finalize(host, &err)) return status;
            fprintf(stderr, "zorn-host: final checkpoint: %s: %s\n", err.code, err.message);
            if (exiting || disconnected || zorn_host_should_exit(host, NULL)) {
                zorn_host_stop_service(host); /* teardown must not retry or run destroy */
                return ZORN_HOST_EXIT_FAULT;
            }
            atomic_store(&s->status, zorn_host_status(host));
            continue; /* known signal veto: serve the paused/parked cell for retry */
        }
        if (pending) {
            /* Requests run one at a time in arrival order. */
            for (req_t *r; !zorn_host_should_exit(host, NULL) && (r = claim(s));) {
                execute(s, r);
                uint32_t configured = zorn_host_tick_ms(host);
                if (configured != tick_ms) {
                    tick_ms = configured;
                    period = (uint64_t)tick_ms * NS_PER_MS;
                    next = now_ns() + period;
                }
                atomic_store(&s->status, zorn_host_status(host));
            }
            if (zorn_host_should_exit(host, NULL) ||
                (atomic_load_explicit(&s->pending, memory_order_acquire) & (PENDING_SIGNAL | PENDING_DISCONNECT)))
                continue;
        }
        uint64_t now = now_ns();
        if (zorn_host_status(host) == ZORN_HOST_RUNNING && resources->poll.waiting) {
            int ready = zorn_resources_poll_collect(resources, now);
            if (ready > 0 || (ready < 0 && ready != -EINTR) || now >= resources->poll.wait_deadline_ns) {
                resources->poll.waiting = false;
                zorn_host_tick(host);
                if (s->after_tick) s->after_tick(host);
                atomic_store(&s->status, zorn_host_status(host));
                next = now + period;
            } else {
                wait_for_poll(s, resources);
            }
            continue;
        }
        if (now >= next) {
            zorn_host_tick(host);
            if (s->after_tick) s->after_tick(host);
            atomic_store(&s->status, zorn_host_status(host));
            next += period;
            if (next <= now) next = now + period;
        }
        if (resources->poll.waiting && zorn_host_status(host) == ZORN_HOST_RUNNING) continue;
        wait_until(s, next);
    }
}

void zorn_rpc_stop(zorn_rpc_t *s)
{
    if (!s) return;
    pthread_mutex_lock(&s->mu);
    s->shutting_down = true;
    for (req_t *r = s->qhead, *next; r; r = next) {
        next = r->qnext;
        r->qnext = NULL;
        simple_error_v(&r->reply, r->wire, &r->doc, req_id(r), "E_SHUTTING_DOWN", "the host is shutting down");
        r->state = REQ_DONE;
    }
    s->qhead = s->qtail = NULL;
    s->queued = 0;
    publish_pending(s);
    s->stop_thread = true;
    pthread_mutex_unlock(&s->mu);
    wake_rpc(s);
    if (s->thread_started) pthread_join(s->thread, NULL);
    release(s);
}
