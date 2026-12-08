#define _XOPEN_SOURCE 700
#include "zorn_platform.h"
#include "zorn_host_base.h"
#include "zorn_resource.h"

#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define DIR "Handle<FileDir>"
#define FILE_HANDLE "Handle<File>"
#define IMPORT(name, args, result) {"zorn_files_" name, "fn zorn_files_" name "(" args ") caps [files] -> " result, "files"}
enum { ROOT, DIR_OPEN, OPEN, OPEN_ERROR, NEXT, READ, WRITE, SYNC, RENAME, UNLINK, CLOSE, DIR_CLOSE, IMPORT_COUNT };
static const zorn_import_t wanted[] = {
    IMPORT("root", "", DIR),
    IMPORT("dir_open", DIR ", in Bytes", DIR),
    IMPORT("open", DIR ", in Bytes, u32", FILE_HANDLE),
    IMPORT("open_error", DIR, "i64"),
    IMPORT("next", DIR ", inout Bytes, usize", "i64"),
    IMPORT("read", FILE_HANDLE ", inout Bytes, usize, usize", "i64"),
    IMPORT("write", FILE_HANDLE ", in Bytes, usize, usize", "i64"),
    IMPORT("sync", FILE_HANDLE ", bool", "i64"),
    IMPORT("rename", DIR ", in Bytes, " DIR ", in Bytes", "i64"),
    IMPORT("unlink", DIR ", in Bytes", "i64"),
    IMPORT("close", FILE_HANDLE, "bool"),
    IMPORT("dir_close", DIR, "bool"),
};
enum { F_READ = 1, F_WRITE = 2, F_CREATE = 4, F_EXCLUSIVE = 8, F_TRUNCATE = 16 };

typedef struct {
    zorn_handle_t (*root)(zorn_ctx_t *);
    zorn_handle_t (*dir_open)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *);
    zorn_handle_t (*open)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint32_t);
    int64_t (*open_error)(zorn_ctx_t *, zorn_handle_t);
    int64_t (*next)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t);
    int64_t (*read)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t, size_t);
    int64_t (*write)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, size_t, size_t);
    int64_t (*sync)(zorn_ctx_t *, zorn_handle_t, bool);
    int64_t (*rename)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, zorn_handle_t, const zorn_bytes_t *);
    int64_t (*unlink)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *);
    bool (*close)(zorn_ctx_t *, zorn_handle_t);
    bool (*dir_close)(zorn_ctx_t *, zorn_handle_t);
} api_t;

static zorn_bytes_t bytes(const void *p, size_t n)
{
    return (zorn_bytes_t){(uint8_t *)p, (uint32_t)n, (uint32_t)n};
}

static zorn_bytes_t name(const char *s)
{
    return bytes(s, strlen(s));
}

static api_t resolve(zorn_fnptr_t *slots)
{
    const char *const grants[] = {"files"}, *const wrong[] = {"stdout"};
    zorn_platform_error_t err = {0};
    for (size_t i = 0; i < IMPORT_COUNT; ++i) {
        assert(!zorn_platform_resolve(&wanted[i], 1, wrong, 1, true, slots, &err));
        assert(strcmp(err.code, "E_CAP_NOT_GRANTED") == 0);
        assert(!zorn_platform_resolve(&wanted[i], 1, grants, 1, false, slots, &err));
        assert(strcmp(err.code, "E_IMPORT_UNAVAILABLE") == 0);
    }
    assert(zorn_platform_resolve(wanted, IMPORT_COUNT, grants, 1, true, slots, &err));
    return (api_t){
        (zorn_handle_t (*)(zorn_ctx_t *))slots[ROOT],
        (zorn_handle_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *))slots[DIR_OPEN],
        (zorn_handle_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint32_t))slots[OPEN],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t))slots[OPEN_ERROR],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t))slots[NEXT],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, size_t, size_t))slots[READ],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, size_t, size_t))slots[WRITE],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, bool))slots[SYNC],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, zorn_handle_t, const zorn_bytes_t *))slots[RENAME],
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *))slots[UNLINK],
        (bool (*)(zorn_ctx_t *, zorn_handle_t))slots[CLOSE],
        (bool (*)(zorn_ctx_t *, zorn_handle_t))slots[DIR_CLOSE],
    };
}

