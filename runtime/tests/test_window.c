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
    const zorn_import_t relative_import = {
        "zorn_window_relative", "fn zorn_window_relative(Handle<Window>, bool) caps [window] -> i64", "window"};
    assert(zorn_platform_resolve(&relative_import, 1, grants, 1, false, &slot, NULL));
    int64_t (*relative)(zorn_ctx_t *, zorn_handle_t, bool) =
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, bool))slot;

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

    const uint32_t events[][3] = {
        {6, 0x800000, 0x7fffff}, {7, 0xffffff, 0}, {8, 1, 0},
        {9, 255, 0}, {10, 0xffffff, 1}, {11, 1, ENOTSUP}};
    for (size_t i = 0; i < sizeof events / sizeof events[0]; ++i) {
        assert(send(pair[1], events[i], sizeof events[i], 0) == (ssize_t)sizeof events[i]);
        assert(next(&ctx, window) == (int64_t)(((uint64_t)events[i][0] << 48) |
                                                ((uint64_t)events[i][1] << 24) | events[i][2]));
    }
    const uint32_t bad_events[][3] = {
        {6, 0x1000000, 0}, {8, 0, 0}, {8, 256, 0}, {9, 1, 1}, {11, 2, 0}, {12, 0, 0}};
    for (size_t i = 0; i < sizeof bad_events / sizeof bad_events[0]; ++i) {
        assert(send(pair[1], bad_events[i], sizeof bad_events[i], 0) == (ssize_t)sizeof bad_events[i]);
        assert(next(&ctx, window) == -EPROTO);
    }
    for (unsigned int enabled = 0; enabled <= 1; ++enabled) {
        uint32_t request[2];
        assert(relative(&ctx, window, enabled != 0) == 0);
        assert(recv(pair[1], request, sizeof request, 0) == (ssize_t)sizeof request);
        assert(request[0] == 7 && request[1] == enabled);
    }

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
    assert(relative(&ctx, window, true) == -EPIPE);
    assert(zorn_resource_close(&ctx, WINDOW_KIND, window));
    assert(next(&ctx, window) == -EBADF);
    assert(relative(&ctx, window, true) == -EBADF);
    zorn_resources_destroy(&table);
    return 0;
}
#else
int main(void) { return 0; }
#endif
