#define _XOPEN_SOURCE 700
#define _GNU_SOURCE
#include "zorn_guard.h"
#include "zorn_host_base.h"
#include "zorn_native.h"
#include "zorn_platform.h"

#include <pthread.h>
#include <setjmp.h>
#include <stdlib.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

#define NS_PER_SEC UINT64_C(1000000000)
#define NS_PER_MS UINT64_C(1000000)
/* Watchdog period: a quarter of the latest deadline, within these bounds. */
#define WATCH_MIN_NS (NS_PER_MS / 4)
#define WATCH_MAX_NS (10 * NS_PER_MS)
/* While an activation runs, the published cell clock is refreshed this often. */
#define CLOCK_REFRESH_NS NS_PER_MS

struct zorn_guard {
    zorn_ctx_t *ctx;
    pthread_t cell, watchdog;
    pthread_mutex_t delivery;
    _Atomic bool stop, force_pending, jump_ready;
    _Atomic uint64_t deadline, epoch; /* odd while accepting requests */
    _Atomic uint64_t period;
    _Atomic uint32_t grace_ms;
    uint64_t escalate_at;
    stack_t alt, previous_alt;
    zorn_landing_t landing;
    sigset_t interrupted_mask;
    volatile sig_atomic_t signo, forced, smashed;
    uint32_t code, site;
};

static _Thread_local _Atomic(zorn_guard_t *) owner;
static _Atomic bool tainted;
_Static_assert(ATOMIC_POINTER_LOCK_FREE == 2 && ATOMIC_BOOL_LOCK_FREE == 2,
               "signal handler requires lock-free atomics");
static const int signals[] = { SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT, ZORN_GUARD_FORCE_SIGNAL };
#define SIGNAL_COUNT (sizeof(signals) / sizeof(signals[0]))
static struct sigaction previous[SIGNAL_COUNT];
static pthread_mutex_t dispositions = PTHREAD_MUTEX_INITIALIZER;
static unsigned users;

static uint64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * NS_PER_SEC + (uint64_t)t.tv_nsec;
}

static void backstop(int signo, siginfo_t *info, void *context)
{
    (void)info;
    zorn_guard_t *g = atomic_load(&owner);
    bool forced = g && signo == ZORN_GUARD_FORCE_SIGNAL && atomic_exchange(&g->force_pending, false);
    if (g && atomic_exchange(&g->jump_ready, false)) {
        g->interrupted_mask = ((ucontext_t *)context)->uc_sigmask;
        g->signo = signo;
        g->forced = forced;
        atomic_store(&tainted, true);
        ZORN_LANDING_JUMP(g->landing);
    }
    if (forced) return; /* Delivery raced with a completed call. */
    struct sigaction def = { .sa_handler = SIG_DFL };
    sigemptyset(&def.sa_mask);
    sigaction(signo, &def, NULL);
    raise(signo);
}

static bool install(void)
{
    struct sigaction action = { .sa_sigaction = backstop, .sa_flags = SA_SIGINFO | SA_ONSTACK };
    sigfillset(&action.sa_mask);
    pthread_mutex_lock(&dispositions);
    if (!users) {
        size_t i = 0;
        for (; i < SIGNAL_COUNT; ++i)
            if (sigaction(signals[i], &action, &previous[i]) != 0) break;
        if (i != SIGNAL_COUNT) {
            while (i) { --i; sigaction(signals[i], &previous[i], NULL); }
            pthread_mutex_unlock(&dispositions);
            return false;
        }
    }
    ++users;
    pthread_mutex_unlock(&dispositions);
    return true;
}

static void uninstall(void)
{
    pthread_mutex_lock(&dispositions);
    if (!--users)
        for (size_t i = 0; i < SIGNAL_COUNT; ++i) sigaction(signals[i], &previous[i], NULL);
    pthread_mutex_unlock(&dispositions);
}

static bool stack_limit(size_t budget, uintptr_t *limit)
{
#ifdef __linux__
    /* The initial thread may grow its stack on demand; its rlimit is not a mapping. */
    if (gettid() == getpid()) return false;
    pthread_attr_t attr;
    if (pthread_getattr_np(pthread_self(), &attr)) return false;
    void *base;
    size_t size, guard;
    bool known = !pthread_attr_getstack(&attr, &base, &size) &&
                 !pthread_attr_getguardsize(&attr, &guard);
    pthread_attr_destroy(&attr);
    if (!known) return false;
    uintptr_t low = (uintptr_t)base;
    if (guard >= size || size > UINTPTR_MAX - low) return false;
    uintptr_t high = low + size;
    low += guard; /* Conservative even on libcs reporting guard pages separately. */
    if (budget) {
        if (budget > high - low) return false;
        low = high - budget;
    }
    const size_t reserve = 2 * ZORN_STACK_FRAME_MAX + ZORN_STACK_HOST_MAX;
    uintptr_t frame = (uintptr_t)__builtin_frame_address(0);
    if (high - low <= reserve || frame >= high || frame < low + reserve) return false;
    *limit = low + reserve;
    return true;
#else
    (void)budget;
    (void)limit;
    return false;
#endif
}

