/* C reference for the sysio benchmark; protocol in README.md. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CHUNK 65536
#define PERIOD 251
#define MAX_CONNS 1024
#define LINE_LIMIT (1 << 20)
/* type_hash of u8, identical in every agentlang program (DESIGN.md §8.7). */
#define U8_TYPE_HASH "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe"

static char *const empty_env[] = {NULL};

static void die(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    fputs("sysio-c: ", stderr);
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
    exit(1);
}

static uint64_t now_ns(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}

static uint64_t parse_u64(const char *s)
{
    char *end;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (!*s || *end || errno) die("invalid number: %s", s);
    return v;
}

/* ---- control channel ---------------------------------------------------- */

static void say(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    fflush(stdout);
}

static int read_command(char *line, size_t size)
{
    if (!fgets(line, (int)size, stdin)) return 0;
    line[strcspn(line, "\n")] = 0;
    return 1;
}

static void await_go(void)
{
    char line[64];
    say("READY\n");
    if (!read_command(line, sizeof line) || strcmp(line, "go") != 0) die("expected go");
}

static void await_exit(void)
{
    char line[64];
    while (read_command(line, sizeof line))
        if (strcmp(line, "exit") == 0) return;
}

/* ---- children ----------------------------------------------------------- */

struct child {
    pid_t pid;
    int in, out, err; /* parent ends; -1 once closed */
    int expected;
};

static void close_fd(int *fd)
{
    if (*fd >= 0 && close(*fd) < 0) die("close: %s", strerror(errno));
    *fd = -1;
}

static struct child start_child(const char *path, char *const argv[])
{
    int in[2], out[2], err[2];
    if (pipe2(in, O_CLOEXEC) || pipe2(out, O_CLOEXEC) || pipe2(err, O_CLOEXEC)) die("pipe2: %s", strerror(errno));
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_adddup2(&fa, in[0], 0);
    posix_spawn_file_actions_adddup2(&fa, out[1], 1);
    posix_spawn_file_actions_adddup2(&fa, err[1], 2);
    struct child c = {.in = in[1], .out = out[0], .err = err[0]};
    int rc = posix_spawn(&c.pid, path, &fa, NULL, argv, empty_env);
    posix_spawn_file_actions_destroy(&fa);
    if (rc) die("posix_spawn: %s", strerror(rc));
    close_fd(&in[0]);
    close_fd(&out[1]);
    close_fd(&err[1]);
    return c;
}

static int reap(struct child *c)
{
    int status;
    pid_t r;
    do r = waitpid(c->pid, &status, 0); while (r < 0 && errno == EINTR);
    if (r != c->pid) die("waitpid: %s", strerror(errno));
    close_fd(&c->in);
    close_fd(&c->out);
    close_fd(&c->err);
    if (!WIFEXITED(status)) die("child terminated by a signal");
    return WEXITSTATUS(status);
}

static void spawn_mode(const char *path, uint64_t count, uint64_t inflight, uint64_t rounds)
{
    if (!inflight || inflight > 64) die("INFLIGHT must be 1..64");
    struct child queue[64];
    char *results = NULL;
    size_t results_len = 0;
    FILE *json = open_memstream(&results, &results_len);
    await_go();
    for (uint64_t round = 0; round < rounds; ++round) {
        uint64_t head = 0, tail = 0, exit_sum = 0;
        uint64_t start = now_ns();
        for (uint64_t i = 0; i < count || head < tail;) {
            if (i < count && tail - head < inflight) {
                char code[8];
                snprintf(code, sizeof code, "%d", (int)(i % 251));
                char *argv[] = {(char *)path, "exit", code, NULL};
                struct child c = start_child(path, argv);
                close_fd(&c.in);
                c.expected = (int)(i % 251);
                queue[tail++ % 64] = c;
                ++i;
                continue;
            }
            struct child *c = &queue[head++ % 64];
            int code = reap(c);
            if (code != c->expected) die("child exited %d, expected %d", code, c->expected);
            exit_sum += (uint64_t)code;
        }
        uint64_t elapsed = now_ns() - start;
        fprintf(json, "%s{\"count\":%llu,\"exit_sum\":%llu,\"elapsed_ns\":%llu}", round ? "," : "",
                (unsigned long long)count, (unsigned long long)exit_sum, (unsigned long long)elapsed);
    }
    fclose(json);
    say("{\"rounds\":[%s]}\n", results);
    free(results);
    await_exit();
}

