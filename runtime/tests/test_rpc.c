#define _DEFAULT_SOURCE /* setgroups */
#define _XOPEN_SOURCE 700
/* End-to-end tests of zorn-host (tk-8274c3): real host processes with fixture
 * cells, real Unix sockets, NDJSON in both directions. Ordering between clients is
 * established by observations (log markers written by fixtures before they spin,
 * the queue depth reported by ping), never by sleeping; every wait is bounded. */
#include "zorn_json.h"
#include "zorn_rpc.h"
#include "zorn_store.h"
#include "fixtures/cell_fixture.h"
#include "fixtures/unit_fixture.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <poll.h>
#include <pthread.h>
#include <pwd.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define IR_A3 H64("a3a3a3a3")      /* rpc_counter_a3: base C1, step adds 3 */
#define IR_MIGSPIN H64("a1a1a1a1") /* rpc_counter_migspin: migration spins */
#define IR_P999 H64("a9a9a9a9")    /* rpc_counter_p999: step writes 999 and spins */
#define HS_MODEL_A H64("ada00001")
#define IR_MODEL_A H64("ada00002")
#define IR_MODEL_A_FAIL H64("ada90002")
#define IR_SPIN H64("5b5b5b5b")    /* rpc_flock_spin: root, step spins */
#define IR_FIX H64("5c5b5c5b")     /* rpc_flock_fix: base SPIN, step adds 10 */

#define WAIT_MS 30000 /* bound on every wait; generous for sanitizer builds */
#define MIB (1024 * 1024)

/* ---- Harness ------------------------------------------------------------------- */

typedef struct host {
    pid_t pid;
    int out_fd, err_fd;
    char *err;
    size_t err_len, err_cap;
    char out[4096];
    size_t out_len;
    char dir[512], socket[256], gen_dir[600], sidecar[600];
    bool managed, reaped;
    int status;
} host_t;

static const char *build_dir, *host_bin;
static char tmp_root[256];
static pid_t children[128];
static size_t nchildren;
static host_t *live_hosts[16];

static void kill_children(void)
{
    for (size_t i = 0; i < nchildren; i++)
        if (children[i] > 0) kill(children[i], SIGKILL);
}

static void dump_hosts(void)
{
    for (size_t i = 0; i < sizeof(live_hosts) / sizeof(live_hosts[0]); i++)
        if (live_hosts[i] && live_hosts[i]->err_len)
            fprintf(stderr, "---- stderr of host %ld ----\n%.*s\n", (long)live_hosts[i]->pid,
                    (int)live_hosts[i]->err_len, live_hosts[i]->err);
}

#define FAIL(...) do { fprintf(stderr, "%s:%d: ", __FILE__, __LINE__); fprintf(stderr, __VA_ARGS__); \
    fputc('\n', stderr); dump_hosts(); kill_children(); abort(); } while (0)
#define CHECK(cond) do { if (!(cond)) FAIL("check failed: %s", #cond); } while (0)
#define EXPECT(r, cond) do { if (!(cond)) FAIL("check failed: %s\nreply: %s", #cond, (r).text ? (r).text : "(none)"); } while (0)

static void on_alarm(int signo)
{
    (void)signo;
    static const char msg[] = "test_rpc: global time limit reached\n";
    kill_children();
    (void)!write(2, msg, sizeof(msg) - 1);
    _exit(1);
}

static uint64_t now_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
}

/* Back-off between polls of a condition; ordering never depends on it. */
static void pause_ms(unsigned ms)
{
    struct timespec t = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) != 0 && errno == EINTR) {}
}

static const char *fx(const char *name)
{
    static char paths[8][1024];
    static unsigned next;
    char *p = paths[next++ % 8];
    snprintf(p, sizeof(paths[0]), "%s/tests/fixtures/%s.so", build_dir, name);
    return p;
}

static char *new_dir(const char *prefix)
{
    static unsigned counter;
    char *p = malloc(512);
    CHECK(p);
    snprintf(p, 512, "%s/%s%u", tmp_root, prefix, ++counter);
    CHECK(mkdir(p, 0700) == 0);
    return p;
}

static size_t dir_entries(const char *dir)
{
    DIR *d = opendir(dir);
    CHECK(d);
    size_t n = 0;
    for (struct dirent *e; (e = readdir(d));)
        if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) n++;
    closedir(d);
    return n;
}

static void rm_tree(const char *path)
{
    struct stat st;
    if (lstat(path, &st) != 0) return;
    if (S_ISDIR(st.st_mode)) {
        DIR *d = opendir(path);
        if (d) {
            for (struct dirent *e; (e = readdir(d));) {
                if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
                char sub[1024];
                snprintf(sub, sizeof(sub), "%s/%s", path, e->d_name);
                rm_tree(sub);
            }
            closedir(d);
        }
        rmdir(path);
    } else {
        unlink(path);
    }
}

static size_t count_of(const char *hay, size_t len, const char *needle)
{
    size_t n = 0, m = strlen(needle);
    for (size_t i = 0; i + m <= len; i++)
        if (memcmp(hay + i, needle, m) == 0) n++;
    return n;
}

static void cloexec(int fd)
{
    CHECK(fcntl(fd, F_SETFD, FD_CLOEXEC) == 0);
}

/* ---- JSON replies ------------------------------------------------------------------ */

typedef struct reply {
    char *text;
    zorn_json_doc_t doc;
} reply_t;

static reply_t parse_reply(char *text)
{
    reply_t r = {.text = text};
    if (!text) FAIL("no reply (connection closed)");
    CHECK(!strchr(text, '\n'));
    zorn_json_error_t err;
    /* A reply is not bounded by the request-line limit (inspect embeds the manifest). */
    if (!zorn_json_parse_artifact(&r.doc, text, strlen(text), &err))
        FAIL("invalid JSON reply (%s): %s", err.message, text);
    return r;
}

static void drop(reply_t *r)
{
    zorn_json_doc_destroy(&r->doc);
    free(r->text);
    r->text = NULL;
}

/* "a.b[2].c" */
static const zorn_json_value_t *jget(const reply_t *r, const char *path)
{
    const zorn_json_value_t *v = zorn_json_root(&r->doc);
    const char *p = path;
    while (v && *p) {
        size_t n = strcspn(p, ".[");
        if (n) v = zorn_json_kind(v) == ZORN_JSON_OBJECT ? zorn_json_get_n(&r->doc, v, p, n) : NULL;
        p += n;
        while (v && *p == '[') {
            char *end;
            unsigned long idx = strtoul(p + 1, &end, 10);
            CHECK(*end == ']');
            p = end + 1;
            const zorn_json_value_t *c = zorn_json_kind(v) == ZORN_JSON_ARRAY ? zorn_json_first(v) : NULL;
            for (unsigned long i = 0; c && i < idx; i++) c = zorn_json_next(v, c);
            v = c;
        }
        if (*p == '.') p++;
    }
    return v;
}

static bool is_str(const reply_t *r, const char *path, const char *want)
{
    const char *s = zorn_json_get_string(&r->doc, jget(r, path), NULL);
    return s && strcmp(s, want) == 0;
}

static bool has_str(const reply_t *r, const char *path, const char *part)
{
    const char *s = zorn_json_get_string(&r->doc, jget(r, path), NULL);
    return s && strstr(s, part);
}

static bool is_u64(const reply_t *r, const char *path, uint64_t want)
{
    uint64_t v;
    return zorn_json_get_u64(jget(r, path), &v) && v == want;
}

static uint64_t u64_of(const reply_t *r, const char *path)
{
    uint64_t v;
    if (!zorn_json_get_u64(jget(r, path), &v)) FAIL("%s is not an unsigned integer: %s", path, r->text);
    return v;
}

static bool is_bool(const reply_t *r, const char *path, bool want)
{
    bool v;
    return zorn_json_get_bool(jget(r, path), &v) && v == want;
}

static bool is_null(const reply_t *r, const char *path)
{
    return zorn_json_kind(jget(r, path)) == ZORN_JSON_NULL;
}

static bool ok_reply(const reply_t *r)
{
    return is_u64(r, "v", 1) && is_bool(r, "ok", true) && jget(r, "result");
}

static bool err_is(const reply_t *r, const char *code)
{
    return is_u64(r, "v", 1) && is_bool(r, "ok", false) && is_str(r, "error.code", code) &&
           jget(r, "error.message") && jget(r, "error.details");
}

static size_t array_len(const reply_t *r, const char *path)
{
    const zorn_json_value_t *a = jget(r, path);
    if (zorn_json_kind(a) != ZORN_JSON_ARRAY) FAIL("%s is not an array: %s", path, r->text);
    size_t n = 0;
    for (const zorn_json_value_t *c = zorn_json_first(a); c; c = zorn_json_next(a, c)) n++;
    return n;
}

static size_t members_of(const reply_t *r, const char *path)
{
    const zorn_json_value_t *o = jget(r, path);
    if (zorn_json_kind(o) != ZORN_JSON_OBJECT) FAIL("%s is not an object: %s", path, r->text);
    size_t n = 0;
    for (const zorn_json_value_t *c = zorn_json_first(o); c; c = zorn_json_next(o, c)) n++;
    return n;
}

/* ---- Host processes ------------------------------------------------------------------ */

static void track(host_t *h, bool add)
{
    for (size_t i = 0; i < sizeof(live_hosts) / sizeof(live_hosts[0]); i++) {
        if (add && !live_hosts[i]) {
            live_hosts[i] = h;
            return;
        }
        if (!add && live_hosts[i] == h) live_hosts[i] = NULL;
    }
}

typedef struct spawn_opts {
    const char *cell;        /* fixture name, a path when it contains '/', or NULL for none */
    const char *dir;         /* --socket-dir, or NULL */
    size_t sock_len;         /* > 0: a fresh directory making the socket path this long */
    const char *runtime_env; /* ZORN_RUNTIME_DIR, or NULL to unset it */
    int step_gate_fd;        /* child socket for rpc_counter_barrier, or 0 */
    int control_fd;          /* inherited control stream, or 0 for standalone */
    const char *args[24];
} spawn_opts_t;

/* <tmp_root>/L<x...>: the socket path <dir>/counter-<pid>.sock gets exactly len bytes. */
static bool long_dir(char *out, size_t cap, pid_t pid, size_t len)
{
    int digits = snprintf(NULL, 0, "%ld", (long)pid);
    size_t fixed = strlen(tmp_root) + strlen("/L") + strlen("/counter-") + (size_t)digits + strlen(".sock");
    if (len < fixed || len - fixed >= cap - strlen(tmp_root) - 3 || len - fixed > 200) return false;
    int n = snprintf(out, cap, "%s/L", tmp_root);
    for (size_t i = 0; i < len - fixed; i++) out[n + (int)i] = 'x';
    out[n + (int)(len - fixed)] = '\0';
    return true;
}

static void spawn(host_t *h, const spawn_opts_t *o)
{
    memset(h, 0, sizeof(*h));
    int out[2], err[2];
    CHECK(pipe(out) == 0 && pipe(err) == 0);
    pid_t pid = fork();
    CHECK(pid >= 0);
    if (pid == 0) {
        prctl(PR_SET_PDEATHSIG, SIGKILL);
        dup2(out[1], 1);
        dup2(err[1], 2);
        close(out[0]);
        close(out[1]);
        close(err[0]);
        close(err[1]);
        if (o->runtime_env) setenv("ZORN_RUNTIME_DIR", o->runtime_env, 1);
        else unsetenv("ZORN_RUNTIME_DIR");
        if (o->step_gate_fd) {
            if (dup2(o->step_gate_fd, STDIN_FILENO) < 0) _exit(99);
            close(o->step_gate_fd);
        }
        const char *argv[32];
        int n = 0;
        char dir[512];
        argv[n++] = host_bin;
        if (o->cell) argv[n++] = strchr(o->cell, '/') ? o->cell : fx(o->cell); /* NULL: no cell argument */
        if (o->sock_len) {
            if (!long_dir(dir, sizeof(dir), getpid(), o->sock_len) || mkdir(dir, 0700) != 0) _exit(99);
            argv[n++] = "--socket-dir";
            argv[n++] = dir;
        } else if (o->dir) {
            argv[n++] = "--socket-dir";
            argv[n++] = o->dir;
        }
        char control_fd[32];
        if (o->control_fd) {
            snprintf(control_fd, sizeof(control_fd), "%d", o->control_fd);
            argv[n++] = "--control-fd";
            argv[n++] = control_fd;
        }
        for (int i = 0; o->args[i]; i++) argv[n++] = o->args[i];
        argv[n] = NULL;
        execv(host_bin, (char *const *)argv);
        _exit(98);
    }
    close(out[1]);
    close(err[1]);
    cloexec(out[0]);
    cloexec(err[0]);
    h->pid = pid;
    h->out_fd = out[0];
    h->err_fd = err[0];
    h->managed = o->control_fd != 0;
    CHECK(nchildren < sizeof(children) / sizeof(children[0]));
    children[nchildren++] = pid;
    if (o->sock_len) CHECK(long_dir(h->dir, sizeof(h->dir), pid, o->sock_len));
    else if (o->dir) snprintf(h->dir, sizeof(h->dir), "%s", o->dir);
    track(h, true);
}

/* Reads available output; returns false once both pipes are closed. */
static bool drain(host_t *h, int timeout_ms)
{
    struct pollfd p[2] = {{.fd = h->out_fd, .events = POLLIN}, {.fd = h->err_fd, .events = POLLIN}};
    if (h->out_fd < 0 && h->err_fd < 0) return false;
    int n = poll(p, 2, timeout_ms);
    if (n <= 0) return true;
    for (int i = 0; i < 2; i++) {
        if (p[i].fd < 0 || !(p[i].revents & (POLLIN | POLLHUP | POLLERR))) continue;
        char buf[8192];
        ssize_t r = read(p[i].fd, buf, sizeof(buf));
        if (r <= 0) {
            close(p[i].fd);
            if (i == 0) h->out_fd = -1;
            else h->err_fd = -1;
            continue;
        }
        if (i == 0) {
            size_t room = sizeof(h->out) - 1 - h->out_len;
            size_t take = (size_t)r < room ? (size_t)r : room;
            memcpy(h->out + h->out_len, buf, take);
            h->out_len += take;
            h->out[h->out_len] = '\0';
        } else {
            if (h->err_len + (size_t)r + 1 > h->err_cap) {
                size_t cap = h->err_cap ? h->err_cap : 8192;
                while (cap < h->err_len + (size_t)r + 1) cap *= 2;
                CHECK((h->err = realloc(h->err, cap)));
                h->err_cap = cap;
            }
            memcpy(h->err + h->err_len, buf, (size_t)r);
            h->err_len += (size_t)r;
            h->err[h->err_len] = '\0';
        }
    }
    return true;
}

/* Waits for the ready line; false when the host exits without one. */
static bool wait_ready(host_t *h)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    while (!memchr(h->out, '\n', h->out_len)) {
        if (h->out_fd < 0) return false;
        if (now_ms() > deadline) FAIL("no ready line from host %ld", (long)h->pid);
        drain(h, 100);
    }
    char *line = strndup(h->out, (size_t)((char *)memchr(h->out, '\n', h->out_len) - h->out));
    reply_t r = parse_reply(line);
    EXPECT(r, is_bool(&r, "ready", true) && is_u64(&r, "pid", (uint64_t)h->pid));
    const char *name = zorn_json_get_string(&r.doc, jget(&r, "cell_name"), NULL);
    EXPECT(r, name && *name);
    if (h->managed) {
        EXPECT(r, !jget(&r, "socket"));
        snprintf(h->gen_dir, sizeof(h->gen_dir), "%s/host-%ld.d", h->dir, (long)h->pid);
        drop(&r);
        return true;
    }
    const char *sock = zorn_json_get_string(&r.doc, jget(&r, "socket"), NULL);
    EXPECT(r, sock && strlen(sock) < sizeof(h->socket));
    char suffix[256];
    snprintf(suffix, sizeof(suffix), "/%s-%ld.sock", name, (long)h->pid);
    EXPECT(r, strrchr(sock, '/') && strcmp(strrchr(sock, '/'), suffix) == 0);
    snprintf(h->socket, sizeof(h->socket), "%s", sock);
    /* A store-backed host includes a fifth member, the store report. */
    size_t members = 0;
    for (const zorn_json_value_t *c = zorn_json_first(zorn_json_root(&r.doc)); c; c = zorn_json_next(zorn_json_root(&r.doc), c))
        members++;
    const zorn_json_value_t *store = jget(&r, "store");
    EXPECT(r, store ? members == 5 && zorn_json_kind(store) == ZORN_JSON_OBJECT : members == 4);
    drop(&r);
    char base[256];
    snprintf(base, sizeof(base), "%s", h->socket);
    char *slash = strrchr(base, '/');
    CHECK(slash);
    *slash = '\0';
    if (!h->dir[0]) snprintf(h->dir, sizeof(h->dir), "%s", base);
    CHECK(strcmp(h->dir, base) == 0);
    snprintf(h->gen_dir, sizeof(h->gen_dir), "%s/host-%ld.d", base, (long)h->pid);
    snprintf(h->sidecar, sizeof(h->sidecar), "%.*s.json", (int)(strlen(h->socket) - 5), h->socket);
    return true;
}

static void start(host_t *h, const spawn_opts_t *o)
{
    spawn(h, o);
    if (!wait_ready(h)) FAIL("host did not start");
}

static int wait_exit(host_t *h)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    while (!h->reaped) {
        int st;
        pid_t r = waitpid(h->pid, &st, WNOHANG);
        if (r == h->pid) {
            h->reaped = true;
            h->status = WIFEXITED(st) ? WEXITSTATUS(st) : 128 + WTERMSIG(st);
            break;
        }
        CHECK(r == 0);
        if (now_ms() > deadline) FAIL("host %ld did not exit", (long)h->pid);
        drain(h, 20);
    }
    while (drain(h, 1000)) {} /* until both pipes close */
    for (size_t i = 0; i < nchildren; i++)
        if (children[i] == h->pid) children[i] = 0;
    if (h->err_len && (strstr(h->err, "Sanitizer") || strstr(h->err, "runtime error:")))
        FAIL("sanitizer report from host %ld", (long)h->pid);
    track(h, false);
    return h->status;
}

static void host_free(host_t *h)
{
    if (h->out_fd >= 0) close(h->out_fd);
    if (h->err_fd >= 0) close(h->err_fd);
    free(h->err);
    h->err = NULL;
    h->out_fd = h->err_fd = -1;
}

static bool exists(const char *path)
{
    struct stat st;
    return lstat(path, &st) == 0;
}

/* Socket, sidecar and generation directory are gone. */
static void check_clean(const host_t *h)
{
    CHECK(!exists(h->socket));
    CHECK(!exists(h->sidecar));
    CHECK(!exists(h->gen_dir));
}

/* The last line of stderr is the start-up error object. */
static reply_t startup_error(host_t *h)
{
    CHECK(h->err_len);
    char *end = h->err + h->err_len;
    while (end > h->err && end[-1] == '\n') end--;
    char *begin = end;
    while (begin > h->err && begin[-1] != '\n') begin--;
    reply_t r = parse_reply(strndup(begin, (size_t)(end - begin)));
    EXPECT(r, is_bool(&r, "ok", false) && jget(&r, "error.code") && jget(&r, "error.message"));
    return r;
}

static bool wait_marker(host_t *h, const char *marker, size_t count)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    char line[64];
    snprintf(line, sizeof(line), "%s\n", marker);
    while (count_of(h->err ? h->err : "", h->err_len, line) < count) {
        if (now_ms() > deadline) FAIL("marker %s not seen", marker);
        if (!drain(h, 50)) return false;
    }
    return true;
}

static size_t markers(host_t *h, const char *marker)
{
    drain(h, 0);
    char line[64];
    snprintf(line, sizeof(line), "%s\n", marker);
    return count_of(h->err ? h->err : "", h->err_len, line);
}

/* ---- Clients ------------------------------------------------------------------------------ */

typedef struct client {
    int fd;
    char *buf;
    size_t len, cap;
} client_t;

static client_t cl_open(const char *path)
{
    client_t c = {.fd = socket(AF_UNIX, SOCK_STREAM, 0)};
    CHECK(c.fd >= 0);
    cloexec(c.fd);
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    CHECK(strlen(path) < sizeof(addr.sun_path));
    memcpy(addr.sun_path, path, strlen(path) + 1);
    if (connect(c.fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) FAIL("connect %s: %s", path, strerror(errno));
    CHECK(fcntl(c.fd, F_SETFL, fcntl(c.fd, F_GETFL) | O_NONBLOCK) == 0);
    return c;
}

static void cl_close(client_t *c)
{
    if (c->fd >= 0) close(c->fd);
    free(c->buf);
    c->fd = -1;
    c->buf = NULL;
}

/* False when the server closed the connection before everything was written. */
static bool cl_send(client_t *c, const char *data, size_t len)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    while (len) {
        ssize_t n = send(c->fd, data, len, MSG_NOSIGNAL);
        if (n > 0) {
            data += n;
            len -= (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            if (now_ms() > deadline) FAIL("send timed out");
            struct pollfd p = {.fd = c->fd, .events = POLLOUT};
            poll(&p, 1, 100);
            continue;
        }
        return false;
    }
    return true;
}

static void cl_sends(client_t *c, const char *text)
{
    CHECK(cl_send(c, text, strlen(text)));
}

/* Next line (malloc'ed, without newline), or NULL at end of stream. */
static char *cl_line(client_t *c)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    for (;;) {
        char *nl = c->len ? memchr(c->buf, '\n', c->len) : NULL;
        if (nl) {
            size_t n = (size_t)(nl - c->buf);
            char *line = strndup(c->buf, n);
            CHECK(line);
            memmove(c->buf, nl + 1, c->len - n - 1);
            c->len -= n + 1;
            return line;
        }
        if (c->len == c->cap) {
            c->cap = c->cap ? 2 * c->cap : 4096;
            CHECK((c->buf = realloc(c->buf, c->cap)));
        }
        ssize_t r = recv(c->fd, c->buf + c->len, c->cap - c->len, 0);
        if (r > 0) {
            c->len += (size_t)r;
        } else if (r == 0 || (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)) {
            return NULL;
        } else {
            if (now_ms() > deadline) FAIL("no reply within %d ms", WAIT_MS);
            struct pollfd p = {.fd = c->fd, .events = POLLIN};
            poll(&p, 1, 100);
        }
    }
}