/* Arming makes no system call, so a new deadline is first seen within one
 * period; after that the watchdog sleeps exactly until the next event. */
static void *watch(void *arg)
{
    zorn_guard_t *g = arg;
    while (!atomic_load(&g->stop)) {
        uint64_t wait = atomic_load_explicit(&g->period, memory_order_relaxed);
        if (atomic_load(&g->epoch) & 1) {
            zorn_platform_clock_refresh();
            if (wait > CLOCK_REFRESH_NS) wait = CLOCK_REFRESH_NS;
        }
        if (atomic_load(&g->deadline)) {
            pthread_mutex_lock(&g->delivery);
            uint64_t deadline = atomic_load(&g->deadline);
            if ((atomic_load(&g->epoch) & 1) && deadline) {
                uint64_t now = now_ns(), next = deadline;
                if (now >= deadline) {
                    if (!g->escalate_at) {
                        atomic_fetch_or(&g->ctx->poll, ZORN_POLL_DEADLINE);
                        g->escalate_at = now + NS_PER_MS * atomic_load(&g->grace_ms);
                    } else if (now >= g->escalate_at) {
                        atomic_store(&g->deadline, 0);
                        atomic_store(&g->force_pending, true);
                        if (pthread_kill(g->cell, ZORN_GUARD_FORCE_SIGNAL)) abort();
                    }
                    next = g->escalate_at;
                }
                if (next > now && next - now < wait) wait = next - now;
            }
            pthread_mutex_unlock(&g->delivery);
        }
        if (wait < WATCH_MIN_NS) wait = WATCH_MIN_NS;
        const struct timespec t = { .tv_sec = (time_t)(wait / NS_PER_SEC),
                                    .tv_nsec = (long)(wait % NS_PER_SEC) };
        nanosleep(&t, NULL);
    }
    return NULL;
}

zorn_guard_t *zorn_guard_create(zorn_ctx_t *ctx, size_t usable_stack_bytes)
{
    uintptr_t limit;
    sigset_t mask;
    if (!ctx || !ctx->host || atomic_load(&owner) || !stack_limit(usable_stack_bytes, &limit) ||
        pthread_sigmask(SIG_SETMASK, NULL, &mask)) return NULL;
    for (size_t i = 0; i < SIGNAL_COUNT; ++i)
        if (sigismember(&mask, signals[i])) return NULL;

    zorn_guard_t *g = calloc(1, sizeof(*g));
    if (!g) return NULL;
    g->ctx = ctx;
    g->cell = pthread_self();
    atomic_init(&g->epoch, 0);
    atomic_init(&g->jump_ready, false);
    atomic_init(&g->stop, false);
    atomic_init(&g->force_pending, false);
    atomic_init(&g->deadline, 0);
    atomic_init(&g->period, WATCH_MAX_NS);
    atomic_init(&g->grace_ms, 100);
    g->alt.ss_size = (size_t)SIGSTKSZ;
    if (g->alt.ss_size < 65536) g->alt.ss_size = 65536;
    g->alt.ss_sp = malloc(g->alt.ss_size);
    if (!g->alt.ss_sp) goto fail;
    if (pthread_mutex_init(&g->delivery, NULL)) goto free_stack;
    if (sigaltstack(&g->alt, &g->previous_alt)) goto free_lock;
    if (!install()) goto restore_stack;
    if (pthread_create(&g->watchdog, NULL, watch, g)) goto restore_handlers;
    ctx->stack_limit = limit;
    ((zorn_ctx_host_t *)ctx->host)->guard = g;
    atomic_store(&owner, g);
    return g;

restore_handlers:
    uninstall();
restore_stack:
    sigaltstack(&g->previous_alt, NULL);
free_lock:
    pthread_mutex_destroy(&g->delivery);
free_stack:
    free(g->alt.ss_sp);
fail:
    free(g);
    return NULL;
}

void zorn_guard_destroy(zorn_guard_t *g)
{
    atomic_store(&g->stop, true);
    pthread_join(g->watchdog, NULL);
    atomic_store(&owner, NULL);
    ((zorn_ctx_host_t *)g->ctx->host)->guard = NULL;
    uninstall();
    sigaltstack(&g->previous_alt, NULL);
    pthread_mutex_destroy(&g->delivery);
    free(g->alt.ss_sp);
    free(g);
}

void zorn_guard_set_grace(zorn_guard_t *g, uint32_t ms)
{
    atomic_store(&g->grace_ms, ms);
}

