#define _XOPEN_SOURCE 700
#include "event.h"
#include "zorn_native.h"
#include "zorn_resource.h"

#include <errno.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/eventfd.h>
#endif

ZORN_SERVICE zorn_handle_t zorn_event_open(zorn_ctx_t *ctx)
{
#ifdef __linux__
    long fd = syscall(SYS_eventfd2, 0, EFD_NONBLOCK | EFD_CLOEXEC);
    return zorn_resource_adopt(ctx, ZORN_RESOURCE_EVENT, (int)fd);
#else
    (void)ctx;
    return (zorn_handle_t){0};
#endif
}

ZORN_SERVICE int64_t zorn_event_add(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t value)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_EVENT, h);
    if (fd < 0) return -EBADF;
    return ZORN_SYS_WRITE(fd, &value, sizeof value) < 0 ? -(int64_t)errno : 0;
}

ZORN_SERVICE int64_t zorn_event_take(zorn_ctx_t *ctx, zorn_handle_t h)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_EVENT, h);
    if (fd < 0) return -EBADF;
    uint64_t value;
    if (ZORN_SYS_READ(fd, &value, sizeof value) < 0) return -(int64_t)errno;
    return value > INT64_MAX ? INT64_MAX : (int64_t)value;
}

ZORN_SERVICE bool zorn_event_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    return zorn_resource_close(ctx, ZORN_RESOURCE_EVENT, h);
}