static reply_t cl_reply(client_t *c)
{
    return parse_reply(cl_line(c));
}

static reply_t cl_call(client_t *c, const char *request)
{
    cl_sends(c, request);
    cl_sends(c, "\n");
    return cl_reply(c);
}

static reply_t call(const host_t *h, const char *fmt, ...)
{
    char req[4096];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(req, sizeof(req), fmt, ap);
    va_end(ap);
    client_t c = cl_open(h->socket);
    reply_t r = cl_call(&c, req);
    cl_close(&c);
    return r;
}

static void call_ok(const host_t *h, const char *method)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"x\",\"method\":\"%s\"}", method);
    EXPECT(r, ok_reply(&r));
    drop(&r);
}

static void patch_req(char *buf, size_t cap, const char *id, const char *fixture, const char *ir,
                      const char *base, unsigned probation, unsigned deadline, const char *top)
{
    snprintf(buf, cap,
             "{\"v\":1,\"id\":\"%s\",\"method\":\"patch\"%s,\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"%s\","
             "\"base_ir_hash\":\"%s\",\"probation_ticks\":%u,\"deadline_ms\":%u}}\n",
             id, top ? top : "", fx(fixture), ir, base, probation, deadline);
}

static void wait_ping(const host_t *h, uint64_t queued, uint64_t min_running_ms)
{
    uint64_t deadline = now_ms() + WAIT_MS;
    for (;;) {
        reply_t r = call(h, "{\"v\":1,\"id\":\"w\",\"method\":\"ping\"}");
        EXPECT(r, ok_reply(&r));
        bool done = is_u64(&r, "result.queued", queued) && u64_of(&r, "result.step_running_ms") >= min_running_ms;
        drop(&r);
        if (done) return;
        if (now_ms() > deadline) FAIL("ping never reported queued=%llu running>=%llu",
                                      (unsigned long long)queued, (unsigned long long)min_running_ms);
        pause_ms(2);
    }
}

static void interrupt_hit(const host_t *h)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"int\",\"method\":\"interrupt\"}");
    EXPECT(r, ok_reply(&r) && is_bool(&r, "result.interrupted", true));
    drop(&r);
}

static int64_t state_count(const host_t *h)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"s\",\"method\":\"state\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.type", "CounterState") &&
                  is_str(&r, "result.type_hash", HS_COUNTER));
    int64_t v;
    EXPECT(r, zorn_json_get_i64(jget(&r, "result.value.count"), &v));
    drop(&r);
    return v;
}

static void tick(const host_t *h, unsigned n)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"t\",\"method\":\"tick\",\"params\":{\"count\":%u}}", n);
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.ticks_run", n));
    drop(&r);
}

static void expect_hash(const host_t *h, const char *ir, uint64_t gen)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.ir_hash", ir) && is_u64(&r, "result.generation", gen));
    drop(&r);
}

static void shutdown_host(host_t *h)
{
    call_ok(h, "shutdown");
    CHECK(wait_exit(h) == 0);
    check_clean(h);
    host_free(h);
}

/* A paused counter C1 at count 41 in generation 1; log granted for the fixtures. */
static void paused41(host_t *h, const char *dir)
{
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused", "--grant", "log"}};
    start(h, &o);
    tick(h, 41);
    CHECK(state_count(h) == 41);
    expect_hash(h, IR_C1, 1);
}

/* One history entry: gen 0 means null. */
static void check_entry(const reply_t *r, int i, const char *kind, const char *status, uint64_t gen,
                        const char *ir, const char *error)
{
    char p[64];
    snprintf(p, sizeof(p), "result.entries[%d].kind", i);
    EXPECT(*r, is_str(r, p, kind));
    snprintf(p, sizeof(p), "result.entries[%d].status", i);
    EXPECT(*r, is_str(r, p, status));
    snprintf(p, sizeof(p), "result.entries[%d].gen", i);
    EXPECT(*r, gen ? is_u64(r, p, gen) : is_null(r, p));
    snprintf(p, sizeof(p), "result.entries[%d].ir_hash", i);
    EXPECT(*r, is_str(r, p, ir));
    snprintf(p, sizeof(p), "result.entries[%d].error", i);
    EXPECT(*r, error ? is_str(r, p, error) : jget(r, p) == NULL);
}

static reply_t history(const host_t *h)
{
    reply_t r = call(h, "{\"v\":1,\"id\":\"h\",\"method\":\"history\"}");
    EXPECT(r, ok_reply(&r));
    return r;
}

/* ---- Unit level: paths, permissions, peer credentials ------------------------------------- */

static const char *detail(const zorn_host_error_t *e, const char *key)
{
    for (uint32_t i = 0; i < e->detail_count; i++)
        if (strcmp(e->details[i].key, key) == 0) return e->details[i].str;
    return NULL;
}

static void test_units(void)
{
    /* WIRE-1/2: the deny decision from credential inputs, and SO_PEERCRED itself. */
    CHECK(zorn_rpc_peer_allowed(1000, 1000));
    CHECK(!zorn_rpc_peer_allowed(1001, 1000));
    CHECK(!zorn_rpc_peer_allowed(0, 1000));
    CHECK(!zorn_rpc_peer_allowed(1000, 0));
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    uid_t uid = (uid_t)-1;
    CHECK(zorn_rpc_peer_uid(sv[0], &uid) && uid == geteuid());
    close(sv[0]);
    close(sv[1]);
    int p[2];
    CHECK(pipe(p) == 0);
    CHECK(!zorn_rpc_peer_uid(p[0], &uid));
    close(p[0]);
    close(p[1]);

    /* The final socket path at 107 and 108 bytes. */
    char dir[200], sock[ZORN_RPC_PATH_MAX];
    zorn_host_error_t err;
    dir[0] = '/';
    memset(dir + 1, 'd', 87);
    dir[88] = '\0';
    zorn_host_error_init(&err);
    CHECK(zorn_rpc_socket_path(dir, "counter", 12345, sock, &err) && strlen(sock) == 107);
    dir[88] = 'd';
    dir[89] = '\0';
    zorn_host_error_init(&err);
    CHECK(!zorn_rpc_socket_path(dir, "counter", 12345, sock, &err));
    CHECK(strcmp(err.code, "E_INIT_FAILED") == 0 && strcmp(detail(&err, "reason"), "socket_path_too_long") == 0);
    CHECK(sock[0] == '\0');
    zorn_host_error_init(&err);
    CHECK(!zorn_rpc_socket_path("/tmp", "../x", 1, sock, &err));

    /* Directory precedence: --socket-dir, ZORN_RUNTIME_DIR, XDG_RUNTIME_DIR, /tmp. */
    char *saved_rt = getenv("ZORN_RUNTIME_DIR") ? strdup(getenv("ZORN_RUNTIME_DIR")) : NULL;
    char *saved_xdg = getenv("XDG_RUNTIME_DIR") ? strdup(getenv("XDG_RUNTIME_DIR")) : NULL;
    char out[512], want[600], cwd[400];
    setenv("ZORN_RUNTIME_DIR", "/env/rt", 1);
    setenv("XDG_RUNTIME_DIR", "/run/user/x", 1);
    CHECK(zorn_rpc_runtime_dir("/explicit//", out, sizeof(out), &err) && strcmp(out, "/explicit") == 0);
    CHECK(zorn_rpc_runtime_dir(NULL, out, sizeof(out), &err) && strcmp(out, "/env/rt") == 0);
    unsetenv("ZORN_RUNTIME_DIR");
    CHECK(zorn_rpc_runtime_dir(NULL, out, sizeof(out), &err) && strcmp(out, "/run/user/x/zorn") == 0);
    unsetenv("XDG_RUNTIME_DIR");
    snprintf(want, sizeof(want), "/tmp/zorn-%lu", (unsigned long)getuid());
    CHECK(zorn_rpc_runtime_dir(NULL, out, sizeof(out), &err) && strcmp(out, want) == 0);
    CHECK(getcwd(cwd, sizeof(cwd)));
    snprintf(want, sizeof(want), "%s/rel", cwd);
    CHECK(zorn_rpc_runtime_dir("rel", out, sizeof(out), &err) && strcmp(out, want) == 0);
    if (saved_rt) setenv("ZORN_RUNTIME_DIR", saved_rt, 1);
    if (saved_xdg) setenv("XDG_RUNTIME_DIR", saved_xdg, 1);
    free(saved_rt);
    free(saved_xdg);

    /* Created 0700; a symlink, a group-readable directory or a file is refused. */
    char path[600], link_path[600];
    struct stat st;
    snprintf(path, sizeof(path), "%s/units", tmp_root);
    zorn_host_error_init(&err);
    CHECK(zorn_rpc_prepare_dir(path, &err));
    CHECK(lstat(path, &st) == 0 && S_ISDIR(st.st_mode) && (st.st_mode & 0777) == 0700);
    CHECK(zorn_rpc_prepare_dir(path, &err));
    snprintf(link_path, sizeof(link_path), "%s/units-link", tmp_root);
    CHECK(symlink(path, link_path) == 0);
    zorn_host_error_init(&err);
    CHECK(!zorn_rpc_prepare_dir(link_path, &err) && strcmp(detail(&err, "reason"), "symlink") == 0);
    CHECK(unlink(link_path) == 0);
    CHECK(chmod(path, 0750) == 0);
    zorn_host_error_init(&err);
    CHECK(!zorn_rpc_prepare_dir(path, &err) && strcmp(detail(&err, "reason"), "permissions") == 0);
    CHECK(chmod(path, 0700) == 0);

    /* Generation directory: created 0700, a stale one is emptied, removal is complete. */
    char gen[700], file[800];
    zorn_host_error_init(&err);
    CHECK(zorn_rpc_make_gen_dir(path, 4242, gen, sizeof(gen), &err));
    CHECK(lstat(gen, &st) == 0 && (st.st_mode & 0777) == 0700);
    snprintf(file, sizeof(file), "%s/stale.so", gen);
    FILE *f = fopen(file, "w");
    CHECK(f && fclose(f) == 0);
    CHECK(zorn_rpc_make_gen_dir(path, 4242, gen, sizeof(gen), &err) && dir_entries(gen) == 0);
    f = fopen(file, "w");
    CHECK(f && fclose(f) == 0);
    zorn_rpc_remove_gen_dir(gen);
    CHECK(!exists(gen));
    snprintf(file, sizeof(file), "%s/plain", path);
    f = fopen(file, "w");
    CHECK(f && fclose(f) == 0);
    zorn_host_error_init(&err);
    CHECK(!zorn_rpc_prepare_dir(file, &err) && strcmp(detail(&err, "reason"), "not_directory") == 0);
    rm_tree(path);
}

static void test_foreign_uid(void)
{
    if (geteuid() != 0) {
        fprintf(stderr, "  rpc: SKIP foreign-uid connection test: switching to a second uid needs root\n");
        return;
    }

    char *dir = new_dir("foreign");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}});
    /* Permit connect after startup without exposing the private tmp_root. */
    CHECK(chmod(dir, 0711) == 0 && chmod(h.socket, 0622) == 0);
    const char *sock = strrchr(h.socket, '/') + 1;
    unsigned guest = 42424;
    while (getpwuid(guest) || getgrgid(guest)) CHECK(++guest < 65535);
    for (unsigned i = 0; i < 2; i++) {
        pid_t pid = fork();
        CHECK(pid >= 0);
        if (pid == 0) {
            alarm(WAIT_MS / 1000);
            CHECK(chdir(dir) == 0);
            CHECK(setgroups(0, NULL) == 0 && setgid(guest) == 0 && setuid(guest) == 0);
            client_t c = cl_open(sock);
            /* A successful connect followed by EOF without sending a request. */
            struct pollfd p = {.fd = c.fd, .events = POLLIN};
            char byte;
            CHECK(poll(&p, 1, WAIT_MS) == 1 && recv(c.fd, &byte, 1, 0) == 0);
            cl_close(&c);
            _exit(0);
        }
        int st;
        CHECK(waitpid(pid, &st, 0) == pid);
        if (!WIFEXITED(st) || WEXITSTATUS(st) != 0)
            FAIL("foreign-uid client %u failed (status %d)", i + 1, st);
    }
    call_ok(&h, "ping");
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* ---- AC1/AC2: methods end to end, files and modes ----------------------------------------- */

static reply_t read_sidecar(const host_t *h)
{
    FILE *f = fopen(h->sidecar, "r");
    CHECK(f);
    char *line = NULL;
    size_t cap = 0;
    ssize_t n = getline(&line, &cap, f);
    CHECK(n > 0 && line[n - 1] == '\n' && fgetc(f) == EOF && !ferror(f));
    fclose(f);
    line[n - 1] = '\0';
    return parse_reply(line);
}

static void test_end_to_end(void)
{
    char *dir = new_dir("e2e");
    host_t h;
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}};
    start(&h, &o);
    struct stat st;
    CHECK(lstat(dir, &st) == 0 && S_ISDIR(st.st_mode) && (st.st_mode & 0777) == 0700);
    CHECK(lstat(h.socket, &st) == 0 && S_ISSOCK(st.st_mode) && (st.st_mode & 0777) == 0600);
    CHECK(lstat(h.gen_dir, &st) == 0 && S_ISDIR(st.st_mode) && (st.st_mode & 0777) == 0700);
    CHECK(lstat(h.sidecar, &st) == 0 && S_ISREG(st.st_mode) && (st.st_mode & 0777) == 0600);
    CHECK(dir_entries(dir) == 3); /* socket, sidecar, generation directory: no temporary file */

    /* Sidecar: static facts only. */
    reply_t s = read_sidecar(&h);
    char cwd[512];
    CHECK(getcwd(cwd, sizeof(cwd)));
    EXPECT(s, is_u64(&s, "pid", (uint64_t)h.pid) && is_str(&s, "cell_name", "counter") &&
                  is_str(&s, "socket", h.socket) && u64_of(&s, "started_at") > 0 &&
                  is_str(&s, "project_dir", cwd) && is_null(&s, "store_dir"));
    size_t members = 0;
    for (const zorn_json_value_t *c = zorn_json_first(zorn_json_root(&s.doc)); c; c = zorn_json_next(zorn_json_root(&s.doc), c))
        members++;
    EXPECT(s, members == 6);
    drop(&s);

    reply_t r = call(&h, "{\"v\":1,\"id\":\"p1\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "p1") && is_u64(&r, "result.pid", (uint64_t)h.pid) &&
                  is_str(&r, "result.cell_name", "counter") && is_str(&r, "result.status", "paused") &&
                  is_u64(&r, "result.step_running_ms", 0) && is_u64(&r, "result.queued", 0));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":7,\"method\":\"inspect\"}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "id", 7) && is_str(&r, "result.status", "paused") &&
                  is_u64(&r, "result.generation", 1) && is_str(&r, "result.ir_hash", IR_C1) &&
                  is_u64(&r, "result.tick", 0) && is_u64(&r, "result.manifest.abi_version", 1) &&
                  is_str(&r, "result.manifest.cell_name", "counter") &&
                  is_str(&r, "result.manifest.ir_hash", IR_C1) &&
                  is_str(&r, "result.manifest.state_type", "CounterState") &&
                  is_u64(&r, "result.manifest.trap_site_count", 14));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"source\"}");
    EXPECT(r, ok_reply(&r) && is_null(&r, "id") && is_str(&r, "result.format", "zorn") &&
                  has_str(&r, "result.text", "cell counter") && is_str(&r, "result.ir_hash", IR_C1));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"src\",\"method\":\"source\",\"params\":{\"format\":\"ir\"}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.format", "ir") && has_str(&r, "result.text", "ir_hash"));
    drop(&r);
    tick(&h, 41);
    r = call(&h, "{\"v\":1,\"id\":\"st\",\"method\":\"state\",\"params\":{\"path\":\"count\"}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.type", "i64") && is_u64(&r, "result.value", 41));
    drop(&r);
    CHECK(state_count(&h) == 41);

    char req[2048];
    patch_req(req, sizeof(req), "pv2", "cell_counter_v2", IR_C2, IR_C1, 1, 200, NULL);
    req[strlen(req) - 1] = '\0';
    r = call(&h, "%s", req);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "pv2") && is_u64(&r, "result.old_gen", 1) &&
                  is_u64(&r, "result.new_gen", 2) && is_u64(&r, "result.probation_ticks", 1) &&
                  is_bool(&r, "result.migrated", false));
    drop(&r);
    CHECK(state_count(&h) == 43);
    r = call(&h, "{\"v\":1,\"id\":\"rb\",\"method\":\"rollback\"}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.old_gen", 2) && is_u64(&r, "result.new_gen", 3) &&
                  is_str(&r, "result.mode", "code"));
    drop(&r);
    expect_hash(&h, IR_C1, 3);
    CHECK(state_count(&h) == 44);
    r = history(&h);
    CHECK(array_len(&r, "result.entries") == 3);
    check_entry(&r, 0, "start", "superseded", 1, IR_C1, NULL);
    check_entry(&r, 1, "patch", "superseded", 2, IR_C2, NULL);
    check_entry(&r, 2, "rollback", "active", 3, IR_C1, NULL);
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"res\",\"method\":\"resume\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "running"));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"res2\",\"method\":\"resume\"}");
    EXPECT(r, err_is(&r, "E_NOT_PARKED") && is_str(&r, "id", "res2"));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"pa\",\"method\":\"pause\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "paused"));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "bye"));
    drop(&r);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    CHECK(dir_entries(dir) == 0);
    host_free(&h);
    rmdir(dir);
    free(dir);
}

/* ---- AC3: malformed, oversized, unknown; framing ------------------------------------------- */

static char *padded(const char *head, const char *tail, size_t total)
{
    size_t hl = strlen(head), tl = strlen(tail);
    CHECK(total >= hl + tl);
    char *s = malloc(total + 2);
    CHECK(s);
    memcpy(s, head, hl);
    memset(s + hl, ' ', total - hl - tl);
    memcpy(s + total - tl, tail, tl);
    s[total] = '\n';
    s[total + 1] = '\0';
    return s;
}

