#define _XOPEN_SOURCE 700
/* Native fixture: synchronize halfway through step one over the test socket on stdin. */
#include "zorn_rt.h"

#include <errno.h>
#include <unistd.h>

static void step_barrier(zorn_ctx_t *ctx, uint32_t site)
{
    char byte;
    ssize_t n;
    do n = write(STDIN_FILENO, "?", 1); while (n < 0 && errno == EINTR);
    if (n != 1) zorn_trap(ctx, ZORN_TRAP_ASSERT, site);
    do n = read(STDIN_FILENO, &byte, 1); while (n < 0 && errno == EINTR);
    if (n != 1) zorn_trap(ctx, ZORN_TRAP_ASSERT, site);
}

#define FIXTURE_COUNTER
#define COUNTER_IR H64("a4a4a4a4")
#define COUNTER_IMPORT IMPORT_LOG
#define COUNTER_CAP_NAME "log"
#define COUNTER_STEP STEP_BARRIER
#define COUNTER_DESTROY 1
#include "cell_fixture.h"
