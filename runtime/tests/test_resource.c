#define _XOPEN_SOURCE 700
#include "zorn_resource.h"
#include "zorn_host_base.h"

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>

static void closed(int fd)
{
    assert(fcntl(fd, F_GETFD) == -1 && errno == EBADF);
}

int main(void)
{
    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    int p[2];
    assert(pipe(p) == 0);
    zorn_handle_t parent = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, p[0]);
    assert(zorn_resource_token(parent));
    assert(zorn_resource_fd(&ctx, ZORN_RESOURCE_EVENT + 1, parent) == -1);
    assert(!zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT + 1, parent));

    zorn_resources_begin(&table);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, parent));
    assert(zorn_resource_fd(&ctx, ZORN_RESOURCE_EVENT, parent) == -1);
    zorn_handle_t rejected = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, p[1]);
    assert(write(zorn_resource_fd(&ctx, ZORN_RESOURCE_EVENT, rejected), "r", 1) == 1);
    zorn_resources_finish(&table, false);
    closed(p[1]);
    char byte = 0;
    assert(read(zorn_resource_fd(&ctx, ZORN_RESOURCE_EVENT, parent), &byte, 1) == 1 && byte == 'r');

    zorn_resources_begin(&table);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, parent));
    int fd = dup(p[0]);
    assert(fd >= 0);
    zorn_handle_t accepted = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, fd);
    assert(accepted.index == rejected.index && accepted.gen != rejected.gen);
    zorn_resources_finish(&table, true);
    closed(p[0]);
    assert(!zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, parent));
    assert(!zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, rejected));
    assert(zorn_resource_fd(&ctx, ZORN_RESOURCE_EVENT, accepted) == fd);
    zorn_resources_destroy(&table);
    closed(fd);

    /* An auxiliary descriptor lives exactly as long as its slot's main one. */
    table = (zorn_resources_t){0};
    int q[2];
    assert(pipe(p) == 0 && pipe(q) == 0);
    zorn_handle_t plain = zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, p[0]);
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT, plain) == -1);
    zorn_handle_t pair = zorn_resource_adopt_aux(&ctx, ZORN_RESOURCE_EVENT, p[1], q[0]);
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT, pair) == q[0]);
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT + 1, pair) == -1);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, plain));
    closed(p[0]);
    zorn_resources_begin(&table); /* a trial close keeps both until it commits */
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, pair));
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT, pair) == -1);
    zorn_resources_finish(&table, false);
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT, pair) == q[0]);
    zorn_resources_begin(&table);
    assert(zorn_resource_close(&ctx, ZORN_RESOURCE_EVENT, pair));
    assert(fcntl(q[0], F_GETFD) >= 0);
    zorn_resources_finish(&table, true);
    closed(p[1]);
    closed(q[0]);
    zorn_resources_begin(&table); /* a rolled-back trial adopt closes both */
    assert(pipe(p) == 0);
    zorn_handle_t trial = zorn_resource_adopt_aux(&ctx, ZORN_RESOURCE_EVENT, p[0], q[1]);
    assert(zorn_resource_aux_fd(&ctx, ZORN_RESOURCE_EVENT, trial) == q[1]);
    zorn_resources_finish(&table, false);
    closed(p[0]);
    closed(q[1]);
    assert(pipe(q) == 0); /* teardown closes both */
    zorn_handle_t kept = zorn_resource_adopt_aux(&ctx, ZORN_RESOURCE_EVENT, p[1], q[0]);
    assert(zorn_resource_token(kept));
    zorn_resources_destroy(&table);
    closed(p[1]);
    closed(q[0]);
    assert(!zorn_resource_token(zorn_resource_adopt_aux(&ctx, ZORN_RESOURCE_EVENT, -1, q[1])));
    closed(q[1]); /* a failed adoption still takes the auxiliary descriptor */

    /* A retired slot must never reissue its first identity, even under pressure. */
    for (unsigned i = 0; i < ZORN_RESOURCE_LIMIT; i++) table.slots[i].gen = UINT32_MAX - 1;
    assert(pipe(p) == 0);
    assert(!zorn_resource_token(zorn_resource_adopt(&ctx, ZORN_RESOURCE_EVENT, p[0])));
    closed(p[0]);
    close(p[1]);
    return 0;
}
