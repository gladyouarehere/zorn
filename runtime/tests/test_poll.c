#define _XOPEN_SOURCE 700
#include "zorn_resource.h"
#include "zorn_host_base.h"

#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <unistd.h>

#define MS UINT64_C(1000000)

static void recorded_input(void)
{
    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    int a[2], b[2];
    assert(pipe(a) == 0 && pipe(b) == 0);
    zorn_handle_t first = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, a[0]);
    zorn_handle_t second = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, b[0]);
    uint64_t now = 1000 * MS;

    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, first, 4, POLLIN) == 0);
    assert(zorn_resources_poll_timer(&ctx, 9, 10, now) == 0);
    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, second, 1, POLLIN) == 0);
    assert(zorn_resources_poll_timer(&ctx, 2, 10, now) == 0);
    assert(zorn_resources_poll_timer(&ctx, 2, 0, now) == -EEXIST);
    assert(zorn_resources_poll_timer(&ctx, 0, 0, now) == -EINVAL);
    assert(zorn_resources_poll_timer(&ctx, UINT64_MAX, 0, now) == -EINVAL);
    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT + 1, first, 3, POLLIN) == -EBADF);
    assert(zorn_resources_poll_next(&ctx, now) == 0);

    zorn_resources_poll_wait(&ctx, 30, now);
    struct pollfd fds[ZORN_POLL_LIMIT];
    uint64_t deadline;
    assert(zorn_resources_poll_fds(&table, fds, &deadline) == 2);
    assert(deadline == now + 10 * MS);
    assert(write(a[1], "a", 1) == 1 && write(b[1], "b", 1) == 1);
    assert(zorn_resources_poll_next(&ctx, now + 10 * MS) == 1);
    assert(zorn_resources_poll_next(&ctx, now + 10 * MS) == 2);
    assert(zorn_resources_poll_next(&ctx, now + 10 * MS) == 4);
    assert(zorn_resources_poll_next(&ctx, now + 10 * MS) == 9);
    assert(zorn_resources_poll_next(&ctx, now + 10 * MS) == 0);

    assert(zorn_resources_poll_timer(&ctx, 20, 1, now) == 0);
    assert(zorn_resources_poll_cancel(&ctx, 20));
    assert(!zorn_resources_poll_cancel(&ctx, 20));
    assert(zorn_resources_poll_next(&ctx, now + MS) == 0);
    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, first, 21, POLLIN) == 0);
    zorn_resources_begin(&table);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, first));
    assert(zorn_resources_poll_timer(&ctx, 22, 0, now) == 0);
    zorn_resources_poll_wait(&ctx, 1, now);
    zorn_resources_finish(&table, false);
    assert(table.poll.wait_deadline_ns == now + 30 * MS);
    assert(zorn_resources_poll_next(&ctx, now) == 21);
    assert(zorn_resources_poll_next(&ctx, now) == 0);

    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, first, 23, POLLIN) == 0);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, first));
    assert(zorn_resources_poll_next(&ctx, now) == 0);
    int replacement = dup(b[0]);
    assert(replacement >= 0);
    zorn_handle_t newer = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, replacement);
    assert(newer.index == first.index && newer.gen != first.gen);
    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, first, 24, POLLIN) == -EBADF);
    assert(zorn_resources_poll_watch(&ctx, ZORN_RESOURCE_EVENT, newer, 24, POLLIN) == 0);
    assert(zorn_resources_poll_next(&ctx, now) == 24);

    zorn_resources_destroy(&table);
    close(a[1]);
    close(b[1]);
}

int main(void)
{
    recorded_input();
    recorded_input();
    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    for (uint64_t id = 1; id <= ZORN_POLL_LIMIT; id++)
        assert(zorn_resources_poll_timer(&ctx, id, 100, 0) == 0);
    assert(zorn_resources_poll_timer(&ctx, ZORN_POLL_LIMIT + 1, 0, 0) == -ENOSPC);
    assert(zorn_resources_poll_cancel(&ctx, 17));
    assert(zorn_resources_poll_timer(&ctx, ZORN_POLL_LIMIT + 1, 0, 0) == 0);
    assert(zorn_resources_poll_next(&ctx, 0) == ZORN_POLL_LIMIT + 1);
    zorn_resources_poll_wait(&ctx, 1, UINT64_MAX - 1);
    assert(table.poll.wait_deadline_ns == UINT64_MAX);
    return 0;
}