static void test_wire(void)
{
    char *dir = new_dir("wire");
    host_t h;
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}};
    start(&h, &o);
    client_t c = cl_open(h.socket);
    static const struct { const char *req, *code, *id; } bad[] = {
        {"{not json", "E_BAD_REQUEST", NULL},
        {"[1,2]", "E_BAD_REQUEST", NULL},
        {"{\"v\":1,\"id\":\"m\",\"params\":{}}", "E_BAD_REQUEST", "m"},
        {"{\"v\":1,\"id\":\"mn\",\"method\":7}", "E_BAD_REQUEST", "mn"},
        {"{\"v\":2,\"id\":\"v\",\"method\":\"ping\"}", "E_BAD_REQUEST", "v"},
        {"{\"v\":1,\"id\":\"pp\",\"method\":\"inspect\",\"params\":[1]}", "E_BAD_REQUEST", "pp"},
        {"{\"v\":1,\"id\":\"t\",\"method\":\"inspect\",\"timeout_ms\":-5}", "E_BAD_REQUEST", "t"},
        {"{\"v\":1,\"id\":\"u\",\"method\":\"frobnicate\"}", "E_UNKNOWN_METHOD", "u"},
        {"{\"v\":1,\"id\":\"np\",\"method\":\"ping\\u0000\"}", "E_BAD_REQUEST", "np"},
        {"{\"v\":1,\"id\":\"ni\",\"method\":\"interrupt\\u0000x\"}", "E_BAD_REQUEST", "ni"},
        {"{\"v\":1,\"id\":\"ns\",\"method\":\"shutdown\\u0000x\"}", "E_BAD_REQUEST", "ns"},
        {"{\"v\":1,\"id\":\"nl\",\"method\":\"\\u0000shutdown\"}", "E_BAD_REQUEST", "nl"},
        {"{\"v\":1,\"id\":\"nu\",\"method\":\"unknown\\u0000name\"}", "E_BAD_REQUEST", "nu"},
        {"{\"v\":1,\"id\":\"empty\",\"method\":\"\"}", "E_UNKNOWN_METHOD", "empty"},
        {"{\"v\":1,\"id\":\"dup\",\"method\":\"eval_run\",\"\\u006dethod\":\"ping\"}", "E_BAD_REQUEST", NULL},
        {"{\"v\":1,\"id\":\"dup-param\",\"method\":\"eval_release\","
         "\"params\":{\"unit_id\":\"x\",\"unit_\\u0069d\":\"x\"}}", "E_BAD_REQUEST", "dup-param"},
    };
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        reply_t r = cl_call(&c, bad[i].req);
        EXPECT(r, err_is(&r, bad[i].code) && (bad[i].id ? is_str(&r, "id", bad[i].id) : is_null(&r, "id")));
        if (i == 0) EXPECT(r, is_u64(&r, "error.details.offset", 1) && jget(&r, "error.details.reason"));
        if (i == 7) EXPECT(r, is_str(&r, "error.details.method", "frobnicate"));
        drop(&r);
        /* The connection stays usable. */
        r = cl_call(&c, "{\"v\":1,\"id\":\"after\",\"method\":\"ping\"}");
        EXPECT(r, ok_reply(&r) && is_str(&r, "id", "after"));
        drop(&r);
    }
    reply_t escaped = cl_call(&c, "{\"v\":1,\"id\":\"escaped\",\"method\":\"pi\\u006eg\"}");
    EXPECT(escaped, ok_reply(&escaped) && is_str(&escaped, "id", "escaped"));
    drop(&escaped);


    /* Blank lines are ignored; several requests in one write are answered in order. */
    cl_sends(&c, "\n  \r\n{\"v\":1,\"id\":\"b1\",\"method\":\"ping\"}\n"
                 "{\"v\":1,\"id\":\"b2\",\"method\":\"inspect\",\"params\":{\"brief\":true}}\n"
                 "{\"v\":1,\"id\":\"b3\",\"method\":\"history\"}\n");
    static const char *const ids[] = {"b1", "b2", "b3"};
    for (int i = 0; i < 3; i++) {
        reply_t r = cl_reply(&c);
        EXPECT(r, ok_reply(&r) && is_str(&r, "id", ids[i]));
        drop(&r);
    }

    /* Fragmented requests: a round trip on another client separates the fragments. */
    client_t frag = cl_open(h.socket);
    const char *parts[] = {"{\"v\":1,\"id\":\"fr", "ag\",\"method\":\"insp", "ect\",\"params\":{\"brief\":true}}\n"};
    for (int i = 0; i < 3; i++) {
        cl_sends(&frag, parts[i]);
        if (i < 2) call_ok(&h, "ping");
    }
    reply_t r = cl_reply(&frag);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "frag") && is_str(&r, "result.ir_hash", IR_C1));
    drop(&r);
    const char *bytewise = "{\"v\":1,\"id\":\"bytes\",\"method\":\"ping\"}\n";
    for (const char *p = bytewise; *p; p++) CHECK(cl_send(&frag, p, 1));
    r = cl_reply(&frag);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "bytes"));
    drop(&r);
    cl_close(&frag);

    /* The limit is 1 MiB without the newline: exactly 1 MiB is served, padded or compact. */
    char *line = padded("{\"v\":1,\"id\":\"pad\",\"method\":\"ping\"", "}", MIB);
    CHECK(strlen(line) == MIB + 1);
    CHECK(cl_send(&c, line, MIB + 1));
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "pad"));
    drop(&r);
    free(line);
    line = padded("{\"v\":1,\"id\":\"cmp\",\"method\":\"inspect\",\"params\":{\"brief\":true,\"pad\":\"", "\"}}", MIB);
    for (char *p = strchr(line, ' '); p && *p == ' '; p++) *p = 'x';
    CHECK(cl_send(&c, line, MIB + 1));
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "cmp"));
    drop(&r);
    free(line);
    r = cl_call(&c, "{\"v\":1,\"id\":\"still\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "still"));
    drop(&r);

    /* One byte more: E_BAD_REQUEST and the connection is closed. */
    line = padded("{\"v\":1,\"id\":\"big\",\"method\":\"ping\"", "}", MIB + 1);
    (void)cl_send(&c, line, MIB + 2); /* the server may close before reading everything */
    r = cl_reply(&c);
    EXPECT(r, err_is(&r, "E_BAD_REQUEST") && is_null(&r, "id") &&
                  is_u64(&r, "error.details.limit_bytes", MIB));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    /* Without any newline at all. */
    c = cl_open(h.socket);
    line[MIB + 1] = ' ';
    (void)cl_send(&c, line, MIB + 2);
    r = cl_reply(&c);
    EXPECT(r, err_is(&r, "E_BAD_REQUEST") && is_u64(&r, "error.details.limit_bytes", MIB));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    free(line);

    /* A fresh client still works; an unterminated last line before EOF is a request. */
    c = cl_open(h.socket);
    cl_sends(&c, "{\"v\":1,\"id\":\"eof\",\"method\":\"ping\"}");
    CHECK(shutdown(c.fd, SHUT_WR) == 0);
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "eof"));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    shutdown_host(&h);
    rmdir(dir);
    free(dir);
}

/* ---- §8.2: standalone host-local configure (tick_ms) -------------------------------------- */

static void test_configure(void)
{
    char *dir = new_dir("configure");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir,
                              .args = {"--tick-ms", "5000", "--paused"}});
    /* Required integer 1..UINT32_MAX: every malformed form changes nothing. */
    static const char *const bad[] = {
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\"}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":null}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":0}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":-1}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":\"7\"}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":7.5}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":true}}",
        "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":4294967296}}",
    };
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        reply_t r = call(&h, "%s", bad[i]);
        EXPECT(r, err_is(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.param", "tick_ms"));
        drop(&r);
    }
    reply_t r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.timing.tick_ms", 5000) &&
              is_str(&r, "result.status", "paused") && is_u64(&r, "result.tick", 0) &&
              is_u64(&r, "result.generation", 1) && is_str(&r, "result.ir_hash", IR_C1));
    drop(&r);

    r = call(&h, "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":7}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.tick_ms", 7));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"c\",\"method\":\"configure\",\"params\":{\"tick_ms\":7}}"); /* no-op */
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.tick_ms", 7));
    drop(&r);
    tick(&h, 3);
    r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.timing.tick_ms", 7) &&
              is_str(&r, "result.status", "paused") && is_u64(&r, "result.tick", 3) &&
              is_u64(&r, "result.generation", 1) && is_str(&r, "result.ir_hash", IR_C1));
    drop(&r);
    CHECK(state_count(&h) == 3);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* ---- AC4: concurrent patches (replays of the tk-61831f model schedules) ------------------- */

static int64_t winner_mult(const char *ir)
{
    return strcmp(ir, IR_A3) == 0 ? 3 : 2;
}

/* Two valid program-changing patches against the same base race; either may win. */
static void schedule_race(const char *dir, bool b_first)
{
    host_t h;
    paused41(&h, dir);
    char a[2048], b[2048];
    patch_req(a, sizeof(a), "A", "rpc_counter_a3", IR_A3, IR_C1, 0, 200, NULL);
    patch_req(b, sizeof(b), "B", "cell_counter_v2", IR_C2, IR_C1, 0, 200, NULL);
    client_t ca = cl_open(h.socket), cb = cl_open(h.socket);
    cl_sends(b_first ? &cb : &ca, b_first ? b : a);
    cl_sends(b_first ? &ca : &cb, b_first ? a : b);
    reply_t ra = cl_reply(&ca), rb = cl_reply(&cb);
    EXPECT(ra, is_str(&ra, "id", "A"));
    EXPECT(rb, is_str(&rb, "id", "B"));
    bool a_won = ok_reply(&ra);
    reply_t *win = a_won ? &ra : &rb, *lose = a_won ? &rb : &ra;
    EXPECT(*win, ok_reply(win) && is_u64(win, "result.old_gen", 1) && is_u64(win, "result.new_gen", 2));
    EXPECT(*lose, err_is(lose, "E_PATCH_STALE_BASE") && is_bool(lose, "error.details.rolled_back", false));
    const char *ir = a_won ? IR_A3 : IR_C2, *lost_ir = a_won ? IR_C2 : IR_A3;
    expect_hash(&h, ir, 2);
    tick(&h, 1);
    CHECK(state_count(&h) == 41 + winner_mult(ir));
    reply_t hr = history(&h);
    CHECK(array_len(&hr, "result.entries") == 3);
    check_entry(&hr, 0, "start", "superseded", 1, IR_C1, NULL);
    check_entry(&hr, 1, "patch", "active", 2, ir, NULL);
    check_entry(&hr, 2, "patch", "rejected", 0, lost_ir, "E_PATCH_STALE_BASE");
    drop(&hr);
    fprintf(stderr, "  rpc: race won by %s\n", a_won ? "A" : "B");
    drop(&ra);
    drop(&rb);
    cl_close(&ca);
    cl_close(&cb);
    shutdown_host(&h);
}

static void test_model_migration_trap(void)
{
    char *dir = new_dir("mig-trap");
    host_t h;
    paused41(&h, dir);
    char req[2048];
    patch_req(req, sizeof(req), "A", "rpc_counter_migspin", IR_MIGSPIN, IR_C1, 1, 60000, NULL);
    client_t c = cl_open(h.socket);
    cl_sends(&c, req);
    wait_ping(&h, 0, 1);
    interrupt_hit(&h);
    reply_t r = cl_reply(&c);
    EXPECT(r, err_is(&r, "E_MIGRATION_TRAP") && is_bool(&r, "error.details.rolled_back", false) &&
              is_str(&r, "error.details.fault.phase", "migrate") &&
              is_str(&r, "error.details.fault.trap", "TRAP_INTERRUPT"));
    drop(&r);
    CHECK(wait_marker(&h, "rpc-migspin", 1));
    patch_req(req, sizeof(req), "B", "cell_counter_v2", IR_C2, IR_C1, 1, 200, NULL);
    cl_sends(&c, req);
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.new_gen", 2));
    drop(&r);
    CHECK(state_count(&h) == 43);
    r = history(&h);
    check_entry(&r, 1, "patch", "rejected", 0, IR_MIGSPIN, "E_MIGRATION_TRAP");
    check_entry(&r, 2, "patch", "active", 2, IR_C2, NULL);
    drop(&r);
    cl_close(&c);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

typedef struct { const char *id, *fixture, *ir; } writer_t;
static const writer_t a_fail = {"A", "rpc_model_a_fail", IR_MODEL_A_FAIL};
static const writer_t b_fail = {"B", "rpc_counter_p999", IR_P999};
static const writer_t a_ok = {"A", "rpc_model_a", IR_MODEL_A};
static const writer_t b_ok = {"B", "cell_counter_v2", IR_C2};

static void probation_queue(const writer_t *first, const writer_t *last)
{
    char *dir = new_dir("probation");
    host_t h;
    paused41(&h, dir);
    char req[2048];
    client_t cf = cl_open(h.socket), cr = cl_open(h.socket), cl = cl_open(h.socket);
    patch_req(req, sizeof(req), first->id, first->fixture, first->ir, IR_C1, 1, 60000, NULL);
    cl_sends(&cf, req);
    if (first == &a_fail) CHECK(wait_marker(&h, "model-a-wrote-999", 1));
    else wait_ping(&h, 0, 1);
    cl_sends(&cr, "{\"v\":1,\"id\":\"R\",\"method\":\"state\"}\n");
    wait_ping(&h, 1, 0);
    patch_req(req, sizeof(req), last->id, last->fixture, last->ir, IR_C1, 1, 200, NULL);
    cl_sends(&cl, req);
    wait_ping(&h, 2, 0);
    interrupt_hit(&h);

    reply_t r = cl_reply(&cf);
    EXPECT(r, is_str(&r, "id", first->id) && err_is(&r, "E_PROBATION_TRAP") &&
              is_bool(&r, "error.details.rolled_back", true) &&
              is_str(&r, "error.details.fault.phase", "probation") &&
              is_str(&r, "error.details.fault.trap", "TRAP_INTERRUPT"));
    drop(&r);
    if (first == &b_fail) CHECK(wait_marker(&h, "rpc-p999", 1));
    r = cl_reply(&cr);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "R") && is_str(&r, "result.type_hash", HS_COUNTER) &&
              is_u64(&r, "result.value.count", 41) && is_u64(&r, "result.value.ticks", 41) &&
              is_u64(&r, "result.value.step_size", 1) && !jget(&r, "result.value.step"));
    drop(&r);
    r = cl_reply(&cl);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", last->id) &&
              is_u64(&r, "result.old_gen", 1) && is_u64(&r, "result.new_gen", 3));
    drop(&r);
    expect_hash(&h, last->ir, 3);
    if (last == &a_ok) {
        r = call(&h, "{\"v\":1,\"method\":\"state\"}");
        EXPECT(r, ok_reply(&r) && is_str(&r, "result.type_hash", HS_MODEL_A) &&
                  is_u64(&r, "result.value.count", 42) && is_u64(&r, "result.value.step", 2));
        drop(&r);
    } else CHECK(state_count(&h) == 43);
    r = history(&h);
    EXPECT(r, array_len(&r, "result.entries") == 3 && is_u64(&r, "result.entries[2].parent_gen", 1));
    check_entry(&r, 0, "start", "superseded", 1, IR_C1, NULL);
    check_entry(&r, 1, "patch", "rolled_back", 2, first->ir, "E_PROBATION_TRAP");
    check_entry(&r, 2, "patch", "active", 3, last->ir, NULL);
    drop(&r);
    cl_close(&cf);
    cl_close(&cr);
    cl_close(&cl);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_model_a_trap(void) { probation_queue(&a_fail, &b_ok); }
static void test_model_b_trap(void) { probation_queue(&b_fail, &a_ok); }

/* B commits first; A then fails its base gate before its migration or probation runs. */
static void schedule_reversed(const char *dir, bool migration)
{
    host_t h;
    paused41(&h, dir);
    const char *fixture = migration ? "rpc_counter_migspin" : "rpc_counter_p999";
    const char *a_ir = migration ? IR_MIGSPIN : IR_P999, *marker = migration ? "rpc-migspin" : "rpc-p999";
    char a[2048], b[2048];
    patch_req(a, sizeof(a), "A", fixture, a_ir, IR_C1, migration ? 0 : 1, 60000, NULL);
    patch_req(b, sizeof(b), "B", "cell_counter_v2", IR_C2, IR_C1, 0, 200, NULL);
    client_t cb = cl_open(h.socket), ca = cl_open(h.socket), cr = cl_open(h.socket);
    reply_t rb = cl_call(&cb, b);
    EXPECT(rb, ok_reply(&rb) && is_str(&rb, "id", "B") && is_u64(&rb, "result.new_gen", 2));
    cl_sends(&ca, a);
    cl_sends(&cr, "{\"v\":1,\"id\":\"R\",\"method\":\"state\"}\n");
    reply_t ra = cl_reply(&ca), rr = cl_reply(&cr);
    EXPECT(ra, err_is(&ra, "E_PATCH_STALE_BASE") && is_str(&ra, "id", "A") &&
                   is_bool(&ra, "error.details.rolled_back", false));
    EXPECT(rr, ok_reply(&rr) && is_str(&rr, "id", "R") && is_u64(&rr, "result.value.count", 41) &&
                   is_str(&rr, "result.type_hash", HS_COUNTER));
    CHECK(markers(&h, marker) == 0); /* A's code never ran */
    drop(&ra);
    drop(&rr);
    drop(&rb);
    expect_hash(&h, IR_C2, 2);
    reply_t hr = history(&h);
    CHECK(array_len(&hr, "result.entries") == 3);
    check_entry(&hr, 0, "start", "superseded", 1, IR_C1, NULL);
    check_entry(&hr, 1, "patch", "active", 2, IR_C2, NULL);
    check_entry(&hr, 2, "patch", "rejected", 0, a_ir, "E_PATCH_STALE_BASE");
    drop(&hr);
    tick(&h, 1);
    CHECK(state_count(&h) == 43);
    cl_close(&ca);
    cl_close(&cb);
    cl_close(&cr);
    shutdown_host(&h);
}

static void test_schedules(void)
{
    char *dir = new_dir("sched");
    schedule_race(dir, false);
    schedule_race(dir, true);
    probation_queue(&b_fail, &b_ok); /* code-only writers, not the model's migrating A */
    schedule_reversed(dir, true);
    schedule_reversed(dir, false);
    CHECK(dir_entries(dir) == 0);
    rmdir(dir);
    free(dir);
}

/* ---- AC5: a request wakes a slow-ticking host at once ---------------------------------- */

static void test_wake(void)
{
    char *dir = new_dir("wake");
    host_t h;
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--tick-ms", "5000"}};
    start(&h, &o);
    call_ok(&h, "ping");
    char req[2048];
    patch_req(req, sizeof(req), "w", "cell_counter_v2", IR_C2, IR_C1, 1, 200, NULL);
    req[strlen(req) - 1] = '\0';
    uint64_t t0 = now_ms();
    reply_t r = call(&h, "%s", req);
    uint64_t elapsed = now_ms() - t0;
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.new_gen", 2));
    drop(&r);
    fprintf(stderr, "  rpc: patch answered in %llu ms with --tick-ms 5000\n", (unsigned long long)elapsed);
    CHECK(elapsed < 1000);
    t0 = now_ms();
    shutdown_host(&h);
    CHECK(now_ms() - t0 < 1000 + 1000); /* shutdown wakes the cell too; exit includes teardown */
    rmdir(dir);
    free(dir);
}

/* ---- AC6/AC7, A27: a busy cell, timeouts, interrupt, vanished clients ------------------------- */

static void test_busy(void)
{
    char *dir = new_dir("busy");
    host_t h;
    spawn_opts_t o = {.cell = "rpc_flock_spin", .dir = dir, .args = {NULL}};
    start(&h, &o);
    wait_ping(&h, 0, 1); /* the first step is spinning */
    reply_t r = call(&h, "{\"v\":1,\"id\":\"p\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "running") && is_str(&r, "result.cell_name", "flock") &&
                  u64_of(&r, "result.step_running_ms") >= 1);
    drop(&r);

    /* A27: a queued mutating request times out and never runs. */
    char req[2048];
    patch_req(req, sizeof(req), "fix", "rpc_flock_fix", IR_FIX, IR_SPIN, 0, 200, ",\"timeout_ms\":200");
    req[strlen(req) - 1] = '\0';
    r = call(&h, "%s", req);
    EXPECT(r, err_is(&r, "E_CELL_BUSY") && is_str(&r, "id", "fix") &&
                  u64_of(&r, "error.details.step_running_ms") >= 200 && is_u64(&r, "error.details.timeout_ms", 200));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"timeout_ms\":50}");
    EXPECT(r, err_is(&r, "E_CELL_BUSY") && is_str(&r, "id", "i"));
    drop(&r);
    call_ok(&h, "ping"); /* still answered */

    /* AC7: a client queues a request without a time limit and disconnects. */
    client_t gone = cl_open(h.socket);
    cl_sends(&gone, "{\"v\":1,\"id\":\"gone\",\"method\":\"inspect\",\"timeout_ms\":0}\n");
    wait_ping(&h, 1, 0);
    cl_close(&gone);
    /* ... and one disconnects in the middle of a line. */
    gone = cl_open(h.socket);
    cl_sends(&gone, "{\"v\":1,\"id\":\"half\",\"meth");
    cl_close(&gone);

    interrupt_hit(&h);
    wait_ping(&h, 0, 0);
    r = call(&h, "{\"v\":1,\"id\":\"i2\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "parked") && is_str(&r, "result.ir_hash", IR_SPIN) &&
                  is_u64(&r, "result.generation", 1) && is_str(&r, "result.last_fault.trap", "TRAP_INTERRUPT") &&
                  is_str(&r, "result.last_fault.phase", "step"));
    drop(&r);
    r = history(&h);
    CHECK(array_len(&r, "result.entries") == 1); /* the timed-out patch left no trace */
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"p2\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "parked") && is_u64(&r, "result.queued", 0));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"nothing\",\"method\":\"interrupt\"}");
    EXPECT(r, ok_reply(&r) && is_bool(&r, "result.interrupted", false));
    drop(&r);

    /* The same patch now commits and resumes the parked cell. */
    r = call(&h, "%s", req);
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.old_gen", 1) && is_u64(&r, "result.new_gen", 2));
    drop(&r);
    uint64_t deadline = now_ms() + WAIT_MS;
    for (;;) {
        r = call(&h, "{\"v\":1,\"id\":\"c\",\"method\":\"state\",\"params\":{\"path\":\"count\"}}");
        EXPECT(r, ok_reply(&r));
        bool counting = u64_of(&r, "result.value") >= 20;
        drop(&r);
        if (counting) break;
        CHECK(now_ms() < deadline);
        pause_ms(5);
    }
    shutdown_host(&h);

    /* A27: a request claimed before its timeout reports its outcome, not E_CELL_BUSY. */
    paused41(&h, dir);
    patch_req(req, sizeof(req), "claimed", "rpc_counter_p999", IR_P999, IR_C1, 1, 60000, ",\"timeout_ms\":1000");
    client_t c1 = cl_open(h.socket);
    cl_sends(&c1, req);
    wait_ping(&h, 0, 1100); /* running longer than its timeout */
    interrupt_hit(&h);
    r = cl_reply(&c1);
    EXPECT(r, err_is(&r, "E_PROBATION_TRAP") && is_str(&r, "id", "claimed") &&
                  is_bool(&r, "error.details.rolled_back", true));
    drop(&r);
    cl_close(&c1);

    /* AC7: the client of a running patch disconnects; the orphaned reply is discarded. */
    patch_req(req, sizeof(req), "orphan", "rpc_counter_p999", IR_P999, IR_C1, 1, 60000, NULL);
    c1 = cl_open(h.socket);
    cl_sends(&c1, req);
    wait_ping(&h, 0, 1);
    cl_close(&c1);
    interrupt_hit(&h);
    wait_ping(&h, 0, 0);
    CHECK(state_count(&h) == 41);
    r = history(&h);
    CHECK(array_len(&r, "result.entries") == 3);
    check_entry(&r, 1, "patch", "rolled_back", 2, IR_P999, "E_PROBATION_TRAP");
    check_entry(&r, 2, "patch", "rolled_back", 3, IR_P999, "E_PROBATION_TRAP");
    drop(&r);
    expect_hash(&h, IR_C1, 1);
    shutdown_host(&h);
    rmdir(dir);
    free(dir);
}

static void test_default_timeout(void)
{
    char *dir = new_dir("timeout");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "rpc_flock_spin", .dir = dir});
    wait_ping(&h, 0, 1);
    uint64_t before = now_ms();
    reply_t r = call(&h, "{\"v\":1,\"id\":\"default\",\"method\":\"state\"}");
    EXPECT(r, err_is(&r, "E_CELL_BUSY") && is_str(&r, "id", "default") &&
                  is_u64(&r, "error.details.timeout_ms", 5000) && now_ms() - before >= 5000);
    drop(&r);
    interrupt_hit(&h);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* ---- WIRE-shutdown and host.update-point -------------------------------------------- */