static void pipe_mode(const char *path, int write_side, uint64_t bytes, uint64_t rounds)
{
    static unsigned char buf[CHUNK + PERIOD];
    char *results = NULL;
    size_t results_len = 0;
    FILE *json = open_memstream(&results, &results_len);
    await_go();
    for (uint64_t round = 0; round < rounds; ++round) {
        uint64_t count = 0, s1 = 0, s2 = 0;
        uint64_t start = now_ns();
        if (!write_side) {
            char size[24];
            snprintf(size, sizeof size, "%llu", (unsigned long long)bytes);
            char *argv[] = {(char *)path, "source", size, NULL};
            struct child c = start_child(path, argv);
            close_fd(&c.in);
            for (;;) {
                ssize_t r = read(c.out, buf, CHUNK);
                if (r < 0 && errno == EINTR) continue;
                if (r < 0) die("read: %s", strerror(errno));
                if (r == 0) break;
                for (ssize_t i = 0; i < r; ++i) {
                    s1 += buf[i];
                    s2 += s1;
                }
                count += (uint64_t)r;
            }
            if (reap(&c) != 0) die("source failed");
        } else {
            for (size_t i = 0; i < sizeof buf; ++i) buf[i] = (unsigned char)((i * 167 + 13) % PERIOD);
            char *argv[] = {(char *)path, "sink", NULL};
            struct child c = start_child(path, argv);
            uint64_t sent = 0;
            while (sent < bytes) {
                size_t n = bytes - sent < CHUNK ? (size_t)(bytes - sent) : CHUNK;
                ssize_t w = write(c.in, buf + sent % PERIOD, n);
                if (w < 0 && errno == EINTR) continue;
                if (w <= 0) die("write: %s", strerror(errno));
                sent += (uint64_t)w;
            }
            close_fd(&c.in);
            char line[128];
            size_t have = 0;
            for (;;) {
                if (have == sizeof line - 1) die("sink reply too long");
                ssize_t r = read(c.out, line + have, sizeof line - 1 - have);
                if (r < 0 && errno == EINTR) continue;
                if (r < 0) die("read: %s", strerror(errno));
                if (r == 0) break;
                have += (size_t)r;
            }
            line[have] = 0;
            unsigned long long a, b, d;
            char nl;
            if (sscanf(line, "%llu %llu %llu%c", &a, &b, &d, &nl) != 4 || nl != '\n') die("bad sink reply");
            count = a, s1 = b, s2 = d;
            if (reap(&c) != 0) die("sink failed");
        }
        uint64_t elapsed = now_ns() - start;
        fprintf(json, "%s{\"bytes\":%llu,\"s1\":%llu,\"s2\":%llu,\"elapsed_ns\":%llu}", round ? "," : "",
                (unsigned long long)count, (unsigned long long)s1, (unsigned long long)s2,
                (unsigned long long)elapsed);
    }
    fclose(json);
    say("{\"rounds\":[%s]}\n", results);
    free(results);
    await_exit();
}

/* ---- servers ------------------------------------------------------------ */

struct conn {
    int fd;
    unsigned char *in;
    size_t in_len;
    char *out;
    size_t out_off, out_len, out_cap;
};

static struct conn conns[MAX_CONNS];
static int nconns;
static char control[256];
static size_t control_len;

static void drop_conn(int i)
{
    close_fd(&conns[i].fd);
    free(conns[i].in);
    free(conns[i].out);
    conns[i] = conns[--nconns];
}