bool zorn_guard_request(zorn_guard_t *g, uint32_t flags)
{
    uint64_t epoch = atomic_load(&g->epoch);
    if (!(epoch & 1)) return false;
    pthread_mutex_lock(&g->delivery);
    bool running = atomic_load(&g->epoch) == epoch;
    if (running) atomic_fetch_or(&g->ctx->poll, flags);
    pthread_mutex_unlock(&g->delivery);
    return running;
}

ZORN_LANDING_JUMPER _Noreturn void zorn_guard_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    zorn_guard_t *g = ((zorn_ctx_host_t *)ctx->host)->guard;
    atomic_store(&g->jump_ready, false);
    g->code = code;
    g->site = site;
    ZORN_LANDING_JUMP(g->landing);
}

ZORN_LANDING_JUMPER void zorn_guard_stack_smash(void)
{
    zorn_guard_t *g = atomic_load(&owner);
    if (!g || !atomic_exchange(&g->jump_ready, false)) return;
    /* No signal was delivered, so the thread's mask needs no restoring. */
    g->signo = SIGABRT;
    g->smashed = 1;
    atomic_store(&tainted, true);
    ZORN_LANDING_JUMP(g->landing);
}

ZORN_SERVICE void zorn_guard_safepoint(zorn_ctx_t *ctx, uint32_t site)
{
    uint32_t flags = atomic_exchange(&ctx->poll, 0);
    if (flags & ZORN_POLL_DEADLINE) zorn_guard_trap(ctx, ZORN_TRAP_DEADLINE, site);
    if (flags & ZORN_POLL_INTERRUPT) zorn_guard_trap(ctx, ZORN_TRAP_INTERRUPT, site);
}

ZORN_SERVICE void zorn_guard_run(zorn_guard_t *g, zorn_guard_fn fn, void *arg, uint32_t deadline_ms,
                             zorn_guard_result_t *out)
{
    uint64_t start = zorn_platform_clock_refresh();
    uint64_t epoch = atomic_load_explicit(&g->epoch, memory_order_relaxed) + 1;
    g->signo = g->forced = g->smashed = 0;
    g->code = g->site = 0;
    g->escalate_at = 0;
    if (deadline_ms) {
        uint64_t period = NS_PER_MS * deadline_ms / 4;
        period = period < WATCH_MIN_NS ? WATCH_MIN_NS : period > WATCH_MAX_NS ? WATCH_MAX_NS : period;
        atomic_store_explicit(&g->period, period, memory_order_relaxed);
    }
    if (ZORN_LANDING_SET(g->landing) == 0) {
        atomic_store_explicit(&g->jump_ready, true, memory_order_release);
        if (deadline_ms)
            atomic_store_explicit(&g->deadline, start + NS_PER_MS * deadline_ms, memory_order_relaxed);
        atomic_store_explicit(&g->ctx->poll, 0, memory_order_relaxed);
        /* Readers that observe this activation must see its initialized deadline and poll. */
        atomic_store_explicit(&g->epoch, epoch, memory_order_release);
        /* zorn_stack_check, with a direct call: the dispatcher's trap edge is
         * part of the qualified native closure. */
        if ((uintptr_t)__builtin_frame_address(0) < g->ctx->stack_limit)
            zorn_guard_trap(g->ctx, ZORN_TRAP_STACK_OVERFLOW, ZORN_GUARD_DISPATCH_SITE);
        fn(g->ctx, arg);
        atomic_store_explicit(&g->jump_ready, false, memory_order_release);
    }
    if (g->signo && !g->smashed) pthread_sigmask(SIG_SETMASK, &g->interrupted_mask, NULL);
    pthread_mutex_lock(&g->delivery);
    atomic_store_explicit(&g->epoch, epoch + 1, memory_order_release);
    if (deadline_ms) atomic_store_explicit(&g->deadline, 0, memory_order_relaxed);
    pthread_mutex_unlock(&g->delivery);
    /* A queued force belongs to this epoch, even if native code blocked it. */
    if (atomic_load(&g->force_pending)) {
        sigset_t force, old;
        int signo;
        sigemptyset(&force);
        sigaddset(&force, ZORN_GUARD_FORCE_SIGNAL);
        pthread_sigmask(SIG_BLOCK, &force, &old);
        if (atomic_exchange(&g->force_pending, false) && sigwait(&force, &signo)) abort();
        pthread_sigmask(SIG_SETMASK, &old, NULL);
    }
    *out = (zorn_guard_result_t){ .kind = g->signo ? ZORN_GUARD_SIGNAL : g->code ? ZORN_GUARD_TRAP : ZORN_GUARD_OK,
        .code = g->signo ? ZORN_TRAP_SIGNAL_BASE + (uint32_t)g->signo : g->code, .site = g->site,
        .signo = g->signo, .forced = g->forced, .tainted = atomic_load(&tainted), .elapsed_ns = now_ns() - start };
}