static void exercise(bool valid)
{
    zorn_fnptr_t slots[IMPORT_COUNT] = {0};
    api_t f = resolve(slots);
    zorn_resources_t resources = {0};
    zorn_ctx_host_t host = {.resources = &resources};
    zorn_ctx_t ctx = {.imports = slots, .host = &host};
    zorn_handle_t root = f.root(&ctx);
    if (!valid) {
        assert(!zorn_resource_token(root));
        zorn_resources_destroy(&resources);
        return;
    }
    assert(zorn_resource_token(root));
    zorn_bytes_t missing = name("missing"), subname = name("sub"), link = name("link");
    zorn_bytes_t first = name("first"), second = name("second"), moved = name("moved");
    assert(!zorn_resource_token(f.open(&ctx, root, &missing, F_READ)));
    assert(f.open_error(&ctx, root) == -ENOENT);

    char long_name[256];
    memset(long_name, 'x', sizeof long_name);
    const char embedded[] = {'a', '\0', 'b'};
    zorn_bytes_t bad[] = {name(""), name("."), name(".."), name("a/b"),
                        bytes(embedded, sizeof embedded), bytes(long_name, sizeof long_name)};
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; ++i) {
        assert(!zorn_resource_token(f.open(&ctx, root, &bad[i], F_READ)));
        assert(f.open_error(&ctx, root) < 0);
        assert(!zorn_resource_token(f.dir_open(&ctx, root, &bad[i])));
        assert(f.unlink(&ctx, root, &bad[i]) < 0);
        assert(f.rename(&ctx, root, &bad[i], root, &moved) < 0);
        assert(f.rename(&ctx, root, &first, root, &bad[i]) < 0);
    }
    assert(!zorn_resource_token(f.open(&ctx, root, &link, F_READ)));
    assert(f.open_error(&ctx, root) < 0);
    assert(!zorn_resource_token(f.dir_open(&ctx, root, &link)));
    const uint32_t invalid_flags[] = {0, F_CREATE, F_EXCLUSIVE | F_WRITE, F_TRUNCATE | F_READ,
                                      F_WRITE | 32};
    for (size_t i = 0; i < sizeof invalid_flags / sizeof invalid_flags[0]; ++i) {
        assert(!zorn_resource_token(f.open(&ctx, root, &first, invalid_flags[i])));
        assert(f.open_error(&ctx, root) < 0);
    }
    zorn_handle_t sub = f.dir_open(&ctx, root, &subname);
    assert(zorn_resource_token(sub));
    zorn_handle_t out = f.open(&ctx, sub, &first, F_WRITE | F_CREATE | F_EXCLUSIVE);
    assert(zorn_resource_token(out));
    assert(!f.dir_close(&ctx, out));
    assert(!f.close(&ctx, sub));
    assert(!zorn_resource_token(f.open(&ctx, sub, &first, F_WRITE | F_CREATE | F_EXCLUSIVE)));
    assert(f.open_error(&ctx, sub) == -EEXIST);
    uint8_t data[5002];
    for (size_t i = 0; i < sizeof data; ++i) data[i] = (uint8_t)i;
    zorn_bytes_t source = bytes(data, sizeof data);
    assert(f.write(&ctx, out, &source, sizeof data, 0) == 0);
    assert(f.write(&ctx, out, &source, 1, 5000) == 4096);
    assert(f.write(&ctx, out, &source, 4097, 904) == 904);
    assert(f.write(&ctx, out, &source, sizeof data, 1) == -EINVAL);
    assert(f.write(&ctx, out, &source, SIZE_MAX, 1) == -EINVAL);
    assert(f.sync(&ctx, out, true) == 0);
    assert(f.sync(&ctx, out, false) == 0);
    assert(f.sync(&ctx, sub, true) == -EBADF);
    assert(f.sync(&ctx, sub, false) == -EBADF);
    int broken_fd = dup(zorn_resource_fd(&ctx, ZORN_RESOURCE_FILE, out));
    assert(broken_fd >= 0);
    zorn_handle_t broken = zorn_resource_adopt(&ctx, ZORN_RESOURCE_FILE, broken_fd);
    assert(zorn_resource_token(broken));
    assert(close(broken_fd) == 0);
    assert(f.sync(&ctx, broken, true) == -EBADF);
    assert(f.sync(&ctx, broken, false) == -EBADF);
    assert(f.close(&ctx, broken));
    assert(f.close(&ctx, out));
    assert(!f.close(&ctx, out));
    assert(f.sync(&ctx, out, true) == -EBADF);
    assert(f.sync(&ctx, out, false) == -EBADF);
    assert(f.write(&ctx, out, &source, 0, 1) < 0);
    zorn_handle_t in = f.open(&ctx, sub, &first, F_READ);
    assert(zorn_resource_token(in));
    assert(f.sync(&ctx, out, true) == -EBADF);
    assert(!f.close(&ctx, out));
    uint8_t result[5002];
    memset(result, 0xa5, sizeof result);
    zorn_bytes_t dest = bytes(result, sizeof result);
    assert(f.read(&ctx, in, &dest, sizeof result, 0) == 0);
    assert(f.read(&ctx, in, &dest, 1, 5000) == 4096);
    assert(f.read(&ctx, in, &dest, 4097, 905) == 904);
    assert(f.read(&ctx, in, &dest, 0, 1) == 0);
    assert(result[0] == 0xa5 && result[5001] == 0xa5);
    assert(memcmp(result + 1, data + 1, 5000) == 0);
    assert(f.read(&ctx, in, &dest, sizeof result, 1) == -EINVAL);
    assert(f.close(&ctx, in));
    assert(!f.close(&ctx, in));

    zorn_handle_t other = f.open(&ctx, root, &second, F_WRITE | F_CREATE | F_EXCLUSIVE);
    assert(zorn_resource_token(other));
    assert(f.close(&ctx, other));
    assert(f.rename(&ctx, sub, &first, root, &second) == -EEXIST);
    assert(f.rename(&ctx, sub, &first, root, &moved) == 0);
    assert(!zorn_resource_token(f.open(&ctx, sub, &first, F_READ)));
    assert(f.open_error(&ctx, sub) == -ENOENT);
    in = f.open(&ctx, root, &moved, F_READ);
    assert(zorn_resource_token(in) && f.close(&ctx, in));
    const uint8_t raw_name[] = {0xff, 0x80, 'x'};
    zorn_bytes_t raw = bytes(raw_name, sizeof raw_name);
    other = f.open(&ctx, root, &raw, F_WRITE | F_CREATE | F_EXCLUSIVE);
    assert(zorn_resource_token(other));
    assert(f.close(&ctx, other));
    assert(f.unlink(&ctx, root, &raw) == 0);

    uint8_t entry[256];
    zorn_bytes_t buf = bytes(entry, sizeof entry);
    assert(f.next(&ctx, root, &buf, 2) == -EINVAL);
    bool saw_second = false, saw_moved = false, saw_sub = false;
    int64_t n;
    while ((n = f.next(&ctx, root, &buf, 1)) > 0) {
        assert(n <= 255);
        if (n == 6 && memcmp(entry + 1, "second", 6) == 0) saw_second = true;
        if (n == 5 && memcmp(entry + 1, "moved", 5) == 0) saw_moved = true;
        if (n == 3 && memcmp(entry + 1, "sub", 3) == 0) saw_sub = true;
    }
    assert(n == 0 && saw_second && saw_moved && saw_sub);
    assert(f.next(&ctx, root, &buf, 1) == 0);
    assert(f.unlink(&ctx, root, &moved) == 0);
    assert(f.unlink(&ctx, root, &second) == 0);
    assert(f.unlink(&ctx, root, &moved) == -ENOENT);
    assert(f.dir_close(&ctx, sub));
    assert(!f.dir_close(&ctx, sub));
    assert(!f.close(&ctx, root));
    assert(f.dir_close(&ctx, root));
    assert(!f.dir_close(&ctx, root));
    zorn_resources_destroy(&resources);
}