/* Returns 1 for each complete control line; *line names it. */
static int control_line(char **line)
{
    static size_t consumed;
    if (consumed) {
        memmove(control, control + consumed, control_len - consumed);
        control_len -= consumed;
        consumed = 0;
    }
    char *nl = memchr(control, '\n', control_len);
    if (!nl) return 0;
    *nl = 0;
    *line = control;
    consumed = (size_t)(nl - control) + 1;
    return 1;
}

/* Reads available control input. Returns 0 on EOF. */
static int control_read(void)
{
    if (control_len == sizeof control) die("control line too long");
    ssize_t r = read(0, control + control_len, sizeof control - control_len);
    if (r < 0 && (errno == EINTR || errno == EAGAIN)) return 1;
    if (r < 0) die("read stdin: %s", strerror(errno));
    control_len += (size_t)r;
    return r > 0;
}

static int accept_all(int listener)
{
    int accepted = 0;
    for (;;) {
        int fd = accept4(listener, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
        if (fd < 0) {
            if (errno == EINTR || errno == ECONNABORTED) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return accepted;
            die("accept: %s", strerror(errno));
        }
        if (nconns == MAX_CONNS) die("too many connections");
        conns[nconns++] = (struct conn){.fd = fd};
        ++accepted;
    }
}

static int build_pollfds(struct pollfd *pfds, int listener)
{
    pfds[0] = (struct pollfd){.fd = 0, .events = POLLIN};
    pfds[1] = (struct pollfd){.fd = listener, .events = POLLIN};
    for (int i = 0; i < nconns; ++i)
        pfds[2 + i] = (struct pollfd){.fd = conns[i].fd,
                                      .events = conns[i].out_off < conns[i].out_len ? POLLOUT : POLLIN};
    return 2 + nconns;
}

/* Returns 0 when the connection must be dropped. */
static int flush_out(struct conn *c)
{
    while (c->out_off < c->out_len) {
        ssize_t w = send(c->fd, c->out + c->out_off, c->out_len - c->out_off, MSG_NOSIGNAL);
        if (w < 0 && errno == EINTR) continue;
        if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return 1;
        if (w < 0) return 0;
        c->out_off += (size_t)w;
    }
    c->out_off = c->out_len = 0;
    return 1;
}

static void fanin_mode(void)
{
    signal(SIGPIPE, SIG_IGN);
    int listener = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    struct sockaddr_in addr = {.sin_family = AF_INET};
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    socklen_t len = sizeof addr;
    if (listener < 0 || bind(listener, (struct sockaddr *)&addr, sizeof addr) || listen(listener, 1024) ||
        getsockname(listener, (struct sockaddr *)&addr, &len))
        die("listen: %s", strerror(errno));
    say("READY %d\n", ntohs(addr.sin_port));
    uint64_t accepted = 0, echoed = 0;
    static struct pollfd pfds[2 + MAX_CONNS];
    for (;;) {
        int n = build_pollfds(pfds, listener);
        if (poll(pfds, (nfds_t)n, -1) < 0) {
            if (errno == EINTR) continue;
            die("poll: %s", strerror(errno));
        }
        for (int i = n - 1; i >= 2; --i) {
            int ci = i - 2;
            struct conn *c = &conns[ci];
            if (!pfds[i].revents) continue;
            if (c->out_off < c->out_len) {
                if (!flush_out(c)) drop_conn(ci);
                continue;
            }
            if (!c->out) {
                c->out = malloc(CHUNK);
                if (!c->out) die("out of memory");
            }
            ssize_t r;
            do r = recv(c->fd, c->out, CHUNK, 0); while (r < 0 && errno == EINTR);
            if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) continue;
            if (r <= 0) {
                drop_conn(ci);
                continue;
            }
            echoed += (uint64_t)r;
            c->out_off = 0;
            c->out_len = (size_t)r;
            if (!flush_out(c)) drop_conn(ci);
        }
        if (pfds[1].revents) accepted += (uint64_t)accept_all(listener);
        if (pfds[0].revents) {
            int open = control_read();
            char *line;
            while (control_line(&line)) {
                if (strcmp(line, "stats") == 0)
                    say("{\"connections\":%llu,\"bytes\":%llu}\n", (unsigned long long)accepted,
                        (unsigned long long)echoed);
                else if (strcmp(line, "exit") == 0)
                    open = 0;
                else
                    die("unknown command: %s", line);
            }
            if (!open) break;
        }
    }
    while (nconns) drop_conn(nconns - 1);
    close_fd(&listener);
}