static int start_step_gate(host_t *h, spawn_opts_t *o)
{
    int gate[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, gate) == 0);
    cloexec(gate[1]);
    o->step_gate_fd = gate[0];
    start(h, o);
    close(gate[0]);
    struct pollfd p = {.fd = gate[1], .events = POLLIN};
    char byte;
    CHECK(poll(&p, 1, WAIT_MS) == 1 && read(gate[1], &byte, 1) == 1 && byte == '?');
    return gate[1];
}

static void test_signal_shutdown(void)
{
    char *dir = new_dir("signal");
    const int signals[] = {SIGTERM, SIGINT};
    for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++) {
        char *store = new_dir("signal-store");
        host_t h;
        spawn_opts_t o = {.cell = "rpc_counter_barrier", .dir = dir,
                          .args = {"--tick-ms", "1", "--store", store, "--checkpoint-every", "0"}};
        int gate = start_step_gate(&h, &o);
        char checkpoints[1024], saved[1024];
        snprintf(checkpoints, sizeof(checkpoints), "%s/checkpoints", store);
        snprintf(saved, sizeof(saved), "%s/saved-checkpoints", store);
        CHECK(rename(checkpoints, saved) == 0);
        wait_ping(&h, 0, 2); /* The next 1 ms tick is due. */
        CHECK(kill(h.pid, signals[i]) == 0);
        call_ok(&h, "ping"); /* The RPC thread processes pending signals before replying to ping. */
        CHECK(write(gate, "+", 1) == 1);
        close(gate);
        reply_t paused = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
        EXPECT(paused, ok_reply(&paused) && is_str(&paused, "result.status", "paused"));
        drop(&paused);
        CHECK(state_count(&h) == 1 && markers(&h, "destroy") == 0);
        CHECK(rename(saved, checkpoints) == 0);
        CHECK(kill(h.pid, signals[i]) == 0);
        CHECK(wait_exit(&h) == 0);
        check_clean(&h);
        CHECK(markers(&h, "barrier-step") == 1);
        CHECK(markers(&h, "destroy") == 1);
        host_free(&h);

        /* Restore the final checkpoint: one completed step, not destroy's count = -1. */
        o = (spawn_opts_t){.cell = "rpc_counter_barrier", .dir = dir,
                           .args = {"--store", store, "--restore", "--paused"}};
        start(&h, &o);
        reply_t r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
        EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "paused") && is_u64(&r, "result.tick", 1));
        drop(&r);
        CHECK(state_count(&h) == 1);
        shutdown_host(&h);
        rm_tree(store);
        free(store);
    }
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_final_checkpoint_exit(void)
{
    char *dir = new_dir("exit"), *store = new_dir("exit-store");
    host_t h;
    spawn_opts_t o = {.cell = "rpc_counter_barrier", .dir = dir,
                      .args = {"--store", store, "--max-ticks", "1", "--checkpoint-every", "0"}};
    int gate = start_step_gate(&h, &o);
    char checkpoints[1024], saved[1024];
    snprintf(checkpoints, sizeof(checkpoints), "%s/checkpoints", store);
    snprintf(saved, sizeof(saved), "%s/saved-checkpoints", store);
    CHECK(rename(checkpoints, saved) == 0);
    CHECK(write(gate, "+", 1) == 1);
    close(gate);
    CHECK(wait_exit(&h) == ZORN_HOST_EXIT_FAULT);
    CHECK(markers(&h, "destroy") == 0 && h.err && strstr(h.err, "E_STORE_WRITE"));
    check_clean(&h);
    host_free(&h);
    rm_tree(store);
    free(store);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_parked_shutdown(void)
{
    char *dir = new_dir("parked");
    host_t h;
    spawn_opts_t o = {.cell = "cell_counter_logtrap", .dir = dir};
    start(&h, &o);
    CHECK(wait_marker(&h, "probation-log", 1));
    reply_t r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "parked") &&
                  is_str(&r, "result.last_fault.phase", "step") &&
                  is_str(&r, "result.last_fault.trap", "TRAP_ASSERT"));
    drop(&r);
    call_ok(&h, "shutdown");
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    CHECK(markers(&h, "destroy") == 0); /* This fixture has a logging destroy hook. */
    host_free(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_update_point(void)
{
    char *dir = new_dir("update-point");
    host_t h;
    spawn_opts_t o = {.cell = "rpc_counter_barrier", .dir = dir,
                      .args = {"--tick-ms", "1", "--max-ticks", "2"}};
    int gate = start_step_gate(&h, &o);
    client_t c = cl_open(h.socket);
    cl_sends(&c, "{\"v\":1,\"id\":\"boundary\",\"method\":\"state\",\"timeout_ms\":0}\n");
    wait_ping(&h, 1, 2); /* Request queued and next tick due while the gate is closed. */
    CHECK(write(gate, "+", 1) == 1);
    close(gate);
    reply_t r = cl_reply(&c);
    /* Mid-step is {count:1,ticks:0}; after the next step both values would be 2. */
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "boundary") &&
                  is_u64(&r, "result.value.count", 1) && is_u64(&r, "result.value.ticks", 1));
    drop(&r);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    CHECK(markers(&h, "barrier-step") == 2);
    host_free(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* Packet order shows overlap even if the request and a step run on different threads. */
typedef struct update_point_probe {
    const char *dir, *socket;
    int gate[2];
} update_point_probe_t;

static void probe_expect(int fd, char marker)
{
    char got;
    CHECK(recv(fd, &got, 1, MSG_TRUNC) == 1 && got == marker);
}

static pthread_t probe_thread(int fd)
{
    pthread_t thread;
    CHECK(recv(fd, &thread, sizeof(thread), MSG_TRUNC) == (ssize_t)sizeof(thread));
    return thread;
}

static void probe_request(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)req;
    const update_point_probe_t *p = user;
    int fd = p->gate[1];
    pthread_t thread = pthread_self();
    CHECK(zorn_host_step_started_ns(host) == 0);
    CHECK(write(fd, "r", 1) == 1);
    CHECK(write(fd, &thread, sizeof(thread)) == (ssize_t)sizeof(thread));
    probe_expect(fd, '+');
    CHECK(zorn_host_step_started_ns(host) == 0);
    CHECK(zorn_host_reply_result(reply));
    CHECK(write(fd, "R", 1) == 1);
}

static void *probe_client(void *arg)
{
    const update_point_probe_t *p = arg;
    int fd = p->gate[0];
    host_t h = {0};
    snprintf(h.socket, sizeof(h.socket), "%s", p->socket);
    pthread_t step_one = probe_thread(fd);
    client_t c = cl_open(h.socket);
    cl_sends(&c, "{\"v\":1,\"id\":\"probe\",\"method\":\"thread_probe\",\"timeout_ms\":0}\n");
    wait_ping(&h, 1, 2); /* Step one is held with the request queued and step two due. */
    CHECK(write(fd, "+", 1) == 1);
    probe_expect(fd, 's');
    probe_expect(fd, 'r');
    pthread_t request = probe_thread(fd);
    CHECK(pthread_equal(step_one, request));

    reply_t r = call(&h, "{\"v\":1,\"id\":\"held\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.step_running_ms", 0));
    drop(&r);
    CHECK(write(fd, "+", 1) == 1);
    probe_expect(fd, 'R');
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "probe"));
    drop(&r);
    cl_close(&c);

    pthread_t step_two = probe_thread(fd);
    CHECK(pthread_equal(request, step_two));
    CHECK(write(fd, "+", 1) == 1);
    probe_expect(fd, 's');
    return NULL;
}

/* Embed the real RPC loop so the test can register its own request method. */
static void *probe_host(void *arg)
{
    update_point_probe_t *p = arg;
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.so_path = fx("rpc_update_point_thread");
    cfg.gen_dir = p->dir;
    cfg.tick_ms = 1;
    cfg.max_ticks = 2;
    zorn_json_t error = {0};
    zorn_host_t *host = zorn_host_create(&cfg, &error);
    if (!host) FAIL("cannot create update-point host: %s", zorn_json_data(&error));
    zorn_json_destroy(&error);
    CHECK(zorn_host_register_method(host, "thread_probe", probe_request, p));
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_rpc_t *rpc = zorn_rpc_start(host, &(zorn_rpc_config_t){.dir = p->dir}, &err);
    if (!rpc) FAIL("cannot start update-point RPC: %s", err.message);
    p->socket = zorn_rpc_socket(rpc);
    pthread_t client;
    CHECK(pthread_create(&client, NULL, probe_client, p) == 0);
    CHECK(zorn_rpc_run(rpc) == 0);
    CHECK(pthread_join(client, NULL) == 0);
    zorn_rpc_stop(rpc);
    zorn_host_destroy(host);
    return NULL;
}

static void open_probe_gate(int gate[2])
{
    CHECK(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, gate) == 0);
    const struct timeval timeout = {.tv_sec = WAIT_MS / 1000, .tv_usec = (WAIT_MS % 1000) * 1000};
    for (size_t i = 0; i < 2; i++)
        CHECK(setsockopt(gate[i], SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == 0);
}

static void test_update_point_thread(void)
{
    char *dir = new_dir("update-point-thread");
    update_point_probe_t p = {.dir = dir};
    open_probe_gate(p.gate);
    char gate_fd[32];
    snprintf(gate_fd, sizeof(gate_fd), "%d", p.gate[1]);
    CHECK(setenv("ZORN_TEST_RPC_PROBE_FD", gate_fd, 1) == 0);
    CHECK(zorn_host_run_cell_thread(0, probe_host, &p, NULL) == 0);
    CHECK(unsetenv("ZORN_TEST_RPC_PROBE_FD") == 0);
    close(p.gate[0]);
    close(p.gate[1]);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* Hold the paused worker without stepping P or changing its state. */
static void model_queue_hold(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    (void)host;
    (void)req;
    const int *gate = user;
    CHECK(write(gate[1], "?", 1) == 1);
    probe_expect(gate[1], '+');
    CHECK(zorn_host_reply_result(reply));
}

typedef struct {
    update_point_probe_t probe;
    bool cancel_a;
} model_queue_t;

static void *model_queue_client(void *arg)
{
    const model_queue_t *q = arg;
    host_t h = {0};
    snprintf(h.socket, sizeof(h.socket), "%s", q->probe.socket);
    tick(&h, 41);
    CHECK(state_count(&h) == 41);

    client_t gate = cl_open(h.socket);
    cl_sends(&gate, "{\"v\":1,\"id\":\"gate\",\"method\":\"hold_queue\",\"timeout_ms\":0}\n");
    probe_expect(q->probe.gate[0], '?');

    char req[2048];
    client_t ca = cl_open(h.socket), cb = cl_open(h.socket), cr = cl_open(h.socket);
    patch_req(req, sizeof(req), a_ok.id, a_ok.fixture, a_ok.ir, IR_C1, 1, 200,
              q->cancel_a ? ",\"timeout_ms\":200" : NULL);
    uint64_t before = now_ms();
    cl_sends(&ca, req);
    reply_t r;
    size_t queued = 0;
    if (q->cancel_a) {
        /* Wait for the cancellation reply while the worker is still held. */
        r = cl_reply(&ca);
        EXPECT(r, err_is(&r, "E_CELL_BUSY") && is_str(&r, "id", "A") &&
                  is_u64(&r, "error.details.timeout_ms", 200) && now_ms() - before >= 200);
        drop(&r);
    } else {
        wait_ping(&h, ++queued, 0);
    }
    patch_req(req, sizeof(req), b_ok.id, b_ok.fixture, b_ok.ir, IR_C1, 1, 200, NULL);
    cl_sends(&cb, req);
    wait_ping(&h, ++queued, 0);
    cl_sends(&cr, "{\"v\":1,\"id\":\"R\",\"method\":\"state\"}\n");
    wait_ping(&h, ++queued, 0);
    CHECK(write(q->probe.gate[0], "+", 1) == 1);

    r = cl_reply(&gate);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "gate"));
    drop(&r);
    if (!q->cancel_a) {
        r = cl_reply(&ca);
        EXPECT(r, ok_reply(&r) && is_str(&r, "id", "A") &&
                  is_u64(&r, "result.old_gen", 1) && is_u64(&r, "result.new_gen", 2) &&
                  is_bool(&r, "result.migrated", true) && is_u64(&r, "result.probation_ticks", 1));
        drop(&r);
    }
    r = cl_reply(&cb);
    EXPECT(r, is_str(&r, "id", "B"));
    if (q->cancel_a) {
        EXPECT(r, ok_reply(&r) && is_u64(&r, "result.old_gen", 1) && is_u64(&r, "result.new_gen", 2) &&
                  is_bool(&r, "result.migrated", false) && is_u64(&r, "result.probation_ticks", 1));
    } else {
        EXPECT(r, err_is(&r, "E_PATCH_STALE_BASE") && is_bool(&r, "error.details.rolled_back", false));
    }
    drop(&r);

    const char *type_hash = q->cancel_a ? HS_COUNTER : HS_MODEL_A;
    r = cl_reply(&cr);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "R") && is_str(&r, "result.type", "CounterState") &&
              is_str(&r, "result.type_hash", type_hash) && is_bool(&r, "result.truncated", false));
    const zorn_json_value_t *root = jget(&r, "result.value");
    EXPECT(r, zorn_json_kind(root) == ZORN_JSON_OBJECT);
    size_t fields = 0;
    for (const zorn_json_value_t *f = zorn_json_first(root); f; f = zorn_json_next(root, f)) fields++;
    if (q->cancel_a) {
        double dt;
        EXPECT(r, fields == 4 && is_u64(&r, "result.value.count", 43) &&
                  is_u64(&r, "result.value.ticks", 42) && is_u64(&r, "result.value.step_size", 1) &&
                  zorn_json_get_f64(jget(&r, "result.value.last_dt"), &dt));
    } else {
        EXPECT(r, fields == 2 && is_u64(&r, "result.value.count", 42) && is_u64(&r, "result.value.step", 2));
    }
    drop(&r);

    const writer_t *winner = q->cancel_a ? &b_ok : &a_ok;
    expect_hash(&h, winner->ir, 2);
    r = history(&h);
    EXPECT(r, array_len(&r, "result.entries") == (q->cancel_a ? 2u : 3u) &&
              is_u64(&r, "result.entries[1].parent_gen", 1) &&
              is_str(&r, "result.entries[1].state_type_hash", type_hash));
    check_entry(&r, 0, "start", "superseded", 1, IR_C1, NULL);
    check_entry(&r, 1, "patch", "active", 2, winner->ir, NULL);
    if (!q->cancel_a) {
        check_entry(&r, 2, "patch", "rejected", 0, b_ok.ir, "E_PATCH_STALE_BASE");
        EXPECT(r, is_u64(&r, "result.entries[2].parent_gen", 2) &&
                  is_bool(&r, "result.entries[2].migrated", false));
    }
    drop(&r);
    cl_close(&ca);
    cl_close(&cb);
    cl_close(&cr);
    cl_close(&gate);
    call_ok(&h, "shutdown");
    return NULL;
}

static void *model_queue_host(void *arg)
{
    model_queue_t *q = arg;
    zorn_host_config_t cfg;
    zorn_host_config_init(&cfg);
    cfg.so_path = fx("cell_counter_v1");
    cfg.gen_dir = q->probe.dir;
    cfg.start_paused = true;
    zorn_json_t error = {0};
    zorn_host_t *host = zorn_host_create(&cfg, &error);
    if (!host) FAIL("cannot create queue model host: %s", zorn_json_data(&error));
    zorn_json_destroy(&error);
    CHECK(zorn_host_register_method(host, "hold_queue", model_queue_hold, q->probe.gate));
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_rpc_t *rpc = zorn_rpc_start(host, &(zorn_rpc_config_t){.dir = q->probe.dir}, &err);
    if (!rpc) FAIL("cannot start queue model RPC: %s", err.message);
    q->probe.socket = zorn_rpc_socket(rpc);
    pthread_t client;
    CHECK(pthread_create(&client, NULL, model_queue_client, q) == 0);
    CHECK(zorn_rpc_run(rpc) == 0);
    CHECK(pthread_join(client, NULL) == 0);
    zorn_rpc_stop(rpc);
    zorn_host_destroy(host);
    return NULL;
}

static void replay_model_queue(bool cancel_a)
{
    char *dir = new_dir("model-queue");
    model_queue_t q = {.probe.dir = dir, .cancel_a = cancel_a};
    open_probe_gate(q.probe.gate);
    CHECK(zorn_host_run_cell_thread(0, model_queue_host, &q, NULL) == 0);
    close(q.probe.gate[0]);
    close(q.probe.gate[1]);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_model_a_b_r(void) { replay_model_queue(false); }
static void test_model_a_timeout_b_r(void) { replay_model_queue(true); }

/* ---- AC8: orderly exits leave nothing behind ------------------------------------------------ */

static void test_exits(void)
{
    char *dir = new_dir("exit");
    host_t h;
    static const int signals[] = {SIGTERM, SIGINT};
    for (int i = 0; i < 2; i++) {
        spawn_opts_t o = {.cell = "cell_counter_log", .dir = dir, .args = {NULL}};
        start(&h, &o);
        call_ok(&h, "ping");
        CHECK(kill(h.pid, signals[i]) == 0);
        CHECK(wait_exit(&h) == 0);
        check_clean(&h);
        CHECK(markers(&h, "destroy") == 1); /* the destroy hook ran */
        host_free(&h);
    }

    /* --max-ticks: observe exact steps while paused, then the last tick ends the process. */
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused", "--max-ticks", "3"}};
    start(&h, &o);
    tick(&h, 2);
    CHECK(state_count(&h) == 2);
    client_t c = cl_open(h.socket);
    reply_t r = cl_call(&c, "{\"v\":1,\"id\":\"last\",\"method\":\"tick\"}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.tick", 3));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    host_free(&h);

    /* A paused batch longer than --max-ticks stops at the limit: three steps, three step log
       effects, no fourth, then the orderly shutdown runs destroy (tk-18a66f). */
    int gate[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, gate) == 0);
    cloexec(gate[1]);
    spawn_opts_t over = {.cell = "rpc_counter_barrier", .dir = dir, .step_gate_fd = gate[0],
                         .args = {"--paused", "--max-ticks", "3"}};
    start(&h, &over);
    close(gate[0]);
    c = cl_open(h.socket);
    cl_sends(&c, "{\"v\":1,\"id\":\"over\",\"method\":\"tick\",\"params\":{\"count\":5}}\n");
    struct pollfd p = {.fd = gate[1], .events = POLLIN};
    char byte;
    CHECK(poll(&p, 1, WAIT_MS) == 1 && read(gate[1], &byte, 1) == 1 && byte == '?'); /* step one */
    CHECK(write(gate[1], "+", 1) == 1);
    close(gate[1]);
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.ticks_run", 3) && is_u64(&r, "result.tick", 3));
    EXPECT(r, is_str(&r, "result.status", "paused"));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    CHECK(markers(&h, "barrier-step") == 3);
    CHECK(markers(&h, "destroy") == 1);
    host_free(&h);

    spawn_opts_t run = {.cell = "cell_counter_v1", .dir = dir, .args = {"--tick-ms", "1", "--max-ticks", "5"}};
    start(&h, &run);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    host_free(&h);

    /* --on-fault exit: status 1, still cleaned up. */
    spawn_opts_t fault = {.cell = "cell_flock_ptrap", .dir = dir, .args = {"--on-fault", "exit"}};
    start(&h, &fault);
    CHECK(wait_exit(&h) == 1);
    check_clean(&h);
    host_free(&h);

    /* Requests still queued at shutdown get E_SHUTTING_DOWN. */
    spawn_opts_t spin = {.cell = "rpc_flock_spin", .dir = dir, .args = {NULL}};
    start(&h, &spin);
    wait_ping(&h, 0, 1);
    client_t c1 = cl_open(h.socket), c2 = cl_open(h.socket), c3 = cl_open(h.socket);
    cl_sends(&c1, "{\"v\":1,\"id\":\"stop\",\"method\":\"shutdown\",\"timeout_ms\":0}\n");
    wait_ping(&h, 1, 0);
    cl_sends(&c2, "{\"v\":1,\"id\":\"late\",\"method\":\"inspect\",\"timeout_ms\":0}\n");
    cl_sends(&c3, "{\"v\":1,\"id\":\"later\",\"method\":\"state\",\"timeout_ms\":0}\n");
    wait_ping(&h, 3, 0);
    interrupt_hit(&h);
    r = cl_reply(&c1);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "stop"));
    drop(&r);
    r = cl_reply(&c2);
    EXPECT(r, err_is(&r, "E_SHUTTING_DOWN") && is_str(&r, "id", "late"));
    drop(&r);
    r = cl_reply(&c3);
    EXPECT(r, err_is(&r, "E_SHUTTING_DOWN") && is_str(&r, "id", "later"));
    drop(&r);
    cl_close(&c1);
    cl_close(&c2);
    cl_close(&c3);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    host_free(&h);

    /* A second SIGTERM interrupts a step that never reaches an update point. */
    start(&h, &spin);
    wait_ping(&h, 0, 1);
    CHECK(kill(h.pid, SIGTERM) == 0);
    /* The RPC thread still answers while the step spins, and its reply implies that the first
     * signal was counted, so the second one cannot merge with it while it is pending. */
    call_ok(&h, "ping");
    CHECK(kill(h.pid, SIGTERM) == 0);
    CHECK(wait_exit(&h) == 0);
    check_clean(&h);
    host_free(&h);
    CHECK(dir_entries(dir) == 0);
    rmdir(dir);
    free(dir);
}

/* ---- AC2: start-up refusals ------------------------------------------------------------------ */