static int child(const char *self, const char *root, const char *mode)
{
    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        if (root) assert(setenv("ZORN_FILES_ROOT", root, 1) == 0);
        else assert(unsetenv("ZORN_FILES_ROOT") == 0);
        execl("/proc/self/exe", self, mode, (char *)NULL);
        _exit(127);
    }
    int status;
    assert(waitpid(pid, &status, 0) == pid);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
}

int main(int argc, char **argv)
{
    if (argc == 2) {
        exercise(strcmp(argv[1], "valid") == 0);
        return 0;
    }
    char root[] = "/tmp/zorn-files-XXXXXX";
    assert(mkdtemp(root));
    char sub[sizeof root + 16], link[sizeof root + 16], missing[sizeof root + 16];
    assert(snprintf(sub, sizeof sub, "%s/sub", root) > 0);
    assert(snprintf(link, sizeof link, "%s/link", root) > 0);
    assert(snprintf(missing, sizeof missing, "%s/missing-root", root) > 0);
    assert(mkdir(sub, 0700) == 0);
    assert(symlink("sub", link) == 0);
    int failed = child(argv[0], NULL, "invalid");
    failed |= child(argv[0], "relative", "invalid");
    failed |= child(argv[0], missing, "invalid");
    failed |= child(argv[0], link, "invalid");
    failed |= child(argv[0], root, "valid");
    /* Clean up even when a child assertion fails. */
    char path[sizeof root + 32];
    const char *const leftovers[] = {"/sub/first", "/first", "/second", "/moved", "/\xff\x80x"};
    for (size_t i = 0; i < sizeof leftovers / sizeof leftovers[0]; ++i) {
        assert(snprintf(path, sizeof path, "%s%s", root, leftovers[i]) > 0);
        if (unlink(path) != 0) assert(errno == ENOENT);
    }
    assert(unlink(link) == 0);
    assert(rmdir(sub) == 0);
    assert(rmdir(root) == 0);
    return failed ? 1 : 0;
}