/* ---- minimal JSON request parsing -------------------------------------- */

struct json {
    const char *p, *end;
};

static void ws(struct json *j)
{
    while (j->p < j->end && (*j->p == ' ' || *j->p == '\t' || *j->p == '\r' || *j->p == '\n')) ++j->p;
}

/* Parses a string; returns its raw source span including quotes. */
static int json_string(struct json *j, const char **start, size_t *len)
{
    ws(j);
    if (j->p >= j->end || *j->p != '"') return 0;
    const char *s = j->p++;
    while (j->p < j->end && *j->p != '"') {
        if ((unsigned char)*j->p < 0x20) return 0;
        if (*j->p == '\\') {
            if (++j->p >= j->end) return 0;
            if (*j->p == 'u') {
                for (int k = 0; k < 4; ++k)
                    if (++j->p >= j->end || !*j->p || !strchr("0123456789abcdefABCDEF", *j->p)) return 0;
            } else if (!*j->p || !strchr("\"\\/bfnrt", *j->p)) {
                return 0;
            }
        }
        ++j->p;
    }
    if (j->p >= j->end) return 0;
    ++j->p;
    *start = s;
    *len = (size_t)(j->p - s);
    return 1;
}

static int json_value(struct json *j, int depth);

static int json_object(struct json *j, int depth, int (*member)(void *, const char *, size_t, struct json *),
                       void *ctx)
{
    ws(j);
    if (depth > 32 || j->p >= j->end || *j->p != '{') return 0;
    ++j->p;
    ws(j);
    if (j->p < j->end && *j->p == '}') return ++j->p, 1;
    for (;;) {
        const char *key;
        size_t key_len;
        if (!json_string(j, &key, &key_len)) return 0;
        ws(j);
        if (j->p >= j->end || *j->p++ != ':') return 0;
        if (member ? !member(ctx, key, key_len, j) : !json_value(j, depth + 1)) return 0;
        ws(j);
        if (j->p < j->end && *j->p == ',') {
            ++j->p;
            continue;
        }
        if (j->p < j->end && *j->p == '}') return ++j->p, 1;
        return 0;
    }
}

static int json_value(struct json *j, int depth)
{
    ws(j);
    if (j->p >= j->end || depth > 32) return 0;
    const char *s;
    size_t n;
    switch (*j->p) {
    case '{': return json_object(j, depth, NULL, NULL);
    case '"': return json_string(j, &s, &n);
    case '[':
        ++j->p;
        ws(j);
        if (j->p < j->end && *j->p == ']') return ++j->p, 1;
        for (;;) {
            if (!json_value(j, depth + 1)) return 0;
            ws(j);
            if (j->p < j->end && *j->p == ',') { ++j->p; continue; }
            if (j->p < j->end && *j->p == ']') return ++j->p, 1;
            return 0;
        }
    case 't': if (j->end - j->p >= 4 && !memcmp(j->p, "true", 4)) return j->p += 4, 1; return 0;
    case 'f': if (j->end - j->p >= 5 && !memcmp(j->p, "false", 5)) return j->p += 5, 1; return 0;
    case 'n': if (j->end - j->p >= 4 && !memcmp(j->p, "null", 4)) return j->p += 4, 1; return 0;
    default: {
        const char *start = j->p;
        if (*j->p == '-') ++j->p;
        if (j->p >= j->end || *j->p < '0' || *j->p > '9') return 0;
        while (j->p < j->end && *j->p && strchr("0123456789.eE+-", *j->p)) ++j->p;
        return j->p > start;
    }
    }
}