static void start_fails(const spawn_opts_t *o, int status, const char *code, const char *reason)
{
    host_t h;
    spawn(&h, o);
    CHECK(!wait_ready(&h));
    int got = wait_exit(&h);
    if (got != status) FAIL("host exited %d, expected %d: %s", got, status, h.err ? h.err : "");
    reply_t r = startup_error(&h);
    EXPECT(r, is_str(&r, "error.code", code));
    if (reason) EXPECT(r, is_str(&r, "error.details.reason", reason));
    drop(&r);
    host_free(&h);
}

static client_t start_managed(host_t *h, spawn_opts_t *o)
{
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    cloexec(pair[1]);
    o->control_fd = pair[0];
    start(h, o);
    close(pair[0]);
    CHECK(fcntl(pair[1], F_SETFL, O_NONBLOCK) == 0);
    return (client_t){.fd = pair[1]};
}

static void test_control_fd_invalid(void)
{
    char *dir = new_dir("bad-control");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir};
    int file = open("/dev/null", O_RDWR);
    /* A regular file and a listening Unix stream cannot serve as the peer. */
    FILE *regular = tmpfile();
    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    CHECK(regular && listener >= 0 && file >= 0);
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    snprintf(addr.sun_path + 1, sizeof(addr.sun_path) - 1, "zorn-test-%ld", (long)getpid());
    CHECK(bind(listener, (struct sockaddr *)&addr, sizeof(addr)) == 0 && listen(listener, 1) == 0);
    CHECK(fcntl(fileno(regular), F_SETFD, 0) == 0);
    const int fds[] = {fileno(regular), listener};
    for (size_t i = 0; i < sizeof(fds) / sizeof(fds[0]); i++) {
        o.control_fd = fds[i];
        start_fails(&o, 1, "E_INIT_FAILED", "invalid_control_fd");
        CHECK(dir_entries(dir) == 0);
    }
    int abandoned[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, abandoned) == 0);
    close(abandoned[1]);
    o.control_fd = abandoned[0];
    start_fails(&o, 1, "E_INIT_FAILED", "invalid_control_fd");
    CHECK(dir_entries(dir) == 0);
    close(abandoned[0]);
    cloexec(file); /* The number is valid in this process, but closed on exec. */
    char number[32];
    snprintf(number, sizeof(number), "%d", file);
    o = (spawn_opts_t){.cell = o.cell, .dir = dir, .args = {"--control-fd", number}};
    start_fails(&o, 1, "E_INIT_FAILED", "invalid_control_fd");
    CHECK(dir_entries(dir) == 0);
    close(file);
    close(listener);
    fclose(regular);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_control_fd(void)
{
    char *dir = new_dir("managed"), *store = new_dir("managed-store");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--store", store, "--paused"}};
    host_t h;
    client_t c = start_managed(&h, &o);
    CHECK(dir_entries(dir) == 1 && exists(h.gen_dir));
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    int n = snprintf(addr.sun_path, sizeof(addr.sun_path), "%s/counter-%ld.sock", dir, (long)h.pid);
    CHECK(n > 0 && (size_t)n < sizeof(addr.sun_path));
    int stranger = socket(AF_UNIX, SOCK_STREAM, 0);
    CHECK(stranger >= 0);
    CHECK(connect(stranger, (struct sockaddr *)&addr, sizeof(addr)) < 0 && errno == ENOENT);
    close(stranger);

    reply_t r = cl_call(&c, "{\"v\":1,\"id\":\"ping\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "ping") && is_u64(&r, "result.pid", (uint64_t)h.pid));
    drop(&r);
    /* Host-local configuration is standalone-operator only (DESIGN.md §8.2). */
    r = cl_call(&c, "{\"v\":1,\"id\":\"cfg\",\"method\":\"configure\",\"params\":{\"tick_ms\":7}}");
    EXPECT(r, err_is(&r, "E_UNKNOWN_METHOD"));
    drop(&r);
    const char *inspect = "{\"v\":1,\"id\":\"inspect\",\"method\":\"inspect\",\"params\":{\"brief\":true}}";
    r = cl_call(&c, inspect);
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.ir_hash", IR_C1) && is_u64(&r, "result.generation", 1));
    drop(&r);

    char req[2048];
    patch_req(req, sizeof(req), "patch", "cell_counter_v2", IR_C2, IR_C1, 1, 200, NULL);
    cl_sends(&c, req);
    r = cl_reply(&c);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "patch") && is_u64(&r, "result.new_gen", 2));
    drop(&r);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0 && dir_entries(dir) == 0);
    host_free(&h);

    o = (spawn_opts_t){.cell = "cell_counter_v2", .dir = dir, .args = {"--store", store, "--restore", "--paused"}};
    c = start_managed(&h, &o);
    r = cl_call(&c, inspect);
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.ir_hash", IR_C2) && is_u64(&r, "result.generation", 2) &&
              is_u64(&r, "result.tick", 1));
    drop(&r);
    char *oversized = malloc(MIB + 1);
    CHECK(oversized);
    memset(oversized, 'x', MIB + 1);
    CHECK(cl_send(&c, oversized, MIB + 1));
    free(oversized);
    r = cl_reply(&c);
    EXPECT(r, err_is(&r, "E_BAD_REQUEST") && is_u64(&r, "error.details.limit_bytes", MIB));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0 && dir_entries(dir) == 0);
    host_free(&h);
    rm_tree(store);
    CHECK(rmdir(dir) == 0);
    free(store);
    free(dir);
}

static void test_control_fd_inflight(void)
{
    char *dir = new_dir("managed-inflight");
    for (unsigned veto = 0; veto < 2; veto++) {
        char *store = new_dir("inflight-store");
        int gate[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, gate) == 0);
        cloexec(gate[1]);
        spawn_opts_t o = {.cell = "rpc_counter_barrier", .dir = dir, .step_gate_fd = gate[0],
                          .args = {"--paused", "--store", store, "--checkpoint-every", "0"}};
        host_t h;
        client_t c = start_managed(&h, &o);
        close(gate[0]);
        cl_sends(&c, "{\"v\":1,\"id\":\"running\",\"method\":\"tick\",\"params\":{\"count\":1}}\n");
        struct pollfd p = {.fd = gate[1], .events = POLLIN};
        char byte;
        CHECK(poll(&p, 1, WAIT_MS) == 1 && read(gate[1], &byte, 1) == 1 && byte == '?');
        char checkpoints[1024], saved[1024];
        snprintf(checkpoints, sizeof(checkpoints), "%s/checkpoints", store);
        snprintf(saved, sizeof(saved), "%s/saved-checkpoints", store);
        if (veto) CHECK(rename(checkpoints, saved) == 0);

        /* Observe the peer being dropped before permitting the active tick to finish. */
        cl_sends(&c, "{\"v\":1,\"id\":\"abandoned\",\"method\":\"tick\",\"params\":{\"count\":1}}\n");
        CHECK(shutdown(c.fd, SHUT_WR) == 0 && cl_line(&c) == NULL);
        cl_close(&c);
        CHECK(write(gate[1], "+", 1) == 1);
        close(gate[1]);
        CHECK(wait_exit(&h) == (int)veto && dir_entries(dir) == 0);
        CHECK(markers(&h, "barrier-step") == 1 && markers(&h, "destroy") == 1 - veto);
        host_free(&h);

        if (veto) CHECK(rename(saved, checkpoints) == 0);
        o = (spawn_opts_t){.cell = "rpc_counter_barrier", .dir = dir,
                           .args = {"--store", store, "--restore", "--paused"}};
        start(&h, &o);
        CHECK(state_count(&h) == 1 - (int)veto);
        shutdown_host(&h);
        rm_tree(store);
        free(store);
    }
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static bool host_qualified;
static const char *production_host;

static size_t exe_len;

static char *read_all_binary(const char *path)
{
    FILE *f = fopen(path, "rb");
    CHECK(f);
    CHECK(fseek(f, 0, SEEK_END) == 0);
    long n = ftell(f);
    CHECK(n > 0 && fseek(f, 0, SEEK_SET) == 0);
    char *buf = malloc((size_t)n);
    CHECK(buf && fread(buf, 1, (size_t)n, f) == (size_t)n);
    fclose(f);
    exe_len = (size_t)n;
    return buf;
}

/* Flip a byte of the build ID note whose hex text follows "host ". */
static void change_build_id(char *exe, size_t len, const char *record)
{
    const char *hex = strstr(record, "\nhost ");
    CHECK(hex);
    hex += 6;
    unsigned char id[64];
    size_t n = 0;
    while (n < sizeof(id) && sscanf(hex + 2 * n, "%2hhx", &id[n]) == 1) n++;
    CHECK(n >= 8);
    for (size_t i = 0; i + n <= len; i++) {
        if (memcmp(exe + i, id, n) == 0) {
            exe[i] ^= 1;
            return;
        }
    }
    FAIL("build ID not found in the host executable");
}

static char *read_all(const char *path)
{
    FILE *f = fopen(path, "rb");
    CHECK(f);
    static char buf[1 << 16];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    CHECK(!ferror(f) && n < sizeof(buf) - 1);
    fclose(f);
    buf[n] = '\0';
    return strdup(buf);
}

static void test_store_sidecar(void)
{
    char *dir = new_dir("sidecar"), store[] = "zorn-rpc-store-XXXXXX";
    CHECK(mkdtemp(store));
    char *absolute = realpath(store, NULL);
    CHECK(absolute);
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir,
                              .args = {"--paused", "--store", store}});
    reply_t r = read_sidecar(&h);
    EXPECT(r, is_str(&r, "store_dir", absolute));
    drop(&r);
    shutdown_host(&h);
    rm_tree(store);
    CHECK(rmdir(dir) == 0);
    free(absolute);
    free(dir);
}

static void write_all(const char *path, const char *bytes, size_t n, mode_t mode)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, mode);
    CHECK(fd >= 0);
    CHECK(write(fd, bytes, n) == (ssize_t)n);
    CHECK(close(fd) == 0);
}

/* The record with the first line starting with `prefix` replaced (NULL:
 * dropped), or with `line` appended when prefix is NULL. */
static void write_record(const char *path, const char *record, const char *prefix, const char *line)
{
    char out[1 << 16];
    size_t n = 0;
    bool done = false;
    for (const char *p = record; *p;) {
        const char *end = strchr(p, '\n');
        size_t len = end ? (size_t)(end - p) + 1 : strlen(p);
        if (!done && prefix && strncmp(p, prefix, strlen(prefix)) == 0) {
            done = true;
            if (line) n += (size_t)snprintf(out + n, sizeof(out) - n, "%s\n", line);
        } else {
            CHECK(n + len < sizeof(out));
            memcpy(out + n, p, len);
            n += len;
        }
        p += len;
    }
    CHECK(done || !prefix);
    if (!prefix) n += (size_t)snprintf(out + n, sizeof(out) - n, "%s\n", line);
    write_all(path, out, n, 0600);
}

/* The admission check of the production host, on a copy next to an edited
 * record: everything it refuses is refused before a cell is loaded or a
 * socket created. */
static void test_qualification(void)
{
    char *dir = new_dir("unqualified");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir};
    if (!host_qualified) {
        /* Unqualified builds have no record. */
        start_fails(&o, 1, "E_TARGET_UNSUPPORTED", "native_stack_unqualified");
        CHECK(dir_entries(dir) == 0);
        rmdir(dir);
        free(dir);
        return;
    }
    char record_path[1100], copy[1100], copy_record[1200];
    snprintf(record_path, sizeof(record_path), "%s.profile", production_host);
    char *record = read_all(record_path), *exe = read_all_binary(production_host);
    char *bin = new_dir("admission");
    snprintf(copy, sizeof(copy), "%s/zorn-host", bin);
    snprintf(copy_record, sizeof(copy_record), "%s.profile", copy);
    write_all(copy, exe, exe_len, 0700);
    host_bin = copy;

    /* The unchanged copy is admitted: the identity is the build, not the path. */
    write_all(copy_record, record, strlen(record), 0600);
    host_t h;
    start(&h, &o);
    shutdown_host(&h);

    CHECK(unlink(copy_record) == 0);
    start_fails(&o, 1, "E_TARGET_UNSUPPORTED", "native_stack_unqualified");
    static const struct { const char *prefix, *line, *reason; } cases[] = {
        {"host ", "host 0000000000000000000000000000000000000000", "profile_mismatch"},
        {"object libc.so.6 ", "object libc.so.6 0000000000000000000000000000000000000000", "profile_mismatch"},
        {"object libm.so.6 ", NULL, "profile_mismatch"},
        {"service trap ", "service trap 262145", "profile_over_budget"},
        {"service dispatch ", "service dispatch 262145", "profile_over_budget"},
        {"service zorn_log_str ", NULL, "profile_incomplete"},
        {NULL, "service zorn_unknown_service 8", "profile_incomplete"},
        {"limit ", "limit 1048576", "profile_over_budget"},
        {"zorn-host-profile ", "zorn-host-profile 2", "profile_malformed"},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        write_record(copy_record, record, cases[i].prefix, cases[i].line);
        start_fails(&o, 1, "E_TARGET_UNSUPPORTED", cases[i].reason);
        CHECK(dir_entries(dir) == 0);
    }
    /* Every loaded object is pinned, the sanitizer runtimes of an
     * instrumented profile included: another build of any of them is refused. */
    size_t objects = 0;
    for (const char *p = record; (p = strstr(p, "\nobject ")) != NULL; p++) {
        char prefix[300], line[400];
        const char *name = p + 8, *space = strchr(name, ' ');
        CHECK(space && (size_t)(space - name) < 200);
        snprintf(prefix, sizeof(prefix), "object %.*s ", (int)(space - name), name);
        snprintf(line, sizeof(line), "%s%040d", prefix, 0);
        write_record(copy_record, record, prefix, line);
        start_fails(&o, 1, "E_TARGET_UNSUPPORTED", "profile_mismatch");
        CHECK(dir_entries(dir) == 0);
        objects++;
    }
    CHECK(objects >= 3);
    /* Another host build next to the same record. */
    write_all(copy_record, record, strlen(record), 0600);
    change_build_id(exe, exe_len, record);
    write_all(copy, exe, exe_len, 0700);
    start_fails(&o, 1, "E_TARGET_UNSUPPORTED", "profile_mismatch");
    CHECK(dir_entries(dir) == 0);

    host_bin = production_host;
    CHECK(unlink(copy_record) == 0 && unlink(copy) == 0);
    rmdir(bin);
    rmdir(dir);
    free(bin);
    free(dir);
    free(record);
    free(exe);
}

static void test_directory_owner(void)
{
    char *dir = new_dir("owner");
    uid_t other = geteuid() == 0 ? 1 : 0;
    if (chown(dir, other, (gid_t)-1) == 0) {
        start_fails(&(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir},
                    1, "E_INIT_FAILED", "not_owner");
    } else {
        CHECK(errno == EPERM || errno == EINVAL);
        /* An ordinary runner cannot assign a uid. Use an existing foreign
         * private directory if available; exercise only admission, not startup. */
        struct stat st;
        const char *path = "/proc/1/fd";
        if (lstat(path, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid != geteuid() &&
            (st.st_mode & 077) == 0) {
            zorn_host_error_t err;
            zorn_host_error_init(&err);
            CHECK(!zorn_rpc_prepare_dir(path, &err) && strcmp(err.code, "E_INIT_FAILED") == 0 &&
                  strcmp(detail(&err, "reason"), "not_owner") == 0);
        } else {
            fprintf(stderr, "  rpc: SKIP directory owner: need CAP_CHOWN or a visible private /proc/1/fd\n");
        }
    }
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_discovery(void)
{
    char *dir = new_dir("discover");
    int fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    CHECK(fd >= 0 && inotify_add_watch(fd, dir, IN_CREATE | IN_MODIFY | IN_MOVED_TO) >= 0);
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}};
    host_t a, b;
    start(&a, &o);
    start(&b, &o);
    const char *names[] = {strrchr(a.sidecar, '/') + 1, strrchr(b.sidecar, '/') + 1};
    CHECK(strcmp(names[0], names[1]) != 0);
    unsigned moves[2] = {0, 0};
    /* A ready line follows publication. The kernel has already queued the
     * events, so even a short-lived partial write to a final name is visible. */
    _Alignas(struct inotify_event) char buf[4096];
    ssize_t n;
    while ((n = read(fd, buf, sizeof(buf))) > 0) {
        for (size_t i = 0; i < (size_t)n;) {
            const struct inotify_event *e = (const struct inotify_event *)(buf + i);
            CHECK(!(e->mask & IN_Q_OVERFLOW));
            for (size_t j = 0; e->len && j < 2; j++) {
                if (strcmp(e->name, names[j]) != 0) continue;
                CHECK(e->mask & IN_MOVED_TO);
                moves[j]++;
            }
            i += sizeof(*e) + e->len;
        }
    }
    CHECK(n == -1 && errno == EAGAIN && moves[0] == 1 && moves[1] == 1);
    close(fd);
    tick(&a, 2);
    CHECK(state_count(&a) == 2 && state_count(&b) == 0);
    shutdown_host(&a);
    CHECK(exists(b.sidecar) && exists(b.gen_dir));
    tick(&b, 1);
    CHECK(state_count(&b) == 1);
    shutdown_host(&b);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_startup(void)
{
    char *real = new_dir("real"), link_path[600];
    snprintf(link_path, sizeof(link_path), "%s/link", tmp_root);
    CHECK(symlink(real, link_path) == 0);
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = link_path, .args = {"--paused"}};
    start_fails(&o, 1, "E_INIT_FAILED", "symlink");
    CHECK(dir_entries(real) == 0);
    CHECK(unlink(link_path) == 0);

    CHECK(chmod(real, 0755) == 0);
    o.dir = real;
    start_fails(&o, 1, "E_INIT_FAILED", "permissions");
    CHECK(chmod(real, 0700) == 0);

    char missing[600];
    snprintf(missing, sizeof(missing), "%s/no/such", tmp_root);
    o.dir = missing;
    start_fails(&o, 1, "E_INIT_FAILED", "mkdir_failed");

    /* The cell's own failures leave nothing behind either. */
    o.dir = real;
    o.cell = "cell_counter_inittrap";
    start_fails(&o, 1, "E_INIT_FAILED", NULL);
    o.cell = "/nonexistent/cell.so";
    host_t h;
    spawn(&h, &o);
    CHECK(!wait_ready(&h));
    CHECK(wait_exit(&h) == 1);
    reply_t r = startup_error(&h);
    drop(&r);
    host_free(&h);
    CHECK(dir_entries(real) == 0);

    /* init succeeds with step_size 1; the division traps in the initial invariant. */
    o.cell = "cell_counter_invtrap";
    spawn(&h, &o);
    CHECK(!wait_ready(&h));
    CHECK(wait_exit(&h) == 1);
    r = startup_error(&h);
    EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED") &&
              is_str(&r, "error.details.fault.phase", "init") &&
              is_str(&r, "error.details.fault.kind", "invariant") &&
              is_str(&r, "error.details.fault.trap", "TRAP_DIV_ZERO"));
    EXPECT(r, is_str(&r, "error.details.fault.function", "counter.invariant") &&
              is_u64(&r, "error.details.fault.line", 3) && is_u64(&r, "error.details.fault.column", 16) &&
              is_str(&r, "error.details.fault.expr", "100 / (state.step_size - 1)"));
    drop(&r);
    host_free(&h);
    CHECK(dir_entries(real) == 0);

    o.cell = "cell_counter_v1";
    start(&h, &o);
    expect_hash(&h, IR_C1, 1);
    CHECK(state_count(&h) == 0);
    shutdown_host(&h);

    /* Socket paths of 108 bytes are refused before bind; 107 bytes work. */
    spawn_opts_t lo = {.cell = "cell_counter_v1", .sock_len = 108, .args = {"--paused"}};
    char probe[512];
    if (!long_dir(probe, sizeof(probe), 9999999, 108)) {
        fprintf(stderr, "  rpc: SKIP 107/108-byte socket paths: TMPDIR is too long\n");
    } else {
        spawn(&h, &lo);
        CHECK(!wait_ready(&h));
        CHECK(wait_exit(&h) == 1);
        r = startup_error(&h);
        EXPECT(r, is_str(&r, "error.code", "E_INIT_FAILED") &&
                      is_str(&r, "error.details.reason", "socket_path_too_long") &&
                      is_u64(&r, "error.details.bytes", 108) && is_u64(&r, "error.details.max_bytes", 107));
        drop(&r);
        CHECK(dir_entries(h.dir) == 0); /* the generation directory is gone too */
        rmdir(h.dir);
        host_free(&h);
        lo.sock_len = 107;
        start(&h, &lo);
        CHECK(strlen(h.socket) == 107);
        char dir_copy[512];
        snprintf(dir_copy, sizeof(dir_copy), "%s", h.dir);
        shutdown_host(&h);
        rmdir(dir_copy);
    }

    /* ZORN_RUNTIME_DIR applies without --socket-dir. */
    char *envdir = new_dir("env");
    spawn_opts_t eo = {.cell = "cell_counter_v1", .runtime_env = envdir, .args = {"--paused"}};
    start(&h, &eo);
    CHECK(strncmp(h.socket, envdir, strlen(envdir)) == 0);
    shutdown_host(&h);
    rmdir(envdir);
    free(envdir);

    /* Usage errors: exit 2 with E_USAGE. */
    static const char *const usages[][4] = {
        {"--bogus", NULL}, {"--tick-ms", "0", NULL}, {"--tick-ms", NULL}, {"--dt", "sometimes", NULL},
        {"--on-fault", "explode", NULL}, {"--check-invariants", "0", NULL}, {"--socket-dir", "", NULL},
    };
    for (size_t i = 0; i < sizeof(usages) / sizeof(usages[0]); i++) {
        spawn_opts_t uo = {.cell = "cell_counter_v1", .dir = real};
        for (int j = 0; usages[i][j]; j++) uo.args[j] = usages[i][j];
        start_fails(&uo, 2, "E_USAGE", NULL);
    }
    CHECK(dir_entries(real) == 0);
    rmdir(real);
    free(real);
}

