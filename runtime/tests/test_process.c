#define _XOPEN_SOURCE 700
#ifdef __linux__
#include "zorn_host_base.h"
#include "zorn_platform.h"
#include "zorn_resource.h"
#include <assert.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

typedef zorn_handle_t (*start_fn)(zorn_ctx_t *, const zorn_bytes_t *, const zorn_bytes_t *);
typedef int64_t (*status_fn)(zorn_ctx_t *, zorn_handle_t);
typedef int64_t (*read_fn)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t, size_t);
typedef int64_t (*write_fn)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, size_t, size_t);
typedef bool (*close_fn)(zorn_ctx_t *, zorn_handle_t);
typedef struct { start_fn start; status_fn status, close_stdin; read_fn out, err; write_fn write; close_fn close; } process_t;
static pid_t broker;
static char dir[108], socket_path[128], executable[128];
static void cleanup(void) {
    if (broker > 0) { kill(broker, SIGTERM); waitpid(broker, NULL, 0); broker = 0; }
    unlink(executable); unlink(socket_path); rmdir(dir);
}
static void die(int sig) { cleanup(); _Exit(128 + sig); }
static void pause_short(void) { struct timespec t = {0, 10000000}; nanosleep(&t, NULL); }
static zorn_fnptr_t resolve(const char *name, const char *sig) {
    const char *cap = "process", *other = "poll";
    zorn_import_t import = {name, sig, cap}; zorn_fnptr_t fn = NULL; zorn_platform_error_t error = {0};
    assert(!zorn_platform_resolve(&import, 1, &other, 1, false, &fn, &error));
    assert(error.code && strcmp(error.code, "E_CAP_NOT_GRANTED") == 0);
    assert(zorn_platform_resolve(&import, 1, &cap, 1, false, &fn, &error));
    return fn;
}
#define H "Handle<Child>"
#define IMPORT(name, args, ret) resolve(#name, "fn " #name "(" args ") caps [process] -> " ret)
static process_t imports(void) {
    return (process_t){
        (start_fn)IMPORT(zorn_process_start, "in Bytes, in Bytes", H),
        (status_fn)IMPORT(zorn_process_status, H, "i64"),
        (status_fn)IMPORT(zorn_process_close_stdin, H, "i64"),
        (read_fn)IMPORT(zorn_process_stdout, H ", inout Bytes, usize, usize", "i64"),
        (read_fn)IMPORT(zorn_process_stderr, H ", inout Bytes, usize, usize", "i64"),
        (write_fn)IMPORT(zorn_process_write, H ", in Bytes, usize, usize", "i64"),
        (close_fn)IMPORT(zorn_process_close, H, "bool")};
}
static zorn_bytes_t bytes(const void *p, size_t n) { return (zorn_bytes_t){(uint8_t *)p, n, n}; }
static zorn_handle_t start(const process_t *p, zorn_ctx_t *ctx, const char *path, const void *args, size_t n) {
    zorn_bytes_t a = bytes(path, strlen(path)), b = bytes(args, n);
    zorn_handle_t h = p->start(ctx, &a, &b); assert(zorn_resource_token(h)); return h;
}
static int64_t await_status(const process_t *p, zorn_ctx_t *ctx, zorn_handle_t h, bool exited) {
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_PROCESS, h); assert(fd >= 0);
    for (int i = 0; i < 500; ++i) {
        int64_t n = p->status(ctx, h);
        if (n != -EINPROGRESS && (!exited || n != 0)) return n;
        struct pollfd f = {fd, POLLIN, 0}; int ready;
        do ready = poll(&f, 1, 5000); while (ready < 0 && errno == EINTR);
        assert(ready > 0);
    }
    assert(!"process status timed out"); return 0;
}
static void collect(read_fn read_pipe, zorn_ctx_t *ctx, zorn_handle_t h, const uint8_t *expected, size_t len) {
    uint8_t data[128] = {0}; zorn_bytes_t b = bytes(data, sizeof data); size_t used = 0;
    for (int i = 0; i < 500; ++i) {
        int64_t n = read_pipe(ctx, h, &b, used, sizeof data - used);
        if (n == -EAGAIN || n == -EINPROGRESS) { pause_short(); continue; }
        assert(n >= 0); if (!n) { assert(used == len && !memcmp(data, expected, len)); return; }
        used += (size_t)n; assert(used < sizeof data);
    }
    assert(!"pipe drain timed out");
}
static void stale(const process_t *p, zorn_ctx_t *ctx, zorn_handle_t h) {
    uint8_t x = 0; zorn_bytes_t b = bytes(&x, 1);
    assert(p->status(ctx, h) == -EBADF && p->close_stdin(ctx, h) == -EBADF);
    assert(p->out(ctx, h, &b, 0, 1) == -EBADF && p->err(ctx, h, &b, 0, 1) == -EBADF);
    assert(p->write(ctx, h, &b, 0, 1) == -EBADF && !p->close(ctx, h));
}
static void quick_children(const process_t *p, zorn_ctx_t *ctx, unsigned batch) {
    for (unsigned base = 0; base < 1000; base += batch) {
        zorn_handle_t handles[16];
        unsigned count = 1000 - base < batch ? 1000 - base : batch;
        for (unsigned i = 0; i < count; ++i) {
            char args[32];
            int n = snprintf(args, sizeof args, "-c%cexit %u%c", 0, (base + i) % 256, 0);
            assert(n > 0 && (size_t)n < sizeof args);
            handles[i] = start(p, ctx, "/usr/bin/sh", args, (size_t)n);
        }
        for (unsigned i = 0; i < count; ++i) {
            assert(await_status(p, ctx, handles[i], true) == 1 + (base + i) % 256);
            assert(p->close(ctx, handles[i]));
        }
    }
}