struct request {
    const char *id, *method, *path;
    size_t id_len, method_len, path_len;
    int v, has_params;
};

static int key_is(const char *key, size_t len, const char *name)
{
    return len == strlen(name) + 2 && !memcmp(key + 1, name, len - 2);
}

static int params_member(void *ctx, const char *key, size_t len, struct json *j)
{
    struct request *r = ctx;
    if (key_is(key, len, "path")) return json_string(j, &r->path, &r->path_len);
    return json_value(j, 2);
}

static int request_member(void *ctx, const char *key, size_t len, struct json *j)
{
    struct request *r = ctx;
    if (key_is(key, len, "id")) return json_string(j, &r->id, &r->id_len);
    if (key_is(key, len, "method")) return json_string(j, &r->method, &r->method_len);
    if (key_is(key, len, "params")) return r->has_params = 1, json_object(j, 1, params_member, r);
    if (key_is(key, len, "v")) {
        ws(j);
        const char *start = j->p;
        if (!json_value(j, 1)) return 0;
        r->v = j->p - start == 1 && *start == '1';
        return 1;
    }
    return json_value(j, 1);
}

static void append(struct conn *c, const char *fmt, ...)
{
    for (;;) {
        va_list ap;
        va_start(ap, fmt);
        int n = vsnprintf(c->out + c->out_len, c->out_cap - c->out_len, fmt, ap);
        va_end(ap);
        if (n < 0) die("format failed");
        if ((size_t)n < c->out_cap - c->out_len) {
            c->out_len += (size_t)n;
            return;
        }
        size_t cap = c->out_cap ? c->out_cap * 2 : 4096;
        while (cap - c->out_len <= (size_t)n) cap *= 2;
        char *out = realloc(c->out, cap);
        if (!out) die("out of memory");
        c->out = out;
        c->out_cap = cap;
    }
}

static uint64_t requests;

static void respond(struct conn *c, const char *line, size_t len)
{
    struct request r = {0};
    struct json j = {line, line + len};
    int ok = json_object(&j, 0, request_member, &r);
    ws(&j);
    ++requests;
    if (!ok || j.p != j.end || !r.id || !r.method || !r.v || !r.has_params) {
        append(c, "{\"v\":1,\"id\":null,\"ok\":false,\"error\":{\"code\":\"E_BAD_REQUEST\",\"message\":\"invalid request\"}}\n");
    } else if (r.method_len == 6 && !memcmp(r.method, "\"ping\"", 6)) {
        append(c, "{\"v\":1,\"id\":%.*s,\"ok\":true,\"result\":{\"pid\":%d,\"cell_name\":\"sysio\","
                  "\"status\":\"running\",\"step_running_ms\":0,\"queued\":0}}\n",
               (int)r.id_len, r.id, (int)getpid());
    } else if (r.method_len == 7 && !memcmp(r.method, "\"state\"", 7)) {
        if (r.path && r.path_len == 6 && !memcmp(r.path, "\"mode\"", 6))
            append(c, "{\"v\":1,\"id\":%.*s,\"ok\":true,\"result\":{\"type\":\"u8\",\"type_hash\":"
                      "\"" U8_TYPE_HASH "\",\"value\":4,\"truncated\":false}}\n",
                   (int)r.id_len, r.id);
        else
            append(c, "{\"v\":1,\"id\":%.*s,\"ok\":false,\"error\":{\"code\":\"E_PATH_INVALID\","
                      "\"message\":\"unknown path\"}}\n",
                   (int)r.id_len, r.id);
    } else {
        append(c, "{\"v\":1,\"id\":%.*s,\"ok\":false,\"error\":{\"code\":\"E_UNKNOWN_METHOD\","
                  "\"message\":\"unknown method\"}}\n",
               (int)r.id_len, r.id);
    }
}