/* Flags reach the host configuration. */
static void test_flags(void)
{
    char *dir = new_dir("flags");
    host_t h;
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir,
                      .args = {"--paused", "--tick-ms", "7", "--dt", "measured", "--step-deadline-ms", "123",
                               "--on-fault", "restore", "--check-invariants", "5", "--snapshots", "2",
                               "--mem-limit", "1000000", "--grant", "clock,log", "--request-timeout-ms", "250"}};
    start(&h, &o);
    reply_t r = call(&h, "{\"v\":1,\"id\":\"f\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "paused") && is_u64(&r, "result.timing.tick_ms", 7) &&
                  is_str(&r, "result.timing.dt", "measured") && is_u64(&r, "result.timing.step_deadline_ms", 123) &&
                  is_str(&r, "result.on_fault", "restore") && is_u64(&r, "result.check_invariants", 5) &&
                  is_u64(&r, "result.memory.limit", 1000000) && array_len(&r, "result.caps.granted") == 2 &&
                  is_str(&r, "result.caps.granted[0]", "clock") && is_str(&r, "result.caps.granted[1]", "log") &&
                  array_len(&r, "result.caps.declared") == 0);
    drop(&r);
    shutdown_host(&h);

    spawn_opts_t t = {.cell = "cell_counter_v1", .dir = dir, .args = {"--check-invariants", "tick", "--grant", ""}};
    start(&h, &t);
    r = call(&h, "{\"v\":1,\"id\":\"f\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "running") && is_u64(&r, "result.check_invariants", 1) &&
                  array_len(&r, "result.caps.granted") == 0 && is_str(&r, "result.on_fault", "park"));
    drop(&r);
    shutdown_host(&h);

    /* Without --grant the declared caps are granted; an unknown cap stops the start. */
    spawn_opts_t d = {.cell = "cell_counter_log", .dir = dir, .args = {"--paused"}};
    start(&h, &d);
    r = call(&h, "{\"v\":1,\"id\":\"f\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && array_len(&r, "result.caps.granted") == 1 && is_str(&r, "result.caps.granted[0]", "log"));
    drop(&r);
    shutdown_host(&h);
    spawn_opts_t bad = {.cell = "cell_counter_v1", .dir = dir, .args = {"--grant", "bogus"}};
    start_fails(&bad, 1, "E_BAD_REQUEST", NULL);
    CHECK(dir_entries(dir) == 0);
    rmdir(dir);
    free(dir);
}

/* --print-platform equals print_platform; no cell is loaded. */
static char *run_capture(const char *const argv[], int *status)
{
    int out[2];
    CHECK(pipe(out) == 0);
    pid_t pid = fork();
    CHECK(pid >= 0);
    if (pid == 0) {
        dup2(out[1], 1);
        close(out[0]);
        close(out[1]);
        execv(argv[0], (char *const *)argv);
        _exit(98);
    }
    close(out[1]);
    size_t len = 0, cap = 65536;
    char *buf = malloc(cap);
    CHECK(buf);
    for (;;) {
        if (len + 1 == cap) CHECK((buf = realloc(buf, cap *= 2)));
        ssize_t n = read(out[0], buf + len, cap - len - 1);
        if (n <= 0) break;
        len += (size_t)n;
    }
    buf[len] = '\0';
    close(out[0]);
    int st;
    CHECK(waitpid(pid, &st, 0) == pid);
    *status = WIFEXITED(st) ? WEXITSTATUS(st) : -1;
    return buf;
}

static void test_inspect_source(void)
{
    char *dir = new_dir("source");
    char uploaded[1024], replacement[1024];
    snprintf(uploaded, sizeof(uploaded), "%s/upload.so", dir);
    snprintf(replacement, sizeof(replacement), "%s/replacement.so", dir);
    char *image = read_all_binary(fx("cell_counter_v2"));
    write_all(uploaded, image, exe_len, 0600);
    free(image);
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}});
    reply_t r = call(&h, "{\"v\":1,\"method\":\"patch\",\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"" IR_C2
                         "\",\"base_ir_hash\":\"" IR_C1 "\",\"probation_ticks\":0}}", uploaded);
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.new_gen", 2));
    drop(&r);

    /* Replace the uploaded file as a builder would, without touching the loaded image. */
    image = read_all_binary(fx("cell_flock_v1"));
    write_all(replacement, image, exe_len, 0600);
    free(image);
    CHECK(rename(replacement, uploaded) == 0);

    r = call(&h, "{\"v\":1,\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.generation", 2) &&
              is_str(&r, "result.ir_hash", IR_C2) && !jget(&r, "result.manifest"));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"source\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.format", "zorn") &&
              has_str(&r, "result.text", "cell counter") && is_str(&r, "result.ir_hash", IR_C2));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"source\",\"params\":{\"format\":\"ir\"}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.format", "ir") && is_str(&r, "result.ir_hash", IR_C2) &&
              is_str(&r, "result.text", "{\"cell\":\"counter\",\"ir_hash\":\"" IR_C2 "\"}"));
    drop(&r);
    shutdown_host(&h);
    CHECK(unlink(uploaded) == 0 && rmdir(dir) == 0);
    free(dir);
}

/* The embedded manifest of cell_counter_bigmanifest exceeds one request line;
 * inspect returns it in full, brief omits it, and the request bound stays. */
static void test_inspect_manifest(void)
{
    enum { PAD = 3 * 512 * 1024 }; /* as in fixtures/cell_counter_bigmanifest.c */
    char *dir = new_dir("manifest");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_bigmanifest", .dir = dir, .args = {"--paused"}});
    reply_t r = call(&h, "{\"v\":1,\"id\":\"full\",\"method\":\"inspect\"}");
    EXPECT(r, strlen(r.text) > (size_t)PAD && PAD > MIB);
    const zorn_json_value_t *m = jget(&r, "result.manifest");
    size_t members = 0;
    for (const zorn_json_value_t *c = zorn_json_first(m); c; c = zorn_json_next(m, c)) members++;
    size_t pad_len = 0;
    const char *pad = zorn_json_get_string(&r.doc, jget(&r, "result.manifest.padding"), &pad_len);
    bool all_x = pad && pad_len == PAD;
    for (size_t i = 0; all_x && i < pad_len; i++) all_x = pad[i] == 'x';
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "full") && zorn_json_kind(m) == ZORN_JSON_OBJECT &&
                  members == 6 && is_u64(&r, "result.manifest.abi_version", 1) &&
                  is_str(&r, "result.manifest.cell_name", "counter") &&
                  is_str(&r, "result.manifest.ir_hash", IR_C1) &&
                  is_str(&r, "result.manifest.state_type", "CounterState") &&
                  is_u64(&r, "result.manifest.trap_site_count", 14) && all_x);
    /* Verbatim, although the request parser would reject it for its size alone. */
    char *want = padded("{\"abi_version\":1,\"cell_name\":\"counter\",\"ir_hash\":\"" IR_C1 "\","
                        "\"state_type\":\"CounterState\",\"trap_site_count\":14,\"padding\":\"",
                        "\"}", strlen("{\"abi_version\":1,\"cell_name\":\"counter\",\"ir_hash\":\"" IR_C1
                                       "\",\"state_type\":\"CounterState\",\"trap_site_count\":14,"
                                       "\"padding\":\"\"}") + PAD);
    size_t want_len = strlen(want) - 1;
    want[want_len] = '\0';
    for (char *p = strchr(want, ' '); p && *p == ' '; p++) *p = 'x';
    EXPECT(r, strstr(r.text, want) != NULL);
    zorn_json_doc_t doc = {0};
    zorn_json_error_t err;
    CHECK(want_len > MIB && !zorn_json_parse(&doc, want, want_len, &err) && err.offset == MIB &&
          strcmp(err.message, "input limit exceeded") == 0);
    CHECK(zorn_json_parse_artifact(&doc, want, want_len, &err));
    zorn_json_doc_destroy(&doc);
    free(want);
    drop(&r);

    r = call(&h, "{\"v\":1,\"id\":\"brief\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "brief") && is_str(&r, "result.ir_hash", IR_C1) &&
                  !jget(&r, "result.manifest") && strlen(r.text) < 64 * 1024);
    drop(&r);

    /* The request-line bound is independent of the manifest size. */
    client_t c = cl_open(h.socket);
    char *line = padded("{\"v\":1,\"id\":\"big\",\"method\":\"inspect\"", "}", MIB + 1);
    (void)cl_send(&c, line, MIB + 2); /* the server may close before reading everything */
    r = cl_reply(&c);
    EXPECT(r, err_is(&r, "E_BAD_REQUEST") && is_null(&r, "id") &&
                  is_u64(&r, "error.details.limit_bytes", MIB));
    drop(&r);
    CHECK(cl_line(&c) == NULL);
    cl_close(&c);
    free(line);

    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_state_none(void)
{
    char *dir = new_dir("none");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "rpc_optional", .dir = dir, .args = {"--paused"}});
    client_t c = cl_open(h.socket);
    reply_t r = cl_call(&c, "{\"v\":1,\"id\":\"none\",\"method\":\"state\",\"params\":{\"path\":\"focus.x\"}}");
    EXPECT(r, err_is(&r, "E_PATH_NONE") && is_str(&r, "id", "none") &&
              is_str(&r, "error.details.path", "focus.x") && is_str(&r, "error.details.segment", "x"));
    drop(&r);
    r = cl_call(&c, "{\"v\":1,\"id\":\"option\",\"method\":\"state\",\"params\":{\"path\":\"focus\"}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "option") && is_str(&r, "result.type", "Option<Point>") &&
              jget(&r, "result.value") && is_null(&r, "result.value"));
    drop(&r);
    tick(&h, 1);
    r = cl_call(&c, "{\"v\":1,\"method\":\"state\",\"params\":{\"path\":\"focus.x\"}}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.type", "i64") && is_u64(&r, "result.value", 17));
    drop(&r);
    cl_close(&c);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_tick_rollback(void)
{
    char *dir = new_dir("rollback");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_flock_v1", .dir = dir, .args = {"--paused"}});
    reply_t r = call(&h, "{\"v\":1,\"id\":\"missing\",\"method\":\"rollback\",\"params\":{\"generation\":99}}");
    EXPECT(r, err_is(&r, "E_ROLLBACK_UNAVAILABLE") && is_str(&r, "id", "missing") &&
              is_u64(&r, "error.details.generation", 99));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"patch\",\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"" IR_F2
                 "\",\"base_ir_hash\":\"" IR_F1 "\",\"probation_ticks\":0}}", fx("cell_flock_v2"));
    EXPECT(r, ok_reply(&r) && is_bool(&r, "result.migrated", true));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"incompatible\",\"method\":\"rollback\",\"params\":{\"generation\":1}}");
    EXPECT(r, err_is(&r, "E_ROLLBACK_NEEDS_MIGRATION") && is_str(&r, "id", "incompatible") &&
              is_u64(&r, "error.details.generation", 1));
    drop(&r);
    expect_hash(&h, IR_F2, 2);

    call_ok(&h, "resume");
    r = call(&h, "{\"v\":1,\"id\":\"running\",\"method\":\"tick\"}");
    EXPECT(r, err_is(&r, "E_NOT_PAUSED") && is_str(&r, "id", "running"));
    drop(&r);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

/* DESIGN.md §7.5: resume from a paused cell re-checks invariants even under
 * --check-invariants never. A failure leaves the cell paused at the same tick
 * with no recorded fault (repair and resume: test_host.c test_tick_config). */
static void test_paused_resume(void)
{
    char *dir = new_dir("presume");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_flock_v1", .dir = dir, .args = {"--paused"}});
    reply_t r = call(&h, "{\"v\":1,\"method\":\"patch\",\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"" IR_F9
                         "\",\"base_ir_hash\":\"" IR_F1 "\",\"probation_ticks\":0}}", fx("cell_flock_neg"));
    EXPECT(r, ok_reply(&r));
    drop(&r);
    tick(&h, 1);
    r = call(&h, "{\"v\":1,\"id\":\"res\",\"method\":\"resume\"}");
    EXPECT(r, err_is(&r, "E_INVARIANT_VIOLATION") && is_str(&r, "id", "res") &&
              is_str(&r, "error.details.fault.phase", "resume") &&
              is_str(&r, "error.details.fault.kind", "invariant") &&
              is_str(&r, "error.details.fault.invariant", "state.count >= 0") &&
              is_u64(&r, "error.details.fault.tick", 1));
    drop(&r);
    r = call(&h, "{\"v\":1,\"id\":\"i\",\"method\":\"inspect\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.status", "paused") && is_u64(&r, "result.tick", 1) &&
              is_null(&r, "result.last_fault"));
    drop(&r);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static reply_t call_unit(const host_t *h, const char *method, const char *fixture)
{
    return call(h, "{\"v\":1,\"id\":\"%s\",\"method\":\"%s\",\"params\":"
                   "{\"so_path\":\"%s\",\"base_ir_hash\":\"" UNIT_IR2 "\"}}", method, method, fx(fixture));
}

static void test_eval_exec(void)
{
    char *dir = new_dir("unit");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "unit_cell", .dir = dir, .args = {"--paused", "--grant", "log"}});
    reply_t r = call(&h, "{\"v\":1,\"method\":\"patch\",\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"" UNIT_IR2
                         "\",\"base_ir_hash\":\"" UNIT_IR1 "\",\"probation_ticks\":0}}", fx("unit_cell_next"));
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.new_gen", 2));
    drop(&r);
    r = call_unit(&h, "eval", "unit_eval");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "eval") && is_str(&r, "result.type_hash", UNIT_RESULT) &&
              is_u64(&r, "result.value.some.some", 4));
    drop(&r);
    r = call_unit(&h, "exec", "unit_exec");
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "exec") && is_str(&r, "result.type", "usize") &&
              is_u64(&r, "result.value", 9));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"state\",\"params\":{\"path\":\"amount\"}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.value", 8));
    drop(&r);

    tick(&h, 1); /* Both unit fixtures trap when amount is 1 mod 4. */
    r = call_unit(&h, "eval", "unit_eval");
    EXPECT(r, err_is(&r, "E_EVAL_TRAP") && is_str(&r, "id", "eval") &&
              is_str(&r, "error.details.fault.trap", "TRAP_ASSERT"));
    drop(&r);
    r = call_unit(&h, "exec", "unit_exec");
    EXPECT(r, err_is(&r, "E_EXEC_TRAP") && is_str(&r, "id", "exec") &&
              is_str(&r, "error.details.fault.trap", "TRAP_ASSERT") && is_bool(&r, "error.details.restored", true));
    drop(&r);
    r = call(&h, "{\"v\":1,\"method\":\"state\",\"params\":{\"path\":\"amount\"}}");
    EXPECT(r, ok_reply(&r) && is_u64(&r, "result.value", 9));
    drop(&r);
    shutdown_host(&h);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void test_checkpoint(void)
{
    char *dir = new_dir("ckpt"), *store = new_dir("ckpt-store");
    host_t h;
    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}});
    const char *request = "{\"v\":1,\"id\":\"save\",\"method\":\"checkpoint\"}";
    reply_t r = call(&h, "%s", request);
    EXPECT(r, err_is(&r, "E_NO_STORE") && is_str(&r, "id", "save"));
    drop(&r);
    shutdown_host(&h);

    start(&h, &(spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .args = {"--paused", "--store", store}});
    tick(&h, 3);
    char checkpoints[1024];
    snprintf(checkpoints, sizeof(checkpoints), "%s/checkpoints/", store);
    size_t before = dir_entries(checkpoints);
    r = call(&h, "%s", request);
    EXPECT(r, ok_reply(&r) && is_str(&r, "id", "save") && is_u64(&r, "result.tick", 3));
    const char *path = zorn_json_get_string(&r.doc, jget(&r, "result.path"), NULL);
    struct stat st;
    EXPECT(r, path && strncmp(path, checkpoints, strlen(checkpoints)) == 0 &&
              stat(path, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 &&
              is_u64(&r, "result.bytes", (uint64_t)st.st_size));
    CHECK(dir_entries(checkpoints) == before + 1);
    drop(&r);
    shutdown_host(&h);
    rm_tree(store);
    CHECK(rmdir(dir) == 0);
    free(store);
    free(dir);
}

/* ---- Managed wire 3 (zorn_transfer.h, DESIGN.md §8.5.1 A87) ------------------------- */

#define IR_U8 H64("c1e2c1e2") /* rpc_counter_utf8: base C1, multibyte UTF-8 canonical source */
#define PROPOSAL H64("0123abcd")

static reply_t w3(client_t *c, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static reply_t w3(client_t *c, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    CHECK(n > 0);
    char *req = malloc((size_t)n + 2);
    CHECK(req);
    va_start(ap, fmt);
    vsnprintf(req, (size_t)n + 1, fmt, ap);
    va_end(ap);
    req[n] = '\n';
    CHECK(cl_send(c, req, (size_t)n + 1));
    free(req);
    return cl_reply(c);
}

static bool ok3(const reply_t *r)
{
    return is_u64(r, "v", 3) && is_bool(r, "ok", true) && jget(r, "result");
}

static bool err3(const reply_t *r, const char *code)
{
    return is_u64(r, "v", 3) && is_bool(r, "ok", false) && is_str(r, "error.code", code) &&
           zorn_json_kind(jget(r, "error.details")) == ZORN_JSON_OBJECT;
}

static bool tstate(const reply_t *r, const char *reason)
{
    return err3(r, "E_TRANSFER_STATE") && is_str(r, "error.details.reason", reason);
}

static bool tinvalid(const reply_t *r, const char *reason)
{
    return err3(r, "E_TRANSFER_INVALID") && is_str(r, "error.details.reason", reason);
}

static bool supported(const reply_t *r, uint32_t v, const uint32_t *want, size_t n)
{
    if (!(is_u64(r, "v", v) && is_bool(r, "ok", false) && is_str(r, "error.code", "E_PROTOCOL_VERSION"))) return false;
    if (array_len(r, "error.details.supported") != n) return false;
    for (size_t i = 0; i < n; i++) {
        char path[64];
        snprintf(path, sizeof(path), "error.details.supported[%zu]", i);
        if (!is_u64(r, path, want[i])) return false;
    }
    return true;
}

static void negotiate3(client_t *c)
{
    reply_t r = cl_call(c, "{\"v\":2,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":[3]}}");
    EXPECT(r, is_u64(&r, "v", 2) && is_bool(&r, "ok", true) && is_str(&r, "id", "n") && is_u64(&r, "result.version", 3));
    drop(&r);
}

static void sha_of(const void *p, size_t n, char hex[65])
{
    zorn_sha256_t s;
    unsigned char d[32];
    zorn_sha256_init(&s);
    zorn_sha256_update(&s, p, n);
    zorn_sha256_final(&s, d);
    zorn_sha256_hex(d, hex);
}

static char *b64(const unsigned char *p, size_t n)
{
    static const char a[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    char *o = malloc(4 * ((n + 2) / 3) + 1);
    CHECK(o);
    size_t k = 0;
    for (size_t i = 0; i < n; i += 3) {
        uint32_t w = (uint32_t)p[i] << 16 | (i + 1 < n ? (uint32_t)p[i + 1] << 8 : 0) | (i + 2 < n ? p[i + 2] : 0);
        o[k++] = a[w >> 18 & 63];
        o[k++] = a[w >> 12 & 63];
        o[k++] = i + 1 < n ? a[w >> 6 & 63] : '=';
        o[k++] = i + 2 < n ? a[w & 63] : '=';
    }
    o[k] = '\0';
    return o;
}

/* Lenient decoder for replies (the host's own output). */
static size_t unb64(const char *s, unsigned char *out)
{
    size_t n = 0, bits = 0;
    uint32_t acc = 0;
    for (; *s && *s != '='; s++) {
        const char *a = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        const char *q = strchr(a, *s);
        CHECK(q);
        acc = acc << 6 | (uint32_t)(q - a);
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out[n++] = (unsigned char)(acc >> bits & 0xff);
        }
    }
    return n;
}

static unsigned char *slurp(const char *path, size_t *n)
{
    FILE *f = fopen(path, "rb");
    CHECK(f);
    CHECK(fseek(f, 0, SEEK_END) == 0);
    long len = ftell(f);
    CHECK(len >= 0 && fseek(f, 0, SEEK_SET) == 0);
    unsigned char *p = malloc((size_t)len + 1);
    CHECK(p && fread(p, 1, (size_t)len, f) == (size_t)len);
    fclose(f);
    *n = (size_t)len;
    return p;
}

static reply_t put_raw(client_t *c, const char *xid, uint64_t off, uint64_t len, const char *hex, const char *data)
{
    return w3(c,
              "{\"v\":3,\"id\":\"pc\",\"method\":\"put_chunk\",\"params\":{\"transfer_id\":\"%s\",\"chunk\":"
              "{\"offset\":%llu,\"length\":%llu,\"sha256\":\"%s\",\"data\":\"%s\"}}}",
              xid, (unsigned long long)off, (unsigned long long)len, hex, data);
}

static reply_t put_chunk(client_t *c, const char *xid, uint64_t off, const unsigned char *p, size_t n)
{
    char hex[65];
    sha_of(p, n, hex);
    char *data = b64(p, n);
    reply_t r = put_raw(c, xid, off, n, hex, data);
    free(data);
    return r;
}

static reply_t xcall(client_t *c, const char *method, const char *xid)
{
    return w3(c, "{\"v\":3,\"id\":\"x\",\"method\":\"%s\",\"params\":{\"transfer_id\":\"%s\"}}", method, xid);
}