static void pipe_children(const process_t *p, zorn_ctx_t *ctx) {
    static const char args[] = "-c\0" "1048576\0" "/dev/zero\0";
    for (unsigned i = 0; i < 40; ++i) {
        zorn_handle_t h = start(p, ctx, "/usr/bin/head", args, sizeof args - 1);
        uint8_t data[8192]; zorn_bytes_t b = bytes(data, sizeof data); size_t total = 0;
        for (;;) {
            int64_t n = p->out(ctx, h, &b, 0, sizeof data);
            if (n == -EINPROGRESS || n == -EAGAIN) {
                struct timespec t = {0, 100000}; nanosleep(&t, NULL); continue;
            }
            assert(n >= 0);
            if (!n) break;
            for (int64_t j = 0; j < n; ++j) assert(data[j] == 0);
            total += (size_t)n; assert(total <= 1048576);
        }
        assert(total == 1048576 && await_status(p, ctx, h, true) == 1);
        assert(p->close(ctx, h));
    }
}
int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "child")) {
        assert(argc == 4 && !strcmp(argv[2], "white space") && !strcmp(argv[3], ""));
        const uint8_t o[] = {'o', 0, 'x'}, e[] = {'e', 0, 'y'};
        assert(write(1, o, sizeof o) == sizeof o && write(2, e, sizeof e) == sizeof e); return 23;
    }
    if (argc > 1 && !strcmp(argv[1], "close-input")) { close(0); struct timespec t = {2, 0}; nanosleep(&t, NULL); return 0; }
    signal(SIGPIPE, SIG_IGN);
    if (argc == 1) {
        signal(SIGABRT, die); signal(SIGALRM, die); alarm(120); atexit(cleanup);
        const char *tmp = getenv("TMPDIR");
        if (!tmp || snprintf(dir, sizeof dir, "%s/zorn-p.XXXXXX", tmp) >= 80)
            snprintf(dir, sizeof dir, "/tmp/zorn-p.XXXXXX");
        assert(mkdtemp(dir)); snprintf(socket_path, sizeof socket_path, "%s/sock", dir);
        snprintf(executable, sizeof executable, "%s/named executable", dir);
        char self[4096]; ssize_t n = readlink("/proc/self/exe", self, sizeof self - 1); assert(n > 0); self[n] = 0;
        assert(symlink(self, executable) == 0 && setenv("ZORN_PROCESS_SOCKET", socket_path, 1) == 0);
        char server_path[4096];
        const char *server = getenv("ZORN_PROCESS_BROKER");
        const char *build = getenv("ZORN_BUILD_DIR");
        if (!server) {
            assert(snprintf(server_path, sizeof server_path, "%s/tools/zorn_process", build ? build : "build") > 0);
            server = server_path;
        }
        broker = fork(); assert(broker >= 0); if (!broker) { execl(server, server, (char *)NULL); _Exit(127); }
        struct stat st; int i; for (i = 0; i < 500 && stat(socket_path, &st); ++i) pause_short(); assert(i < 500);
        pid_t runner = fork(); assert(runner >= 0);
        if (!runner) { execl(self, self, "driver", executable, (char *)NULL); _Exit(127); }
        int status; pid_t waited;
        do waited = waitpid(runner, &status, 0); while (waited < 0 && errno == EINTR);
        assert(waited == runner && WIFEXITED(status) && WEXITSTATUS(status) == 0);
        return 0;
    }
    assert(argc == 3 && !strcmp(argv[1], "driver"));
    assert(snprintf(executable, sizeof executable, "%s", argv[2]) > 0);
    alarm(115);
    int i;
    process_t p = imports(); zorn_resources_t table = {0}; zorn_ctx_host_t host = {.resources = &table}; zorn_ctx_t ctx = {.host = &host};
    zorn_bytes_t blocked_path = bytes(executable, strlen(executable)), blocked_args = bytes("", 0);
    table.process_forbidden = true;
    zorn_handle_t blocked = p.start(&ctx, &blocked_path, &blocked_args);
    assert(!blocked.index && !blocked.gen);
    table.process_forbidden = false;
    static const char args[] = "child\0white space\0\0";
    zorn_handle_t h = start(&p, &ctx, executable, args, sizeof args - 1);
    assert(await_status(&p, &ctx, h, true) == 24 && p.status(&ctx, h) == 24);
    const uint8_t out[] = {'o', 0, 'x'}, err[] = {'e', 0, 'y'};
    collect(p.out, &ctx, h, out, sizeof out); collect(p.err, &ctx, h, err, sizeof err);
    zorn_bytes_t relative = bytes("relative", 8), empty = bytes("", 0), bad_args = bytes("unterminated", 12);
    zorn_handle_t invalid = p.start(&ctx, &relative, &empty);
    assert(!invalid.index && !invalid.gen);
    zorn_bytes_t valid_path = bytes(executable, strlen(executable));
    invalid = p.start(&ctx, &valid_path, &bad_args);
    assert(!invalid.index && !invalid.gen);
    uint8_t data[4] = {0}; zorn_bytes_t b = bytes(data, sizeof data);
    const size_t bad[][2] = {{4, 1}, {5, 0}, {1, SIZE_MAX}, {SIZE_MAX, 1}};
    for (i = 0; i < 4; ++i) {
        assert(p.out(&ctx, h, &b, bad[i][0], bad[i][1]) == -EINVAL);
        assert(p.err(&ctx, h, &b, bad[i][0], bad[i][1]) == -EINVAL);
        assert(p.write(&ctx, h, &b, bad[i][0], bad[i][1]) == -EINVAL);
    }
    assert(p.close(&ctx, h)); stale(&p, &ctx, h);
    h = start(&p, &ctx, "/no/such/zorn-process", "", 0);
    assert(await_status(&p, &ctx, h, true) == -ENOENT && p.status(&ctx, h) == -ENOENT); assert(p.close(&ctx, h));
    static const char closed[] = "close-input\0";
    h = start(&p, &ctx, executable, closed, sizeof closed - 1); assert(await_status(&p, &ctx, h, false) == 0);
    int64_t result = 0; for (i = 0; i < 200; ++i) { result = p.write(&ctx, h, &b, 0, 1); if (result == -EPIPE) break; assert(result == 1 || result == -EAGAIN); pause_short(); }
    assert(result == -EPIPE); assert(p.close(&ctx, h));
    h = start(&p, &ctx, "/usr/bin/cat", "", 0); assert(await_status(&p, &ctx, h, false) == 0);
    zorn_resources_begin(&table);
    assert(p.close_stdin(&ctx, h) == 0 && p.close_stdin(&ctx, h) == -EPIPE);
    assert(p.write(&ctx, h, &b, 0, 1) == -EPIPE);
    zorn_resources_finish(&table, false);
    assert(p.write(&ctx, h, &b, 0, 1) == 1);
    zorn_resources_begin(&table);
    assert(p.close_stdin(&ctx, h) == 0);
    zorn_resources_finish(&table, true);
    assert(p.write(&ctx, h, &b, 0, 1) == -EPIPE);
    assert(await_status(&p, &ctx, h, true) == 1); assert(p.close(&ctx, h));
    h = start(&p, &ctx, "/usr/bin/cat", "", 0); assert(await_status(&p, &ctx, h, false) == 0);
    assert(p.close_stdin(&ctx, h) == 0 && p.close_stdin(&ctx, h) == -EPIPE);
    assert(p.write(&ctx, h, &b, 0, 1) == -EPIPE);
    assert(await_status(&p, &ctx, h, true) == 1); assert(p.close(&ctx, h));
    h = start(&p, &ctx, "/usr/bin/sleep", "30\0", 3); assert(await_status(&p, &ctx, h, false) == 0);
    zorn_resources_begin(&table); assert(p.close(&ctx, h)); stale(&p, &ctx, h);
    zorn_handle_t trial = start(&p, &ctx, "/usr/bin/sleep", "30\0", 3);
    assert(await_status(&p, &ctx, trial, false) == 0); zorn_resources_finish(&table, false);
    stale(&p, &ctx, trial); assert(p.status(&ctx, h) == 0); assert(p.close(&ctx, h));
    zorn_handle_t busy[16];
    for (i = 0; i < 16; ++i) busy[i] = start(&p, &ctx, "/usr/bin/sleep", "30\0", 3);
    for (i = 0; i < 16; ++i) assert(await_status(&p, &ctx, busy[i], false) == 0);
    h = start(&p, &ctx, "/usr/bin/true", "", 0);
    assert(await_status(&p, &ctx, h, true) == -EBUSY && p.close(&ctx, h));
    assert(p.close(&ctx, busy[0]));
    h = start(&p, &ctx, "/usr/bin/true", "", 0);
    assert(await_status(&p, &ctx, h, true) == 1 && p.close(&ctx, h));
    for (i = 1; i < 16; ++i) assert(p.close(&ctx, busy[i]));
    quick_children(&p, &ctx, 1);
    quick_children(&p, &ctx, 16);
    pipe_children(&p, &ctx);
    h = start(&p, &ctx, "/usr/bin/sleep", "30\0", 3); assert(await_status(&p, &ctx, h, false) == 0);
    zorn_resources_destroy(&table); alarm(0); return 0;
}
#else
int main(void) { return 0; }
#endif