/* Returns 0 when the connection must be dropped. */
static int rpc_readable(struct conn *c)
{
    if (!c->in) {
        c->in = malloc(LINE_LIMIT + 1);
        if (!c->in) die("out of memory");
    }
    for (;;) {
        ssize_t r = recv(c->fd, c->in + c->in_len, LINE_LIMIT + 1 - c->in_len, 0);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
        if (r <= 0) return 0;
        c->in_len += (size_t)r;
        size_t start = 0;
        unsigned char *nl;
        while ((nl = memchr(c->in + start, '\n', c->in_len - start))) {
            respond(c, (const char *)c->in + start, (size_t)(nl - c->in) - start);
            start = (size_t)(nl - c->in) + 1;
        }
        memmove(c->in, c->in + start, c->in_len - start);
        c->in_len -= start;
        if (c->in_len > LINE_LIMIT) return 0;
        if (c->out_len) break; /* answer before reading more */
    }
    return flush_out(c);
}

static void rpc_mode(const char *path)
{
    signal(SIGPIPE, SIG_IGN);
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    if (strlen(path) >= sizeof addr.sun_path) die("socket path too long");
    strcpy(addr.sun_path, path);
    int listener = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (listener < 0 || bind(listener, (struct sockaddr *)&addr, sizeof addr) || listen(listener, 1024))
        die("listen: %s", strerror(errno));
    say("READY\n");
    static struct pollfd pfds[2 + MAX_CONNS];
    for (;;) {
        int n = build_pollfds(pfds, listener);
        if (poll(pfds, (nfds_t)n, -1) < 0) {
            if (errno == EINTR) continue;
            die("poll: %s", strerror(errno));
        }
        for (int i = n - 1; i >= 2; --i) {
            int ci = i - 2;
            if (!pfds[i].revents) continue;
            struct conn *c = &conns[ci];
            int keep = c->out_off < c->out_len ? flush_out(c) : rpc_readable(c);
            if (!keep) drop_conn(ci);
        }
        if (pfds[1].revents) accept_all(listener);
        if (pfds[0].revents) {
            int open = control_read();
            char *line;
            while (control_line(&line)) {
                if (strcmp(line, "stats") == 0)
                    say("{\"requests\":%llu}\n", (unsigned long long)requests);
                else if (strcmp(line, "exit") == 0)
                    open = 0;
                else
                    die("unknown command: %s", line);
            }
            if (!open) break;
        }
    }
    while (nconns) drop_conn(nconns - 1);
    close_fd(&listener);
    if (unlink(path) < 0) die("unlink: %s", strerror(errno));
}

int main(int argc, char **argv)
{
    if (argc == 6 && strcmp(argv[1], "spawn") == 0)
        spawn_mode(argv[2], parse_u64(argv[3]), parse_u64(argv[4]), parse_u64(argv[5]));
    else if (argc == 5 && strcmp(argv[1], "pipe-read") == 0)
        pipe_mode(argv[2], 0, parse_u64(argv[3]), parse_u64(argv[4]));
    else if (argc == 5 && strcmp(argv[1], "pipe-write") == 0)
        pipe_mode(argv[2], 1, parse_u64(argv[3]), parse_u64(argv[4]));
    else if (argc == 2 && strcmp(argv[1], "fanin") == 0)
        fanin_mode();
    else if (argc == 3 && strcmp(argv[1], "rpc") == 0)
        rpc_mode(argv[2]);
    else {
        fputs("usage: sysio spawn CHILD COUNT INFLIGHT ROUNDS | pipe-read CHILD BYTES ROUNDS |"
              " pipe-write CHILD BYTES ROUNDS | fanin | rpc SOCKET\n", stderr);
        return 2;
    }
    return 0;
}