static reply_t code_open_n(client_t *c, uint64_t n, const char *hex)
{
    return w3(c, "{\"v\":3,\"id\":\"o\",\"method\":\"code_open\",\"params\":{\"artifact\":{\"length\":%llu,"
                 "\"sha256\":\"%s\"}}}", (unsigned long long)n, hex);
}

static void take_xid(reply_t *r, char xid[33])
{
    EXPECT(*r, ok3(r));
    const char *x = zorn_json_get_string(&r->doc, jget(r, "result.transfer_id"), NULL);
    EXPECT(*r, x && strlen(x) == 32 && strspn(x, "0123456789abcdef") == 32);
    memcpy(xid, x, 33);
    drop(r);
}

static void code_open(client_t *c, const unsigned char *p, size_t n, const char *declared, char xid[33])
{
    char hex[65];
    sha_of(p, n, hex);
    reply_t r = code_open_n(c, n, declared ? declared : hex);
    take_xid(&r, xid);
}

static void upload(client_t *c, const char *xid, const unsigned char *p, size_t n, size_t from)
{
    for (size_t off = from; off < n; off += 65536) {
        size_t len = n - off < 65536 ? n - off : 65536;
        reply_t r = put_chunk(c, xid, off, p + off, len);
        EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", off + len));
        drop(&r);
    }
}

/* A sealed upload of a fixture's bytes. */
static void sealed_fixture(client_t *c, const char *fixture, char xid[33])
{
    size_t n;
    unsigned char *so = slurp(fx(fixture), &n);
    code_open(c, so, n, NULL, xid);
    upload(c, xid, so, n, 0);
    reply_t r = xcall(c, "put_seal", xid);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.artifact.length", n));
    drop(&r);
    free(so);
}

static size_t xfer_files(const char *gen_dir)
{
    DIR *d = opendir(gen_dir);
    CHECK(d);
    size_t n = 0;
    for (struct dirent *e; (e = readdir(d));) n += strncmp(e->d_name, "xfer-", 5) == 0;
    closedir(d);
    return n;
}

static client_t spawn_managed(host_t *h, spawn_opts_t *o)
{
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    cloexec(pair[1]);
    o->control_fd = pair[0];
    spawn(h, o);
    close(pair[0]);
    CHECK(fcntl(pair[1], F_SETFL, O_NONBLOCK) == 0);
    return (client_t){.fd = pair[1]};
}

/* The host closes the stream after the last reply and exits. */
static void expect_closed(host_t *h, client_t *c, int status)
{
    CHECK(cl_line(c) == NULL);
    cl_close(c);
    int got = wait_exit(h);
    if (got != status) FAIL("host exited %d, expected %d: %s", got, status, h->err ? h->err : "");
    host_free(h);
}

static void test_wire3_negotiate(void)
{
    static const uint32_t s3[] = {3}, s21[] = {2, 1};
    char *dir = new_dir("w3n"), *store = new_dir("w3n-store");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--store", store, "--paused"}};
    host_t h;
    client_t c = start_managed(&h, &o);
    /* Malformed offers keep the stream undecided. */
    const char *bad_offers[] = {"[]", "[3,3]", "[0]", "[4294967296]", "[\"3\"]", "3"};
    for (size_t i = 0; i < sizeof(bad_offers) / sizeof(bad_offers[0]); i++) {
        reply_t r = w3(&c, "{\"v\":2,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":%s}}", bad_offers[i]);
        EXPECT(r, is_u64(&r, "v", 2) && is_bool(&r, "ok", false) && is_str(&r, "error.code", "E_BAD_REQUEST"));
        drop(&r);
    }
    reply_t r = w3(&c, "{\"v\":2,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":[7,3,2]}}");
    EXPECT(r, is_u64(&r, "v", 2) && is_bool(&r, "ok", true) && is_u64(&r, "result.version", 3));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"p.1_-\",\"method\":\"ping\"}");
    EXPECT(r, ok3(&r) && is_str(&r, "id", "p.1_-") && is_u64(&r, "result.pid", (uint64_t)h.pid));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok3(&r) && is_str(&r, "result.ir_hash", IR_C1) && !jget(&r, "result.manifest"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"st\",\"method\":\"state\",\"params\":{\"path\":\"count\"}}");
    EXPECT(r, ok3(&r) && is_u64(&r, "result.value", 0));
    drop(&r);
    /* checkpoint keeps bytes and tick but never discloses the private path. */
    r = w3(&c, "{\"v\":3,\"id\":\"c\",\"method\":\"checkpoint\",\"params\":{}}");
    EXPECT(r, ok3(&r) && u64_of(&r, "result.bytes") > 0 && is_u64(&r, "result.tick", 0) && !jget(&r, "result.path"));
    drop(&r);
    /* Wire 1 forms and other methods do not exist on wire 3. */
    const char *gone[] = {"source", "history", "rollback", "tick", "configure", "eval", "exec", "interrupt", "install_seed"};
    for (size_t i = 0; i < sizeof(gone) / sizeof(gone[0]); i++) {
        r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"%s\",\"params\":{}}", gone[i]);
        EXPECT(r, err3(&r, "E_UNKNOWN_METHOD") && is_str(&r, "error.details.method", gone[i]));
        drop(&r);
    }
    r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"so_path\":\"%s\",\"ir_hash\":\"%s\","
               "\"base_ir_hash\":\"%s\"}}", fx("cell_counter_v2"), IR_C2, IR_C1);
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "unknown_field"));
    drop(&r);
    /* Malformed frames are refused and the stream continues. */
    const char *bad_frames[] = {
        "{\"v\":3,\"id\":\"bad id\",\"method\":\"ping\"}", "{\"v\":3,\"id\":7,\"method\":\"ping\"}",
        "{\"v\":3,\"id\":\"\",\"method\":\"ping\"}", "{\"v\":3,\"method\":\"ping\"}",
        "{\"v\":3,\"id\":\"a\",\"id\":\"b\",\"method\":\"ping\"}", "{\"v\":3,\"id\":\"a\",\"method\":\"ping\",\"x\":1}",
        "{\"v\":3,\"id\":\"a\",\"method\":\"ping\",\"params\":[]}", "{\"v\":3,\"id\":\"a\",\"method\":\"ping\",\"params\":null}",
        "{\"v\":3,\"id\":\"a\",\"method\":\"ping\",\"timeout_ms\":-1}", "{\"v\":3,\"id\":\"a\"}", "[1]", "{not json",
        "{\"v\":3,\"id\":\"np\",\"method\":\"ping\\u0000\"}",
        "{\"v\":3,\"id\":\"ns\",\"method\":\"shutdown\\u0000x\"}",
    };
    for (size_t i = 0; i < sizeof(bad_frames) / sizeof(bad_frames[0]); i++) {
        r = cl_call(&c, bad_frames[i]);
        EXPECT(r, err3(&r, "E_BAD_REQUEST"));
        if (i < 4) EXPECT(r, is_null(&r, "id"));
        drop(&r);
    }
    char long_id[200];
    memset(long_id, 'a', 129);
    long_id[129] = '\0';
    r = w3(&c, "{\"v\":3,\"id\":\"%s\",\"method\":\"ping\"}", long_id);
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_null(&r, "id"));
    drop(&r);
    long_id[128] = '\0';
    r = w3(&c, "{\"v\":3,\"id\":\"%s\",\"method\":\"ping\"}", long_id);
    EXPECT(r, ok3(&r));
    drop(&r);
    /* Another version closes the stream; the managed host then stops. */
    r = cl_call(&c, "{\"v\":1,\"id\":\"old\",\"method\":\"ping\"}");
    EXPECT(r, supported(&r, 3, s3, 1) && is_str(&r, "id", "old"));
    drop(&r);
    expect_closed(&h, &c, 0);

    /* A second negotiation closes the stream. */
    c = start_managed(&h, &o);
    negotiate3(&c);
    r = cl_call(&c, "{\"v\":2,\"id\":\"n2\",\"method\":\"negotiate\",\"params\":{\"versions\":[3]}}");
    EXPECT(r, supported(&r, 3, s3, 1));
    drop(&r);
    expect_closed(&h, &c, 0);
    c = start_managed(&h, &o);
    negotiate3(&c);
    r = cl_call(&c, "{\"v\":3,\"id\":\"n2\",\"method\":\"negotiate\",\"params\":{\"versions\":[3]}}");
    EXPECT(r, supported(&r, 3, s3, 1));
    drop(&r);
    expect_closed(&h, &c, 0);

    /* No common version: E_PROTOCOL_VERSION [3], then close. */
    c = start_managed(&h, &o);
    r = cl_call(&c, "{\"v\":2,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":[2,1]}}");
    EXPECT(r, supported(&r, 2, s3, 1) && is_str(&r, "id", "n"));
    drop(&r);
    expect_closed(&h, &c, 0);

    /* Wire 3 before negotiation. */
    c = start_managed(&h, &o);
    r = cl_call(&c, "{\"v\":3,\"id\":\"early\",\"method\":\"ping\"}");
    EXPECT(r, supported(&r, 2, s21, 2));
    drop(&r);
    expect_closed(&h, &c, 0);

    /* A first ordinary v:1 frame keeps legacy wire 1 for the stream. */
    c = start_managed(&h, &o);
    r = cl_call(&c, "{\"v\":1,\"id\":\"p\",\"method\":\"ping\"}");
    EXPECT(r, ok_reply(&r));
    drop(&r);
    r = cl_call(&c, "{\"v\":2,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":[3]}}");
    EXPECT(r, err_is(&r, "E_BAD_REQUEST"));
    drop(&r);
    r = cl_call(&c, "{\"v\":1,\"id\":\"n\",\"method\":\"negotiate\",\"params\":{\"versions\":[3]}}");
    EXPECT(r, err_is(&r, "E_UNKNOWN_METHOD"));
    drop(&r);
    r = cl_call(&c, "{\"v\":1,\"id\":\"s\",\"method\":\"source\"}");
    EXPECT(r, ok_reply(&r) && is_str(&r, "result.ir_hash", IR_C1) && has_str(&r, "result.text", "CounterState"));
    drop(&r);
    r = cl_call(&c, "{\"v\":1,\"id\":\"c\",\"method\":\"checkpoint\"}");
    EXPECT(r, ok_reply(&r) && jget(&r, "result.path"));
    drop(&r);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0);
    host_free(&h);
    rm_tree(store);
    rm_tree(dir);
    free(store);
    free(dir);
}

static char *read_pinned(client_t *c, const reply_t *open, size_t *len)
{
    const char *xid = zorn_json_get_string(&open->doc, jget(open, "result.transfer_id"), NULL);
    uint64_t n = u64_of(open, "result.artifact.length");
    CHECK(xid && n > 10);
    char *text = malloc(n + 1);
    CHECK(text);
    /* Two chunks in reverse order: any order and any split is allowed. */
    uint64_t half = n / 2 + 1;
    uint64_t parts[2][2] = {{half, n - half}, {0, half}};
    for (int i = 0; i < 2; i++) {
        reply_t r = w3(c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\","
                          "\"offset\":%llu,\"length\":%llu}}", xid, (unsigned long long)parts[i][0],
                       (unsigned long long)parts[i][1]);
        EXPECT(r, ok3(&r) && is_u64(&r, "result.offset", parts[i][0]) && is_u64(&r, "result.length", parts[i][1]));
        const char *data = zorn_json_get_string(&r.doc, jget(&r, "result.data"), NULL);
        CHECK(data && unb64(data, (unsigned char *)text + parts[i][0]) == parts[i][1]);
        char hex[65];
        sha_of(text + parts[i][0], (size_t)parts[i][1], hex);
        EXPECT(r, is_str(&r, "result.sha256", hex));
        drop(&r);
    }
    text[n] = '\0';
    char hex[65];
    sha_of(text, (size_t)n, hex);
    EXPECT(*open, is_str(open, "result.artifact.sha256", hex));
    *len = (size_t)n;
    return text;
}

static void test_wire3_source_patch(void)
{
    char *dir = new_dir("w3s"), *store = new_dir("w3s-store");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--store", store, "--paused", "--grant", "log"}};
    host_t h;
    client_t c = start_managed(&h, &o);
    negotiate3(&c);
    reply_t r = w3(&c, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":{\"x\":1}}");
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "unknown_field"));
    drop(&r);
    const char *bad_source[] = {
        "{\"format\":\"zorn\"}", "{\"format\":\"IR\"}", "{\"format\":null}",
        "{\"format\":1}", "{\"format\":\"ir\\u0000\"}",
        "{\"format\":\"ir\",\"format\":\"ir\"}", "{\"format\":\"ir\",\"x\":1}"
    };
    for (size_t i = 0; i < sizeof(bad_source) / sizeof(bad_source[0]); i++) {
        r = w3(&c, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":%s}", bad_source[i]);
        EXPECT(r, err3(&r, "E_BAD_REQUEST"));
        drop(&r);
    }
    reply_t a = w3(&c, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":{}}");
    EXPECT(a, ok3(&a) && is_str(&a, "result.ir_hash", IR_C1) && array_len(&a, "result.granted") == 1 &&
                  is_str(&a, "result.granted[0]", "log"));
    uint64_t base_commit = u64_of(&a, "result.commit_id");
    CHECK(xfer_files(h.gen_dir) == 1);
    reply_t ir_old = w3(&c, "{\"v\":3,\"id\":\"ir\",\"method\":\"source_open\",\"params\":{\"format\":\"ir\"}}");
    EXPECT(ir_old, ok3(&ir_old) && is_str(&ir_old, "result.ir_hash", IR_C1) &&
                   is_u64(&ir_old, "result.commit_id", base_commit) &&
                   array_len(&ir_old, "result.granted") == 1 && is_str(&ir_old, "result.granted[0]", "log"));
    /* Hand-written fixtures use synthetic IR hashes; the artifact still reports its real digest. */
    CHECK(!is_str(&ir_old, "result.artifact.sha256", IR_C1));

    /* A sealed code upload of the UTF-8 program, patched at the exact base. */
    char up[33];
    sealed_fixture(&c, "rpc_counter_utf8", up);
    r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"transfer_id\":\"%s\",\"proposal_id\":\"%s\","
               "\"base_commit\":%llu,\"base_ir_hash\":\"%s\",\"ir_hash\":\"%s\",\"added_caps\":[]}}",
           up, PROPOSAL, (unsigned long long)base_commit, IR_C1, IR_U8);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.old_gen", 1) && is_u64(&r, "result.new_gen", 2) &&
                  is_bool(&r, "result.migrated", false) && is_u64(&r, "result.probation_ticks", 1));
    uint64_t patched = u64_of(&r, "result.commit_id");
    CHECK(patched > base_commit);
    drop(&r);
    r = xcall(&c, "put_status", up); /* a successful patch consumes the upload */
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    char journal[1024];
    snprintf(journal, sizeof(journal), "%s/journal.ndjson", store);
    char *text = read_all(journal);
    CHECK(strstr(text, "\"note\":\"managed:" PROPOSAL "\""));
    free(text);

    /* The first pin still serves the old program's bytes and metadata. */
    size_t alen, blen;
    char *old = read_pinned(&c, &a, &alen);
    CHECK(strstr(old, "s.count += s.step_size * k;"));
    for (size_t i = 0; i < alen; i++) CHECK((unsigned char)old[i] < 0x80);
    size_t ir_len;
    char *old_ir = read_pinned(&c, &ir_old, &ir_len);
    CHECK(strcmp(old_ir, "{\"cell\":\"counter\",\"ir_hash\":\"" IR_C1 "\"}") == 0);
    free(old_ir);
    const char *ir_xid = zorn_json_get_string(&ir_old.doc, jget(&ir_old, "result.transfer_id"), NULL);
    r = xcall(&c, "transfer_close", ir_xid);
    EXPECT(r, ok3(&r));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\","
               "\"offset\":0,\"length\":1}}", ir_xid);
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"ir\",\"method\":\"source_open\",\"params\":{\"format\":\"ir\"}}");
    EXPECT(r, ok3(&r) && is_str(&r, "result.ir_hash", IR_U8) && is_u64(&r, "result.commit_id", patched));
    char *new_ir = read_pinned(&c, &r, &ir_len);
    CHECK(strcmp(new_ir, "{\"cell\":\"counter\",\"ir_hash\":\"" IR_U8 "\"}") == 0);
    free(new_ir);
    ir_xid = zorn_json_get_string(&r.doc, jget(&r, "result.transfer_id"), NULL);
    reply_t closed = xcall(&c, "transfer_close", ir_xid);
    EXPECT(closed, ok3(&closed));
    drop(&closed);
    drop(&r);
    drop(&ir_old);
    reply_t b = w3(&c, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":{}}");
    EXPECT(b, ok3(&b) && is_str(&b, "result.ir_hash", IR_U8) && is_u64(&b, "result.commit_id", patched));
    char *now = read_pinned(&c, &b, &blen);
    CHECK(blen != alen && strstr(now, "s.step_size * 2;"));
    free(old);

    /* A chunk may split a multibyte scalar: length and digest cover the bytes. */
    const char *euro = strstr(now, "\xe2\x82\xac");
    CHECK(euro);
    uint64_t split = (uint64_t)(euro - now) + 1;
    const char *bxid = zorn_json_get_string(&b.doc, jget(&b, "result.transfer_id"), NULL);
    r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\",\"offset\":%llu,"
               "\"length\":3}}", bxid, (unsigned long long)split);
    unsigned char bytes[8];
    char hex[65];
    sha_of(now + split, 3, hex);
    EXPECT(r, ok3(&r) && is_str(&r, "result.sha256", hex) &&
                  unb64(zorn_json_get_string(&r.doc, jget(&r, "result.data"), NULL), bytes) == 3 &&
                  memcmp(bytes, now + split, 3) == 0 && bytes[0] == 0x82);
    drop(&r);
    free(now);
    /* Ranges and directions. */
    const char *ranges[][2] = {{"0", "0"}, {"0", "65537"}};
    for (size_t i = 0; i < 2; i++) {
        r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\",\"offset\":%s,"
                   "\"length\":%s}}", bxid, ranges[i][0], ranges[i][1]);
        EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "chunk_length"));
        drop(&r);
    }
    r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\",\"offset\":%zu,"
               "\"length\":1}}", bxid, blen);
    EXPECT(r, tstate(&r, "range"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\",\"offset\":1.0,"
               "\"length\":1}}", bxid);
    EXPECT(r, err3(&r, "E_BAD_REQUEST"));
    drop(&r);
    r = xcall(&c, "put_status", bxid);
    EXPECT(r, tstate(&r, "wrong_direction"));
    drop(&r);
    r = xcall(&c, "put_seal", bxid);
    EXPECT(r, tstate(&r, "wrong_direction"));
    drop(&r);
    r = put_raw(&c, bxid, 0, 1, H64("00000000"), "QQ==");
    EXPECT(r, tstate(&r, "wrong_direction"));
    drop(&r);

    /* Stale base commit with the current program hash: refused before any candidate code. */
    char v3[33];
    sealed_fixture(&c, "cell_counter_v3", v3);
    char *before = read_all(journal);
    r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"transfer_id\":\"%s\",\"proposal_id\":\"%s\","
               "\"base_commit\":%llu,\"base_ir_hash\":\"%s\",\"ir_hash\":\"%s\",\"added_caps\":[]}}",
           v3, PROPOSAL, (unsigned long long)base_commit, IR_U8, IR_C3);
    EXPECT(r, err3(&r, "E_PATCH_STALE_BASE") && is_u64(&r, "error.details.base_commit", base_commit) &&
                  is_str(&r, "error.details.base_ir_hash", IR_U8) && is_u64(&r, "error.details.commit_id", patched) &&
                  is_str(&r, "error.details.ir_hash", IR_U8));
    drop(&r);
    /* The current commit with a stale program hash. */
    r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"transfer_id\":\"%s\",\"proposal_id\":\"%s\","
               "\"base_commit\":%llu,\"base_ir_hash\":\"%s\",\"ir_hash\":\"%s\",\"added_caps\":[]}}",
           v3, PROPOSAL, (unsigned long long)patched, IR_C1, IR_C3);
    EXPECT(r, err3(&r, "E_PATCH_STALE_BASE") && is_str(&r, "error.details.base_ir_hash", IR_C1) &&
                  is_u64(&r, "error.details.commit_id", patched));
    drop(&r);
    char *after = read_all(journal);
    CHECK(strcmp(before, after) == 0); /* no attempt record: nothing was loaded */
    free(before);
    free(after);
    r = w3(&c, "{\"v\":3,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, ok3(&r) && is_u64(&r, "result.generation", 2) && is_str(&r, "result.ir_hash", IR_U8));
    drop(&r);
    r = xcall(&c, "put_status", v3); /* a refused patch leaves the upload open */
    EXPECT(r, ok3(&r) && is_bool(&r, "result.sealed", true));
    drop(&r);
    /* Parameter checks: every field, exact types, sorted unique caps. */
    const char *bad_params[] = {
        "\"proposal_id\":\"ABC\",\"base_commit\":1,\"base_ir_hash\":\"" IR_U8 "\",\"ir_hash\":\"" IR_C3 "\",\"added_caps\":[]",
        "\"proposal_id\":\"" PROPOSAL "\",\"base_commit\":-1,\"base_ir_hash\":\"" IR_U8 "\",\"ir_hash\":\"" IR_C3 "\",\"added_caps\":[]",
        "\"proposal_id\":\"" PROPOSAL "\",\"base_commit\":1,\"base_ir_hash\":\"" IR_U8 "\",\"ir_hash\":\"" IR_C3 "\",\"added_caps\":[\"log\",\"log\"]",
        "\"proposal_id\":\"" PROPOSAL "\",\"base_commit\":1,\"base_ir_hash\":\"" IR_U8 "\",\"ir_hash\":\"" IR_C3 "\"",
    };
    for (size_t i = 0; i < sizeof(bad_params) / sizeof(bad_params[0]); i++) {
        r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"transfer_id\":\"%s\",%s}}", v3, bad_params[i]);
        EXPECT(r, err3(&r, "E_BAD_REQUEST"));
        drop(&r);
    }
    /* An unsealed upload cannot be patched. */
    char partial[33];
    code_open(&c, (const unsigned char *)"abc", 3, NULL, partial);
    r = w3(&c, "{\"v\":3,\"id\":\"pa\",\"method\":\"patch\",\"params\":{\"transfer_id\":\"%s\",\"proposal_id\":\"%s\","
               "\"base_commit\":%llu,\"base_ir_hash\":\"%s\",\"ir_hash\":\"%s\",\"added_caps\":[]}}",
           partial, PROPOSAL, (unsigned long long)patched, IR_U8, IR_C3);
    EXPECT(r, tstate(&r, "incomplete") && is_u64(&r, "error.details.next_offset", 0));
    drop(&r);
    drop(&a);
    drop(&b);
    r = w3(&c, "{\"v\":3,\"id\":\"sd\",\"method\":\"shutdown\"}");
    EXPECT(r, ok3(&r));
    drop(&r);
    CHECK(wait_exit(&h) == 0 && dir_entries(dir) == 0); /* staging and pins die with the host */
    cl_close(&c);
    host_free(&h);
    rm_tree(store);
    CHECK(rmdir(dir) == 0);
    free(store);
    free(dir);
}

