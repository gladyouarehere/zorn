#define _GNU_SOURCE
#ifdef __linux__
#include "zorn_host_base.h"
#include "zorn_platform.h"
#include "zorn_resource.h"

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#include "../../providers/desktop/desktop.h"

static const zorn_import_t imports[] = {
    {"zorn_desktop_open", "fn zorn_desktop_open() caps [desktop] -> Handle<DesktopSession>", "desktop"},
    {"zorn_desktop_events", "fn zorn_desktop_events(Handle<DesktopSession>, inout Bytes, usize, usize) caps [desktop] -> i64", "desktop"},
    {"zorn_desktop_submit", "fn zorn_desktop_submit(Handle<DesktopSession>, in Bytes, usize, usize, u64) caps [desktop] -> i64", "desktop"},
    {"zorn_desktop_epoch", "fn zorn_desktop_epoch(Handle<DesktopSession>) caps [desktop] -> u64", "desktop"},
    {"zorn_desktop_close", "fn zorn_desktop_close(Handle<DesktopSession>) caps [desktop] -> bool", "desktop"},
};

typedef zorn_handle_t (*open_fn)(zorn_ctx_t *);
typedef int64_t (*events_fn)(zorn_ctx_t *, zorn_handle_t, zorn_bytes_t *, uint64_t, uint64_t);
typedef int64_t (*submit_fn)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint64_t, uint64_t, uint64_t);
typedef uint64_t (*epoch_fn)(zorn_ctx_t *, zorn_handle_t);
typedef bool (*close_fn)(zorn_ctx_t *, zorn_handle_t);

static void send_packet(int fd, const zorn_desktop_msg_t *msg, const void *payload)
{
    char packet[64];
    assert(sizeof *msg + msg->len <= sizeof packet);
    memcpy(packet, msg, sizeof *msg);
    if (msg->len) memcpy(packet + sizeof *msg, payload, msg->len);
    assert(send(fd, packet, sizeof *msg + msg->len, 0) == (ssize_t)(sizeof *msg + msg->len));
}

static void anchor(int listener)
{
    int fd = accept(listener, NULL, NULL);
    assert(fd >= 0);
    const char batch[] = "{\"seq\":1}";
    const zorn_desktop_msg_t hello = {ZORN_DESKTOP_HELLO, 0, 0, ZORN_DESKTOP_PROTOCOL, 7, 16};
    const zorn_desktop_msg_t events = {ZORN_DESKTOP_BATCH, 0, sizeof batch - 1, ZORN_DESKTOP_PROTOCOL, 7, 0};
    send_packet(fd, &hello, NULL);
    send_packet(fd, &events, batch);
    char packet[64];
    ssize_t n = recv(fd, packet, sizeof packet, 0);
    zorn_desktop_msg_t msg;
    assert(n == (ssize_t)(sizeof msg + 8));
    memcpy(&msg, packet, sizeof msg);
    assert(msg.type == ZORN_DESKTOP_SUBMIT && !msg.status && msg.len == 8 && msg.epoch == 7);
    assert(!memcmp(packet + sizeof msg, "PROPOSAL", 8));
    /* The stale and oversize proposals must not reach the anchor. */
    n = recv(fd, packet, sizeof packet, 0);
    memcpy(&msg, packet, sizeof msg);
    assert(n == (ssize_t)sizeof msg && msg.type == ZORN_DESKTOP_CLOSE);
    _exit(0);
}

static void listen_at(int fd, const char *path)
{
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    size_t n = strlen(path);
    assert(n < sizeof address.sun_path);
    memcpy(address.sun_path, path, n + 1);
    assert(bind(fd, (struct sockaddr *)&address, sizeof address) == 0);
    assert(listen(fd, 1) == 0);
}

int main(void)
{
    char dir[] = "/tmp/zorn-desktop-test-XXXXXX";
    char path[256];
    assert(mkdtemp(dir));
    snprintf(path, sizeof path, "%s/zorn-desktop.sock", dir);
    assert(setenv("ZORN_DESKTOP_SOCKET", path, 1) == 0);
    assert(setenv("ZORN_DESKTOP_BATCH_BUDGET", "64", 1) == 0);
    assert(setenv("ZORN_DESKTOP_SUBMIT_BUDGET", "16", 1) == 0);
    zorn_platform_init_endpoints();
    int listener = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    assert(listener >= 0);
    listen_at(listener, path);
    pid_t child = fork();
    assert(child >= 0);
    if (!child) anchor(listener);

    const char *grants[] = {"desktop"};
    zorn_fnptr_t slot[5];
    for (size_t i = 0; i < 5; i++)
        assert(zorn_platform_resolve(&imports[i], 1, grants, 1, false, &slot[i], NULL));
    open_fn open_session = (open_fn)slot[0];
    events_fn events = (events_fn)slot[1];
    submit_fn submit = (submit_fn)slot[2];
    epoch_fn epoch = (epoch_fn)slot[3];
    close_fn close_session = (close_fn)slot[4];

    /* The grant is mandatory: the same import without `desktop` cannot resolve,
     * and an unregistered import is unavailable even with the grant. */
    {
        const char *none[] = {"log"};
        zorn_fnptr_t denied;
        zorn_platform_error_t err = {0};
        assert(!zorn_platform_resolve(&imports[0], 1, none, 1, false, &denied, &err));
        assert(err.code && !strcmp(err.code, "E_CAP_NOT_GRANTED"));
        const zorn_import_t unknown = {"zorn_desktop_unknown", "fn zorn_desktop_unknown() caps [desktop] -> void", "desktop"};
        assert(!zorn_platform_resolve(&unknown, 1, grants, 1, false, &denied, &err));
        assert(err.code && !strcmp(err.code, "E_IMPORT_UNAVAILABLE"));
    }

    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    zorn_handle_t h = open_session(&ctx);
    assert(h.gen);
    assert(epoch(&ctx, h) == 0);

    unsigned char scratch[64];
    memset(scratch, 0, sizeof scratch);
    zorn_bytes_t batch = {scratch, sizeof scratch, sizeof scratch};
    int64_t n = -EAGAIN;
    for (unsigned i = 0; i < 1000 && n == -EAGAIN; i++) {
        n = events(&ctx, h, &batch, 0, batch.len);
        if (n == -EAGAIN) usleep(1000);
    }
    assert(n == 9 && !memcmp(batch.data, "{\"seq\":1}", 9));
    assert(epoch(&ctx, h) == 7);
    assert(events(&ctx, h, &batch, 0, batch.len) == -EAGAIN);

    /* Host-side refusal, before any packet: stale epoch, then the budget. */
    assert(submit(&ctx, h, &batch, 0, 8, 6) == -ESTALE);
    assert(submit(&ctx, h, &batch, 0, batch.len, 7) == -ENOSPC);
    memcpy(batch.data, "PROPOSAL", 8);
    assert(submit(&ctx, h, &batch, 0, 8, 7) == 0);
    assert(close_session(&ctx, h));
    assert(!close_session(&ctx, h));

    int status = 0;
    assert(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    close(listener);
    unlink(path);
    rmdir(dir);
    return 0;
}
#else
int main(void) { return 0; }
#endif
