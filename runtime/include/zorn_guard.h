#ifndef ZORN_GUARD_H
#define ZORN_GUARD_H

#include "zorn_rt.h"
#include <signal.h>

#ifndef ZORN_GUARD_FORCE_SIGNAL
#define ZORN_GUARD_FORCE_SIGNAL SIGUSR2
#endif

enum { ZORN_GUARD_OK, ZORN_GUARD_TRAP, ZORN_GUARD_SIGNAL };

/* Site of the stack check on the guard's own frame before the guarded call.
 * It is never an index into a trap-site table. */
#define ZORN_GUARD_DISPATCH_SITE UINT32_MAX

typedef struct zorn_guard zorn_guard_t;
typedef void (*zorn_guard_fn)(zorn_ctx_t *ctx, void *arg);
typedef struct zorn_guard_result {
    uint32_t kind, code, site;
    int signo;
    bool tainted, forced;
    uint64_t elapsed_ns;
} zorn_guard_result_t;

/* Create, run and destroy on the same dedicated pthread. Zero selects its full
 * writable stack; a smaller budget still has to accommodate the ABI reserve.
 * Host/provider native stack use must be qualified for the linked profile. */
zorn_guard_t *zorn_guard_create(zorn_ctx_t *ctx, size_t usable_stack_bytes);
void zorn_guard_destroy(zorn_guard_t *guard);
void zorn_guard_run(zorn_guard_t *guard, zorn_guard_fn fn, void *arg,
                  uint32_t deadline_ms, zorn_guard_result_t *out);
_Noreturn void zorn_guard_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site);
void zorn_guard_safepoint(zorn_ctx_t *ctx, uint32_t site);
/* __stack_chk_fail of the production host: leaves an armed activation on this
 * thread as a tier-2 SIGABRT fault; returns when none is armed here. */
void zorn_guard_stack_smash(void);
/* May be called from other threads until destroy starts. */
bool zorn_guard_request(zorn_guard_t *guard, uint32_t poll_flags);
void zorn_guard_set_grace(zorn_guard_t *guard, uint32_t ms);

#endif