static void test_wire3_uploads(void)
{
    char *dir = new_dir("w3u");
    spawn_opts_t o = {.cell = "cell_counter_v1", .dir = dir, .args = {"--paused"}};
    host_t h;
    client_t c = start_managed(&h, &o);
    negotiate3(&c);
    enum { N = 200000 };
    unsigned char *data = malloc(N);
    CHECK(data);
    for (size_t i = 0; i < N; i++) data[i] = (unsigned char)(i * 131 + (i >> 8));
    char x[33], hex[65];
    code_open(&c, data, N, NULL, x);
    reply_t r = xcall(&c, "put_status", x);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", 0) && is_bool(&r, "result.sealed", false));
    drop(&r);
    r = put_chunk(&c, x, 65536, data + 65536, 100); /* a gap */
    EXPECT(r, tstate(&r, "range") && is_u64(&r, "error.details.next_offset", 0));
    drop(&r);
    r = xcall(&c, "put_seal", x);
    EXPECT(r, tstate(&r, "incomplete") && is_u64(&r, "error.details.next_offset", 0));
    drop(&r);
    r = put_chunk(&c, x, 0, data, 65536);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", 65536));
    drop(&r);
    r = put_chunk(&c, x, 0, data, 1000); /* identical duplicates are accepted */
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", 65536));
    drop(&r);
    r = put_chunk(&c, x, 100, data + 100, 65436);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", 65536));
    drop(&r);
    unsigned char changed[100];
    memcpy(changed, data + 200, 100);
    changed[50] ^= 1;
    r = put_chunk(&c, x, 200, changed, 100);
    EXPECT(r, tstate(&r, "conflict") && is_u64(&r, "error.details.next_offset", 65536));
    drop(&r);
    r = put_chunk(&c, x, 60000, data + 60000, 10000); /* an overlapping extension */
    EXPECT(r, tstate(&r, "range") && is_u64(&r, "error.details.next_offset", 65536));
    drop(&r);
    r = put_chunk(&c, x, N - 10, data, 20); /* beyond the declared length */
    EXPECT(r, tstate(&r, "range") && is_u64(&r, "error.details.next_offset", 65536));
    drop(&r);
    /* Chunk validation: encoding, length, digest, before any write. */
    sha_of("A", 1, hex);
    const char *encodings[] = {"QR==", "QQ", "Q Q=", "QQ=A", "Q===", "QQ==\\n", "QUJD\\u0000", "QQ=="};
    for (size_t i = 0; i + 1 < sizeof(encodings) / sizeof(encodings[0]); i++) {
        r = put_raw(&c, x, 65536, 1, hex, encodings[i]);
        EXPECT(r, tinvalid(&r, "encoding"));
        drop(&r);
    }
    r = put_raw(&c, x, 65536, 2, hex, "QQ==");
    EXPECT(r, tinvalid(&r, "length"));
    drop(&r);
    r = put_raw(&c, x, 65536, 0, hex, "");
    EXPECT(r, tinvalid(&r, "length"));
    drop(&r);
    r = put_raw(&c, x, 65536, 65537, hex, "QQ==");
    EXPECT(r, tinvalid(&r, "length"));
    drop(&r);
    r = put_raw(&c, x, 65536, 1, H64("abcdabcd"), "QQ==");
    EXPECT(r, tinvalid(&r, "digest"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"pc\",\"method\":\"put_chunk\",\"params\":{\"transfer_id\":\"%s\",\"chunk\":"
               "{\"offset\":65536,\"length\":1,\"sha256\":\"%s\",\"data\":\"QQ==\",\"more\":1}}}", x, hex);
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "unknown_field"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"pc\",\"method\":\"put_chunk\",\"params\":{\"transfer_id\":\"%s\",\"chunk\":"
               "{\"offset\":65536.0,\"length\":1,\"sha256\":\"%s\",\"data\":\"QQ==\"}}}", x, hex);
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.field", "number"));
    drop(&r);
    r = xcall(&c, "put_status", x);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", 65536)); /* nothing moved the prefix */
    drop(&r);
    upload(&c, x, data, N, 65536);
    sha_of(data, N, hex);
    for (int i = 0; i < 2; i++) { /* a repeated seal returns the descriptor */
        r = xcall(&c, "put_seal", x);
        EXPECT(r, ok3(&r) && is_u64(&r, "result.artifact.length", N) && is_str(&r, "result.artifact.sha256", hex) &&
                      members_of(&r, "result") == 1);
        drop(&r);
    }
    r = put_chunk(&c, x, 0, data, 10);
    EXPECT(r, tstate(&r, "sealed"));
    drop(&r);
    r = xcall(&c, "put_status", x);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.next_offset", N) && is_bool(&r, "result.sealed", true));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"g\",\"method\":\"get_chunk\",\"params\":{\"transfer_id\":\"%s\",\"offset\":0,"
               "\"length\":1}}", x);
    EXPECT(r, tstate(&r, "wrong_direction"));
    drop(&r);
    /* A whole-object digest mismatch discards the upload. */
    char y[33];
    code_open(&c, data, 1000, H64("00000000"), y);
    upload(&c, y, data, 1000, 0);
    CHECK(xfer_files(h.gen_dir) == 2);
    r = xcall(&c, "put_seal", y);
    EXPECT(r, tinvalid(&r, "digest"));
    drop(&r);
    r = xcall(&c, "put_status", y);
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    CHECK(xfer_files(h.gen_dir) == 1);
    /* An empty object needs no chunks. */
    char z[33];
    sha_of("", 0, hex);
    code_open(&c, (const unsigned char *)"", 0, NULL, z);
    r = xcall(&c, "put_seal", z);
    EXPECT(r, ok3(&r) && is_u64(&r, "result.artifact.length", 0) && is_str(&r, "result.artifact.sha256", hex));
    drop(&r);
    /* transfer_close is idempotent for any well-formed ID. */
    for (int i = 0; i < 2; i++) {
        r = xcall(&c, "transfer_close", x);
        EXPECT(r, ok3(&r) && members_of(&r, "result") == 0);
        drop(&r);
    }
    r = xcall(&c, "put_status", x);
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    r = xcall(&c, "transfer_close", "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f");
    EXPECT(r, ok3(&r));
    drop(&r);
    r = xcall(&c, "put_status", "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f");
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    const char *garbage[] = {"xyz", "0F0F0F0F0F0F0F0F0F0F0F0F0F0F0F0F", "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0", ""};
    for (size_t i = 0; i < sizeof(garbage) / sizeof(garbage[0]); i++) {
        r = xcall(&c, "transfer_close", garbage[i]);
        EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.field", "transfer_id"));
        drop(&r);
    }
    r = w3(&c, "{\"v\":3,\"id\":\"o\",\"method\":\"code_open\",\"params\":{\"artifact\":{\"length\":1}}}");
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "missing_field"));
    drop(&r);
    CHECK(xfer_files(h.gen_dir) == 1);

    /* Budgets on a second host; the first host's handle is foreign there. */
    host_t b;
    spawn_opts_t ob = {.cell = "cell_counter_v1", .dir = dir,
                       .args = {"--paused", "--transfer-storage", "1000", "--transfer-handles", "2",
                                "--transfer-idle-ms", "1500"}};
    client_t cb = start_managed(&b, &ob);
    negotiate3(&cb);
    r = xcall(&cb, "put_status", z);
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    r = code_open_n(&cb, 1001, hex);
    EXPECT(r, err3(&r, "E_TRANSFER_LIMIT") && is_str(&r, "error.details.resource", "storage") &&
                  is_u64(&r, "error.details.limit", 1000));
    drop(&r);
    char b1[33], b2[33], b3[33];
    r = code_open_n(&cb, 600, hex);
    take_xid(&r, b1);
    r = code_open_n(&cb, 600, hex);
    EXPECT(r, err3(&r, "E_TRANSFER_LIMIT") && is_str(&r, "error.details.resource", "storage"));
    drop(&r);
    r = code_open_n(&cb, 400, hex);
    take_xid(&r, b2);
    r = code_open_n(&cb, 0, hex);
    EXPECT(r, err3(&r, "E_TRANSFER_LIMIT") && is_str(&r, "error.details.resource", "in_flight") &&
                  is_u64(&r, "error.details.limit", 2));
    drop(&r);
    r = w3(&cb, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":{}}");
    EXPECT(r, err3(&r, "E_NO_STORE") || err3(&r, "E_TRANSFER_LIMIT"));
    drop(&r);
    r = xcall(&cb, "transfer_close", b2);
    EXPECT(r, ok3(&r));
    drop(&r);
    r = code_open_n(&cb, 400, hex);
    take_xid(&r, b3);
    CHECK(xfer_files(b.gen_dir) == 2);
    /* Idle handles expire: afterwards unknown, files removed, budget returned. Keep b3 busy. */
    uint64_t start = now_ms();
    while (now_ms() - start < 2500) {
        r = xcall(&cb, "put_status", b3);
        EXPECT(r, ok3(&r));
        drop(&r);
        pause_ms(200);
    }
    r = xcall(&cb, "put_status", b1);
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    CHECK(xfer_files(b.gen_dir) == 1);
    r = code_open_n(&cb, 600, hex);
    EXPECT(r, ok3(&r));
    drop(&r);
    cl_close(&cb);
    CHECK(wait_exit(&b) == 0);
    host_free(&b);
    free(data);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0 && dir_entries(dir) == 0);
    host_free(&h);

    /* The budget flags belong to a managed host and need positive values. */
    spawn_opts_t bad = {.cell = "cell_counter_v1", .dir = dir, .args = {"--transfer-handles", "2"}};
    start_fails(&bad, 1, "E_USAGE", NULL); /* an extension's start-up check, like --restore without --store */
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    bad = (spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .control_fd = pair[0], .args = {"--transfer-idle-ms", "0"}};
    start_fails(&bad, 2, "E_USAGE", NULL);
    close(pair[0]);
    close(pair[1]);
    CHECK(dir_entries(dir) == 0);
    CHECK(rmdir(dir) == 0);
    free(dir);
}

static void install(client_t *c, const char *xid, const char *ir, const char *granted, reply_t *out)
{
    *out = w3(c, "{\"v\":3,\"id\":\"seed\",\"method\":\"install_seed\",\"params\":{\"transfer_id\":\"%s\","
                 "\"ir_hash\":\"%s\",\"granted\":%s}}", xid, ir, granted);
}

static void test_wire3_seed(void)
{
    static const uint32_t s2[] = {2};
    char *dir = new_dir("w3seed"), *parent = new_dir("w3seed-store");
    char store[600];
    snprintf(store, sizeof(store), "%s/cell", parent);
    spawn_opts_t o = {.dir = dir, .args = {"--await-seed", "--store", store, "--grant", "log", "--paused"}};
    host_t h;
    client_t c = spawn_managed(&h, &o);
    negotiate3(&c);
    reply_t r = w3(&c, "{\"v\":3,\"id\":\"p\",\"method\":\"ping\"}");
    EXPECT(r, ok3(&r) && is_str(&r, "result.status", "awaiting_seed") && is_null(&r, "result.cell_name") &&
                  is_u64(&r, "result.pid", (uint64_t)h.pid));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"i\",\"method\":\"inspect\",\"params\":{\"brief\":true}}");
    EXPECT(r, err3(&r, "E_CELL_BUSY") && is_str(&r, "error.details.reason", "awaiting_seed"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"f\",\"method\":\"frobnicate\"}");
    EXPECT(r, err3(&r, "E_UNKNOWN_METHOD"));
    drop(&r);
    char seed[33];
    sealed_fixture(&c, "cell_counter_v1", seed);
    install(&c, seed, IR_C2, "[\"log\"]", &r); /* the probed program differs */
    EXPECT(r, err3(&r, "E_BUNDLE_MISMATCH") && is_str(&r, "error.details.expected", IR_C2) &&
                  is_str(&r, "error.details.loaded", IR_C1));
    drop(&r);
    CHECK(!exists(store));
    install(&c, seed, IR_C1, "[]", &r);
    EXPECT(r, err3(&r, "E_BAD_REQUEST") && is_str(&r, "error.details.reason", "granted_mismatch"));
    drop(&r);
    char partial[33];
    code_open(&c, (const unsigned char *)"x", 1, NULL, partial);
    install(&c, partial, IR_C1, "[\"log\"]", &r);
    EXPECT(r, tstate(&r, "incomplete"));
    drop(&r);
    CHECK(!exists(store) && markers(&h, "init") == 0);
    CHECK(h.out_len == 0); /* no ready line before the seed */
    install(&c, seed, IR_C1, "[\"log\"]", &r);
    EXPECT(r, ok3(&r) && is_str(&r, "id", "seed") && is_u64(&r, "result.generation", 1) &&
                  is_str(&r, "result.ir_hash", IR_C1) && members_of(&r, "result") == 3);
    uint64_t root = u64_of(&r, "result.commit_id");
    drop(&r);
    CHECK(wait_ready(&h));
    r = xcall(&c, "put_status", seed); /* consumed */
    EXPECT(r, tstate(&r, "unknown_transfer"));
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"so\",\"method\":\"source_open\",\"params\":{}}");
    EXPECT(r, ok3(&r) && is_u64(&r, "result.commit_id", root) && is_str(&r, "result.ir_hash", IR_C1) &&
                  array_len(&r, "result.granted") == 1);
    drop(&r);
    r = w3(&c, "{\"v\":3,\"id\":\"sd\",\"method\":\"shutdown\"}");
    EXPECT(r, ok3(&r));
    drop(&r);
    CHECK(wait_exit(&h) == 0 && dir_entries(dir) == 0);
    cl_close(&c);
    host_free(&h);
    /* The bootstrapped store reopens from its own head. */
    o = (spawn_opts_t){.dir = dir, .args = {"--store", store, "--paused"}};
    start(&h, &o);
    expect_hash(&h, IR_C1, 1);
    shutdown_host(&h);

    /* A store with a journal refuses --await-seed; so do a cell argument and a missing --store. */
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    o = (spawn_opts_t){.dir = dir, .control_fd = pair[0], .args = {"--await-seed", "--store", store}};
    start_fails(&o, 1, "E_STORE_MISMATCH", "not_empty");
    o = (spawn_opts_t){.cell = "cell_counter_v1", .dir = dir, .control_fd = pair[0],
                       .args = {"--await-seed", "--store", parent}};
    start_fails(&o, 1, "E_USAGE", NULL);
    o = (spawn_opts_t){.dir = dir, .control_fd = pair[0], .args = {"--await-seed"}};
    start_fails(&o, 1, "E_USAGE", NULL);
    o = (spawn_opts_t){.dir = dir, .args = {"--await-seed", "--store", parent}};
    start_fails(&o, 1, "E_USAGE", NULL);
    close(pair[0]);
    close(pair[1]);
    rm_tree(store);

    /* EOF before install_seed: exit 0 without creating the store. */
    o = (spawn_opts_t){.dir = dir, .args = {"--await-seed", "--store", store}};
    c = spawn_managed(&h, &o);
    negotiate3(&c);
    sealed_fixture(&c, "cell_counter_v1", seed);
    cl_close(&c);
    CHECK(wait_exit(&h) == 0 && !exists(store) && dir_entries(dir) == 0 && h.out_len == 0);
    host_free(&h);
    /* Only negotiation may come first. */
    c = spawn_managed(&h, &o);
    r = cl_call(&c, "{\"v\":1,\"id\":\"p\",\"method\":\"ping\"}");
    EXPECT(r, supported(&r, 2, s2, 1));
    drop(&r);
    expect_closed(&h, &c, 0);
    CHECK(!exists(store));
    /* A failed bootstrap answers install_seed with the start-up error. */
    c = spawn_managed(&h, &o);
    negotiate3(&c);
    sealed_fixture(&c, "cell_counter_inittrap", seed);
    install(&c, seed, IR_CI1, "[]", &r);
    EXPECT(r, is_u64(&r, "v", 3) && is_str(&r, "id", "seed") && is_bool(&r, "ok", false) && jget(&r, "error.code"));
    drop(&r);
    expect_closed(&h, &c, 1);
    CHECK(dir_entries(dir) == 0);
    rm_tree(parent);
    CHECK(rmdir(dir) == 0);
    free(parent);
    free(dir);
}

static void test_platform(void)
{
    char tool[1024];
    snprintf(tool, sizeof(tool), "%s/tools/print_platform", build_dir);
    int s1, s2;
    char *a = run_capture((const char *const[]){host_bin, "--print-platform", NULL}, &s1);
    char *b = run_capture((const char *const[]){tool, NULL}, &s2);
    CHECK(s1 == 0 && s2 == 0 && strlen(a) > 10 && strcmp(a, b) == 0);
    free(a);
    free(b);
}

int main(void)
{
    const struct rlimit no_core = {0, 0};
    CHECK(setrlimit(RLIMIT_CORE, &no_core) == 0);
    signal(SIGALRM, on_alarm);
    alarm(600);
    signal(SIGPIPE, SIG_IGN);
    build_dir = getenv("ZORN_BUILD_DIR");
    if (!build_dir) build_dir = "build";
    host_bin = getenv("ZORN_HOST");
    static char host_path[1024];
    if (!host_bin || !*host_bin) {
        snprintf(host_path, sizeof(host_path), "%s/zorn-host", build_dir);
        host_bin = host_path;
    }
    production_host = host_bin;
    const char *qualified = getenv("ZORN_HOST_QUALIFIED");
    host_qualified = qualified && strcmp(qualified, "1") == 0;
    char fixture_host[1024];
    snprintf(fixture_host, sizeof(fixture_host), "%s/tests/fixture-host", build_dir);
    const char *tmp = getenv("TMPDIR");
    snprintf(tmp_root, sizeof(tmp_root), "%s/zorn-rpc-XXXXXX", tmp && *tmp ? tmp : "/tmp");
    CHECK(mkdtemp(tmp_root));

    static const struct { const char *name; void (*fn)(void); } tests[] = {
        {"qualification", test_qualification},
        {"units", test_units}, {"platform", test_platform}, {"end_to_end", test_end_to_end},
        {"foreign_uid", test_foreign_uid}, {"store_sidecar", test_store_sidecar},
        {"control_fd", test_control_fd}, {"control_fd_invalid", test_control_fd_invalid},
        {"control_fd_inflight", test_control_fd_inflight},
        {"model_a_trap", test_model_a_trap}, {"model_b_trap", test_model_b_trap},
        {"model_migration_trap", test_model_migration_trap},
        {"model_a_b_r", test_model_a_b_r}, {"model_a_timeout_b_r", test_model_a_timeout_b_r},
        {"wire", test_wire}, {"configure", test_configure}, {"schedules", test_schedules}, {"wake", test_wake},
        {"busy", test_busy}, {"exits", test_exits}, {"startup", test_startup}, {"flags", test_flags},
        {"directory_owner", test_directory_owner}, {"discovery", test_discovery},
        {"default_timeout", test_default_timeout},
        {"inspect_source", test_inspect_source}, {"inspect_manifest", test_inspect_manifest},
        {"state_none", test_state_none},
        {"tick_rollback", test_tick_rollback}, {"paused_resume", test_paused_resume},
        {"eval_exec", test_eval_exec}, {"checkpoint", test_checkpoint},
        {"signal_shutdown", test_signal_shutdown}, {"parked_shutdown", test_parked_shutdown},
        {"final_checkpoint_exit", test_final_checkpoint_exit},
        {"update_point", test_update_point},
        {"update_point_thread", test_update_point_thread},
        {"wire3_negotiate", test_wire3_negotiate}, {"wire3_source_patch", test_wire3_source_patch},
        {"wire3_uploads", test_wire3_uploads}, {"wire3_seed", test_wire3_seed},
    };
    const char *only = getenv("ZORN_TEST_RPC_ONLY");
    for (size_t i = 0; i < sizeof(tests) / sizeof(tests[0]); i++) {
        if (only && strcmp(only, tests[i].name) != 0) continue;
        /* An admitted production host runs every integration test; the native
         * test harness stands in only where no profile is admitted. */
        host_bin = host_qualified || tests[i].fn == test_qualification || tests[i].fn == test_platform
                   ? production_host : fixture_host;
        tests[i].fn();
        fprintf(stderr, "  rpc: %s ok\n", tests[i].name);
    }
    CHECK(dir_entries(tmp_root) == 0);
    CHECK(rmdir(tmp_root) == 0);
    return 0;
}
