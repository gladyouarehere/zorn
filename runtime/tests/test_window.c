#define _XOPEN_SOURCE 700
#ifdef __linux__
#include "zorn_host_base.h"
#include "zorn_platform.h"
#include "zorn_resource.h"

#include <assert.h>
#include <errno.h>
#include <sys/socket.h>
#include <unistd.h>

/* The window provider owns this resource kind in providers/window/client.inc. */
#define WINDOW_KIND 0x57494e01u

int main(void)
{
    const zorn_import_t wanted = {
        "zorn_window_next", "fn zorn_window_next(Handle<Window>) caps [window] -> i64", "window"};
    const char *grants[] = {"window"};
    zorn_fnptr_t slot = NULL;
    assert(zorn_platform_resolve(&wanted, 1, grants, 1, false, &slot, NULL));
    int64_t (*next)(zorn_ctx_t *, zorn_handle_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t))slot;

    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    zorn_handle_t window = zorn_resource_adopt(&ctx, WINDOW_KIND, pair[0]);
    assert(zorn_resource_token(window));
    assert(next(&ctx, window) == -EAGAIN);

    const uint32_t malformed[] = {5, 0, 0};
    assert(send(pair[1], malformed, sizeof malformed, 0) == (ssize_t)sizeof malformed);
    assert(next(&ctx, window) == -EPROTO);

    /* Closing with this client packet unread makes Linux report a reset first. */
    assert(send(pair[0], "x", 1, 0) == 1);
    const uint32_t resize[] = {3, 640, 480};
    const uint32_t failure[] = {5, EPROTO, 0};
    assert(send(pair[1], resize, sizeof resize, 0) == (ssize_t)sizeof resize);
    assert(send(pair[1], failure, sizeof failure, 0) == (ssize_t)sizeof failure);
    assert(close(pair[1]) == 0);

    assert(next(&ctx, window) == ((INT64_C(3) << 48) | (INT64_C(640) << 24) | 480));
    assert(next(&ctx, window) == ((INT64_C(5) << 48) | ((int64_t)EPROTO << 24)));
    assert(next(&ctx, window) == -EPIPE);
    assert(next(&ctx, window) == -EPIPE);
    assert(zorn_resource_close(&ctx, WINDOW_KIND, window));
    assert(next(&ctx, window) == -EBADF);
    zorn_resources_destroy(&table);
    return 0;
}
#else
int main(void) { return 0; }
#endif
