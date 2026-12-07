#define _XOPEN_SOURCE 700
#include "agentlang_resource.h"
#include "agentlang_host_base.h"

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
    al_resources_t table = {0};
    al_ctx_host_t host = {.resources = &table};
    al_ctx_t ctx = {.host = &host};
    int p[2];
    assert(pipe(p) == 0);
    al_handle_t parent = al_resource_adopt(&ctx, AL_RESOURCE_EVENT, p[0]);
    assert(al_resource_token(parent));
    assert(al_resource_fd(&ctx, AL_RESOURCE_EVENT + 1, parent) == -1);
    assert(!al_resource_close(&ctx, AL_RESOURCE_EVENT + 1, parent));

    al_resources_begin(&table);
    assert(al_resource_close(&ctx, AL_RESOURCE_EVENT, parent));
    assert(al_resource_fd(&ctx, AL_RESOURCE_EVENT, parent) == -1);
    al_handle_t rejected = al_resource_adopt(&ctx, AL_RESOURCE_EVENT, p[1]);
    assert(write(al_resource_fd(&ctx, AL_RESOURCE_EVENT, rejected), "r", 1) == 1);
    al_resources_finish(&table, false);
    closed(p[1]);
    char byte = 0;
    assert(read(al_resource_fd(&ctx, AL_RESOURCE_EVENT, parent), &byte, 1) == 1 && byte == 'r');

    al_resources_begin(&table);
    assert(al_resource_close(&ctx, AL_RESOURCE_EVENT, parent));
    int fd = dup(p[0]);
    assert(fd >= 0);
    al_handle_t accepted = al_resource_adopt(&ctx, AL_RESOURCE_EVENT, fd);
    assert(accepted.index == rejected.index && accepted.gen != rejected.gen);
    al_resources_finish(&table, true);
    closed(p[0]);
    assert(!al_resource_close(&ctx, AL_RESOURCE_EVENT, parent));
    assert(!al_resource_close(&ctx, AL_RESOURCE_EVENT, rejected));
    assert(al_resource_fd(&ctx, AL_RESOURCE_EVENT, accepted) == fd);
    al_resources_destroy(&table);
    closed(fd);

    /* An auxiliary descriptor lives exactly as long as its slot's main one. */
    table = (al_resources_t){0};
    int q[2];
    assert(pipe(p) == 0 && pipe(q) == 0);
    al_handle_t plain = al_resource_adopt(&ctx, AL_RESOURCE_EVENT, p[0]);
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT, plain) == -1);
    al_handle_t pair = al_resource_adopt_aux(&ctx, AL_RESOURCE_EVENT, p[1], q[0]);
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT, pair) == q[0]);
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT + 1, pair) == -1);
    assert(al_resource_close(&ctx, AL_RESOURCE_EVENT, plain));
    closed(p[0]);
    al_resources_begin(&table); /* a trial close keeps both until it commits */
    assert(al_resource_close(&ctx, AL_RESOURCE_EVENT, pair));
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT, pair) == -1);
    al_resources_finish(&table, false);
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT, pair) == q[0]);
    al_resources_begin(&table);
    assert(al_resource_close(&ctx, AL_RESOURCE_EVENT, pair));
    assert(fcntl(q[0], F_GETFD) >= 0);
    al_resources_finish(&table, true);
    closed(p[1]);
    closed(q[0]);
    al_resources_begin(&table); /* a rolled-back trial adopt closes both */
    assert(pipe(p) == 0);
    al_handle_t trial = al_resource_adopt_aux(&ctx, AL_RESOURCE_EVENT, p[0], q[1]);
    assert(al_resource_aux_fd(&ctx, AL_RESOURCE_EVENT, trial) == q[1]);
    al_resources_finish(&table, false);
    closed(p[0]);
    closed(q[1]);
    assert(pipe(q) == 0); /* teardown closes both */
    al_handle_t kept = al_resource_adopt_aux(&ctx, AL_RESOURCE_EVENT, p[1], q[0]);
    assert(al_resource_token(kept));
    al_resources_destroy(&table);
    closed(p[1]);
    closed(q[0]);
    assert(!al_resource_token(al_resource_adopt_aux(&ctx, AL_RESOURCE_EVENT, -1, q[1])));
    closed(q[1]); /* a failed adoption still takes the auxiliary descriptor */

    /* A retired slot must never reissue its first identity, even under pressure. */
    for (unsigned i = 0; i < AL_RESOURCE_LIMIT; i++) table.slots[i].gen = UINT32_MAX - 1;
    assert(pipe(p) == 0);
    assert(!al_resource_token(al_resource_adopt(&ctx, AL_RESOURCE_EVENT, p[0])));
    closed(p[0]);
    close(p[1]);
    return 0;
}
