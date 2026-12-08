#define _XOPEN_SOURCE 700
#include "zorn_rt.h"

#ifdef NO_POLL
#define zorn_safepoint(ctx, site) ((void)(ctx), (void)(site))
#include "cell_counter_spin.c"
#else
#include <errno.h>
#include <time.h>

static void delayed_safepoint(zorn_ctx_t *ctx, uint32_t site)
{
    if (atomic_load(&ctx->poll)) {
        struct timespec delay = { .tv_nsec = 250000000L };
        while (nanosleep(&delay, &delay) && errno == EINTR) {}
    }
    zorn_safepoint(ctx, site);
}
#define zorn_safepoint delayed_safepoint
#include "cell_counter_logspin.c"
#endif
