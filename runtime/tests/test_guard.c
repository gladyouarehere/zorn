#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE
#include "zorn_guard.h"
#include "zorn_host_base.h"
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum {
    SITE_TRAP = 100, SITE_LOOP = 200, SITE_BRANCH, SITE_STACK, SITE_HEALTHY,
    SITE_RETURN = 300, SITE_AGGREGATE = 400, SITE_HANDOFF = 500,
    MS = 1000000, STACK_BYTES = 2 * 1024 * 1024,
    MASK_SENTINEL = ZORN_GUARD_FORCE_SIGNAL == SIGTERM ? SIGUSR1 : SIGTERM,
    STACK_RESERVE = 2 * ZORN_STACK_FRAME_MAX + ZORN_STACK_HOST_MAX,
    SMALL_STACK_BYTES = 512 * 1024, OTHER_STACK_BYTES = 4 * 1024 * 1024,
    LIMIT_SENTINEL = 0x5a5a5a
};

/* Every signal the guard handles (DESIGN 7.4, tier 2). */
static const int handled[] = {SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT, ZORN_GUARD_FORCE_SIGNAL};
#define HANDLED_COUNT (sizeof(handled) / sizeof(*handled))

static const zorn_host_api_t api = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .api_size = sizeof(zorn_host_api_t),
    .trap = zorn_guard_trap,
    .safepoint = zorn_guard_safepoint,
};

static uint64_t clock_ns(clockid_t clock) {
    struct timespec time;
    assert(clock_gettime(clock, &time) == 0);
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

static void healthy(zorn_ctx_t *ctx, void *arg) {
    zorn_stack_check(ctx, SITE_HEALTHY);
    zorn_safepoint(ctx, SITE_HEALTHY);
    ++*(unsigned *)arg;
}

static void expect_healthy(zorn_guard_t *guard, bool tainted) {
    zorn_guard_result_t out;
    unsigned entered = 0;
    zorn_guard_run(guard, healthy, &entered, 0, &out);
    assert(out.kind == ZORN_GUARD_OK && !out.forced && out.tainted == tainted);
    assert(entered == 1);
}

static void expect_trap(const zorn_guard_result_t *out, uint32_t code, uint32_t site) {
    assert(out->kind == ZORN_GUARD_TRAP && out->code == code && out->site == site);
    assert(!out->tainted && !out->forced);
}

static void trap(zorn_ctx_t *ctx, void *arg) {
    uint32_t code = *(const uint32_t *)arg;
    zorn_trap(ctx, code, SITE_TRAP + code);
}

static void test_traps(zorn_guard_t *guard) {
    uint32_t codes[] = {
        ZORN_TRAP_INT_OVERFLOW, ZORN_TRAP_DIV_ZERO, ZORN_TRAP_SHIFT_RANGE,
        ZORN_TRAP_CAST_RANGE, ZORN_TRAP_INDEX_OOB, ZORN_TRAP_STALE_HANDLE,
        ZORN_TRAP_UNWRAP_NONE, ZORN_TRAP_ASSERT, ZORN_TRAP_OOM, ZORN_TRAP_STACK_OVERFLOW,
        ZORN_TRAP_DEADLINE, ZORN_TRAP_INTERRUPT, ZORN_TRAP_INVALID_STATE,
    };
    for (size_t i = 0; i < sizeof(codes) / sizeof(*codes); ++i) {
        zorn_guard_result_t out;
        zorn_guard_run(guard, trap, &codes[i], 0, &out);
        expect_trap(&out, codes[i], SITE_TRAP + codes[i]);
    }
}

/* guard.return-trap: the same trap reached through the host's raw api->trap
 * pointer (declared returning, not _Noreturn) from the entry frame or from a
 * nested frame, and the return path of the same code when it does not trap. */
typedef struct trap_return {
    uint32_t code;
    unsigned depth;
    bool raise;
    uint32_t returned;
    unsigned sentinel;
} trap_return_t;

static __attribute__((noinline)) uint32_t trap_or_return(zorn_ctx_t *ctx, trap_return_t *r,
                                                         unsigned depth) {
    zorn_stack_check(ctx, SITE_RETURN);
    zorn_safepoint(ctx, SITE_RETURN);
    if (depth) {
        uint32_t code = trap_or_return(ctx, r, depth - 1);
        ++r->sentinel; /* Runs only if the callee returned. */
        return code;
    }
    if (r->raise) {
        ctx->api->trap(ctx, r->code, SITE_TRAP + r->code);
        ++r->sentinel; /* Post-trap sentinel: must be skipped. */
    }
    return r->code;
}

static void trap_return_entry(zorn_ctx_t *ctx, void *arg) {
    trap_return_t *r = arg;
    r->returned = trap_or_return(ctx, r, r->depth);
}

static void expect_same_result(const zorn_guard_result_t *a, const zorn_guard_result_t *b) {
    assert(a->kind == b->kind && a->code == b->code && a->site == b->site);
    assert(a->signo == b->signo && a->forced == b->forced && a->tainted == b->tainted);
}

static void test_return_traps(zorn_guard_t *guard) {
    for (uint32_t code = ZORN_TRAP_INT_OVERFLOW; code <= ZORN_TRAP_INVALID_STATE; ++code) {
        zorn_guard_result_t wrapped;
        zorn_guard_run(guard, trap, &code, 0, &wrapped);
        expect_trap(&wrapped, code, SITE_TRAP + code);
        for (unsigned depth = 0; depth <= 3; depth += 3) {
            trap_return_t r = {.code = code, .depth = depth};
            zorn_guard_result_t out;
            zorn_guard_run(guard, trap_return_entry, &r, 0, &out);
            assert(out.kind == ZORN_GUARD_OK && out.code == 0 && !out.tainted && !out.forced);
            assert(r.returned == code && r.sentinel == depth);

            r = (trap_return_t){.code = code, .depth = depth, .raise = true};
            zorn_guard_run(guard, trap_return_entry, &r, 0, &out);
            expect_trap(&out, code, SITE_TRAP + code);
            expect_same_result(&out, &wrapped);
            assert(r.returned == 0 && r.sentinel == 0);
            expect_healthy(guard, false);
        }
    }
}

static void empty(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    (void)arg;
}

/* Arm from caller frames at different depths, so a landing that outlived the
 * frame of an earlier zorn_guard_run would be detected (crash or wrong result). */
static __attribute__((noinline)) void run_below(zorn_guard_t *guard, unsigned frames, zorn_guard_fn fn,
                                                void *arg, zorn_guard_result_t *out) {
    volatile unsigned char pad[4096];
    pad[0] = (unsigned char)frames;
    __asm__ volatile ("" : : "r"(&pad) : "memory");
    if (frames) run_below(guard, frames - 1, fn, arg, out);
    else zorn_guard_run(guard, fn, arg, 0, out);
    (void)pad[0];
}

static void test_rearm_in_new_frames(zorn_guard_t *guard) {
    static const unsigned frames[] = {4, 0, 8, 1, 0};
    for (size_t i = 0; i < sizeof(frames) / sizeof(*frames); ++i) {
        uint32_t code = ZORN_TRAP_ASSERT;
        zorn_guard_result_t out;
        run_below(guard, frames[i], trap, &code, &out);
        expect_trap(&out, code, SITE_TRAP + code);
        run_below(guard, frames[(i + 1) % (sizeof(frames) / sizeof(*frames))], empty, NULL, &out);
        assert(out.kind == ZORN_GUARD_OK && out.code == 0 && out.site == 0 && !out.tainted);
    }
}

static void rendezvous(pthread_barrier_t *barrier) {
    int rc = pthread_barrier_wait(barrier);
    assert(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);
}

static void poll_loop(zorn_ctx_t *ctx, void *arg) {
    if (arg) rendezvous(arg);
    for (;;) zorn_safepoint(ctx, SITE_LOOP);
}

static __attribute__((noinline)) uint64_t branch(zorn_ctx_t *ctx, unsigned depth) {
    zorn_stack_check(ctx, SITE_BRANCH);
    zorn_safepoint(ctx, SITE_BRANCH);
    if (depth == 0) return 1;
    uint64_t left = branch(ctx, depth - 1);
    uint64_t right = branch(ctx, depth - 1);
    return left + right;
}

static void branch_entry(zorn_ctx_t *ctx, void *arg) {
    *(uint64_t *)arg = branch(ctx, 64);
}

static void past_old_deadline(zorn_ctx_t *ctx, void *arg) {
    (void)arg;
    uint64_t until = clock_ns(CLOCK_MONOTONIC) + 75 * MS;
    do {
        zorn_safepoint(ctx, SITE_LOOP);
    } while (clock_ns(CLOCK_MONOTONIC) < until);
}

static void test_watchdog(zorn_guard_t *guard) {
    zorn_guard_result_t out;
    zorn_guard_run(guard, poll_loop, NULL, 50, &out);
    expect_trap(&out, ZORN_TRAP_DEADLINE, SITE_LOOP);
    assert(out.elapsed_ns >= 50 * MS && out.elapsed_ns < 100 * MS);

    uint64_t sum;
    zorn_guard_run(guard, branch_entry, &sum, 50, &out);
    expect_trap(&out, ZORN_TRAP_DEADLINE, SITE_BRANCH);
    assert(out.elapsed_ns >= 50 * MS);

    unsigned entered = 0;
    zorn_guard_run(guard, healthy, &entered, 50, &out);
    assert(out.kind == ZORN_GUARD_OK && entered == 1);
    uint64_t before = clock_ns(CLOCK_MONOTONIC);
    zorn_guard_run(guard, past_old_deadline, NULL, 0, &out);
    assert(out.kind == ZORN_GUARD_OK && !out.tainted && !out.forced);
    assert(out.elapsed_ns >= 75 * MS && out.elapsed_ns <= clock_ns(CLOCK_MONOTONIC) - before);
}

typedef struct requests {
    zorn_guard_t *guard;
    pthread_barrier_t barrier;
} requests_t;

static const uint32_t poll_flags[] = {ZORN_POLL_INTERRUPT, ZORN_POLL_DEADLINE};

static void *requester(void *arg) {
    requests_t *r = arg;
    rendezvous(&r->barrier);
    assert(zorn_guard_request(r->guard, ZORN_POLL_INTERRUPT));

    for (size_t i = 0; i < sizeof(poll_flags) / sizeof(*poll_flags); ++i) {
        for (unsigned trapping = 0; trapping < 2; ++trapping) {
            rendezvous(&r->barrier);
            assert(zorn_guard_request(r->guard, poll_flags[i]));
            rendezvous(&r->barrier);
            /* This request races the exit; either return value is valid. */
            (void)zorn_guard_request(r->guard, poll_flags[i]);
            rendezvous(&r->barrier);
            assert(!zorn_guard_request(r->guard, poll_flags[i]));
            rendezvous(&r->barrier);
        }
    }
    return NULL;
}

typedef struct pending_exit {
    pthread_barrier_t *barrier;
    bool trapping;
} pending_exit_t;

static void exit_with_pending_poll(zorn_ctx_t *ctx, void *arg) {
    const pending_exit_t *exit = arg;
    rendezvous(exit->barrier);
    rendezvous(exit->barrier);
    if (exit->trapping) zorn_trap(ctx, ZORN_TRAP_ASSERT, SITE_TRAP);
}

static void test_requests(zorn_guard_t *guard) {
    requests_t r = {.guard = guard};
    assert(pthread_barrier_init(&r.barrier, NULL, 2) == 0);
    pthread_t thread;
    assert(pthread_create(&thread, NULL, requester, &r) == 0);

    zorn_guard_result_t out;
    zorn_guard_run(guard, poll_loop, &r.barrier, 0, &out);
    expect_trap(&out, ZORN_TRAP_INTERRUPT, SITE_LOOP);

    for (size_t i = 0; i < sizeof(poll_flags) / sizeof(*poll_flags); ++i) {
        for (unsigned trapping = 0; trapping < 2; ++trapping) {
            pending_exit_t exit = {.barrier = &r.barrier, .trapping = trapping != 0};
            zorn_guard_run(guard, exit_with_pending_poll, &exit, 0, &out);
            if (trapping) expect_trap(&out, ZORN_TRAP_ASSERT, SITE_TRAP);
            else assert(out.kind == ZORN_GUARD_OK && !out.tainted && !out.forced);
            rendezvous(&r.barrier); /* Disarmed before the idle request. */
            rendezvous(&r.barrier); /* The idle request completed before next arm. */
            expect_healthy(guard, false);
        }
    }
    assert(pthread_join(thread, NULL) == 0);
    assert(pthread_barrier_destroy(&r.barrier) == 0);
}

/* guard.handoff with the watchdog: the deadline fires (or escalates) while the
 * old invocation runs but is never observed by it; nothing may reach the next one. */
static void await_deadline_flag(zorn_ctx_t *ctx, void *arg) {
    const bool *trapping = arg;
    /* Native code that does not poll: wait for the watchdog's flag itself. */
    while (!(atomic_load(&ctx->poll) & ZORN_POLL_DEADLINE)) (void)sched_yield();
    if (*trapping) zorn_trap(ctx, ZORN_TRAP_ASSERT, SITE_HANDOFF);
}

static void await_force_signal(zorn_ctx_t *ctx, void *arg) {
    const bool *trapping = arg;
    sigset_t force, pending;
    assert(sigemptyset(&force) == 0 && sigaddset(&force, ZORN_GUARD_FORCE_SIGNAL) == 0);
    /* Native code that blocks the escalation until it is queued, then leaves. */
    assert(pthread_sigmask(SIG_BLOCK, &force, NULL) == 0);
    do {
        (void)sched_yield();
        assert(sigpending(&pending) == 0);
    } while (sigismember(&pending, ZORN_GUARD_FORCE_SIGNAL) != 1);
    if (*trapping) zorn_trap(ctx, ZORN_TRAP_ASSERT, SITE_HANDOFF);
}

static void fresh_poll(zorn_ctx_t *ctx, void *arg) {
    unsigned *seen = arg;
    *seen = atomic_load(&ctx->poll);
    for (unsigned i = 0; i < 10000; ++i) zorn_safepoint(ctx, SITE_HANDOFF);
}

static void expect_poised_outcome(const zorn_guard_result_t *out, bool trapping) {
    if (trapping) expect_trap(out, ZORN_TRAP_ASSERT, SITE_HANDOFF);
    else assert(out->kind == ZORN_GUARD_OK && out->code == 0 && !out->tainted && !out->forced);
    assert(out->signo == 0);
}

static void expect_clean_next(zorn_guard_t *guard, unsigned round) {
    assert(!zorn_guard_request(guard, ZORN_POLL_INTERRUPT));
    unsigned seen = UINT32_MAX;
    zorn_guard_result_t out;
    zorn_guard_run(guard, fresh_poll, &seen, round % 2 ? 5000 : 0, &out);
    assert(out.kind == ZORN_GUARD_OK && !out.tainted && !out.forced && seen == 0);
    expect_healthy(guard, false);
}

static void test_handoff_deadline(zorn_guard_t *guard) {
    zorn_guard_result_t out;
    zorn_guard_set_grace(guard, 60000); /* No escalation: only the poll flag. */
    for (unsigned round = 0; round < 8; ++round) {
        bool trapping = round % 2 != 0;
        zorn_guard_run(guard, await_deadline_flag, &trapping, 1, &out);
        expect_poised_outcome(&out, trapping);
        expect_clean_next(guard, round);
    }

    zorn_guard_set_grace(guard, 0); /* Escalate on the watchdog's next visit. */
    for (unsigned round = 0; round < 4; ++round) {
        bool trapping = round % 2 != 0;
        sigset_t before, after, pending;
        assert(pthread_sigmask(SIG_SETMASK, NULL, &before) == 0);
        zorn_guard_run(guard, await_force_signal, &trapping, 1, &out);
        expect_poised_outcome(&out, trapping);
        /* The queued force belonged to the old epoch: consumed, not delivered later. */
        assert(sigpending(&pending) == 0 && sigismember(&pending, ZORN_GUARD_FORCE_SIGNAL) == 0);
        assert(pthread_sigmask(SIG_SETMASK, NULL, &after) == 0);
        assert(sigismember(&after, ZORN_GUARD_FORCE_SIGNAL) == 1);
        assert(pthread_sigmask(SIG_SETMASK, &before, NULL) == 0);
        expect_clean_next(guard, round);
    }
    zorn_guard_set_grace(guard, 100); /* The default, which test_signals relies on. */
}

typedef struct stack_probe {
    size_t bytes;
    uintptr_t frame, last_pass;
    unsigned passes;
} stack_probe_t;

static __attribute__((noinline)) unsigned char checked_frames(zorn_ctx_t *ctx,
                                                              stack_probe_t *probe,
                                                              unsigned depth) {
    /* Keep a large physical frame even with ASan's fake stack enabled. */
    volatile unsigned char pad[probe->bytes];
    probe->frame = (uintptr_t)__builtin_frame_address(0);
    zorn_stack_check(ctx, SITE_STACK);
    probe->last_pass = probe->frame;
    zorn_safepoint(ctx, SITE_STACK);
    pad[0] = (unsigned char)depth;
    pad[probe->bytes - 1] = 1;
    __asm__ volatile ("" : : "r"(&pad) : "memory");
    if (depth == 0) return pad[0];
    unsigned char below = checked_frames(ctx, probe, depth - 1);
    return (unsigned char)(below ^ pad[0] ^ pad[probe->bytes - 1]);
}

static void checked_entry(zorn_ctx_t *ctx, void *arg) {
    (void)checked_frames(ctx, arg, 1024);
}

static void test_stack(zorn_guard_t *guard, zorn_ctx_t *ctx, uintptr_t high) {
    zorn_guard_result_t out;
    stack_probe_t probe = {.bytes = 60 * 1024};
    uintptr_t limit = ctx->stack_limit;
    zorn_guard_run(guard, checked_entry, &probe, 0, &out);
    expect_trap(&out, ZORN_TRAP_STACK_OVERFLOW, SITE_STACK);
    assert(probe.last_pass >= limit && probe.frame < limit);
    assert(probe.last_pass - probe.frame >= probe.bytes);
    assert(probe.last_pass - probe.frame <= ZORN_STACK_FRAME_MAX);
    expect_healthy(guard, false);

    ctx->stack_limit = high;
    unsigned entered = 0;
    zorn_guard_run(guard, healthy, &entered, 0, &out);
    expect_trap(&out, ZORN_TRAP_STACK_OVERFLOW, ZORN_GUARD_DISPATCH_SITE);
    assert(entered == 0);
    ctx->stack_limit = limit;
    expect_healthy(guard, false);
}

/* guard.stack (A28) with aggregate arguments and returns: the by-value
 * argument and the returned struct are set up in the caller's frame. */
typedef struct aggregate {
    unsigned char bytes[16 * 1024];
    uint64_t depth;
} aggregate_t;

typedef struct aggregate_run {
    stack_probe_t probe;
    unsigned depth;
    aggregate_t result;
} aggregate_run_t;

static __attribute__((noinline)) aggregate_t aggregate_frames(zorn_ctx_t *ctx, stack_probe_t *probe,
                                                              aggregate_t in, unsigned depth) {
    probe->frame = (uintptr_t)__builtin_frame_address(0);
    zorn_stack_check(ctx, SITE_AGGREGATE);
    probe->last_pass = probe->frame;
    ++probe->passes;
    zorn_safepoint(ctx, SITE_AGGREGATE);
    __asm__ volatile ("" : : "r"(&in) : "memory");
    in.bytes[depth % sizeof(in.bytes)] ^= 1;
    ++in.depth;
    if (depth == 0) return in;
    aggregate_t out = aggregate_frames(ctx, probe, in, depth - 1);
    __asm__ volatile ("" : : "r"(&out) : "memory");
    out.bytes[sizeof(out.bytes) - 1] ^= in.bytes[0];
    return out;
}

static void aggregate_entry(zorn_ctx_t *ctx, void *arg) {
    aggregate_run_t *run = arg;
    aggregate_t seed = {.depth = 0};
    run->result = aggregate_frames(ctx, &run->probe, seed, run->depth);
}

static void test_stack_aggregates(zorn_guard_t *guard, zorn_ctx_t *ctx) {
    static aggregate_run_t run; /* Too large for the test's own frame. */
    const uintptr_t limit = ctx->stack_limit;
    zorn_guard_result_t out;

    run = (aggregate_run_t){.depth = 1024};
    zorn_guard_run(guard, aggregate_entry, &run, 0, &out);
    expect_trap(&out, ZORN_TRAP_STACK_OVERFLOW, SITE_AGGREGATE);
    assert(run.probe.passes > 1 && run.probe.passes < 1024);
    assert(run.probe.last_pass >= limit && run.probe.frame < limit);
    assert(run.probe.last_pass - run.probe.frame >= sizeof(aggregate_t));
    assert(run.probe.last_pass - run.probe.frame <= ZORN_STACK_FRAME_MAX);
    expect_healthy(guard, false);

    /* Exactly the frames that passed: the deepest one is within F of the limit. */
    unsigned passes = run.probe.passes;
    uintptr_t deepest = run.probe.last_pass;
    run = (aggregate_run_t){.depth = passes - 1};
    zorn_guard_run(guard, aggregate_entry, &run, 0, &out);
    assert(out.kind == ZORN_GUARD_OK && !out.tainted && !out.forced);
    assert(run.probe.passes == passes && run.probe.last_pass == deepest);
    assert(run.probe.last_pass >= limit && run.probe.last_pass - limit < ZORN_STACK_FRAME_MAX);
    assert(run.result.depth == passes);
    expect_healthy(guard, false);
}

/* Dispositions and the alternate stack, to prove a refusal changes nothing. */
typedef struct guard_world {
    struct sigaction actions[HANDLED_COUNT];
    stack_t alt;
} guard_world_t;

static void observe(guard_world_t *w) {
    for (size_t i = 0; i < HANDLED_COUNT; ++i)
        assert(sigaction(handled[i], NULL, &w->actions[i]) == 0);
    assert(sigaltstack(NULL, &w->alt) == 0);
}

static bool same_action(const struct sigaction *a, const struct sigaction *b) {
    if (a->sa_flags != b->sa_flags) return false;
    if (a->sa_flags & SA_SIGINFO ? a->sa_sigaction != b->sa_sigaction : a->sa_handler != b->sa_handler)
        return false;
    for (int signo = 1; signo < 65; ++signo)
        if (sigismember(&a->sa_mask, signo) != sigismember(&b->sa_mask, signo)) return false;
    return true;
}

static void expect_unchanged(const guard_world_t *before) {
    guard_world_t now;
    observe(&now);
    for (size_t i = 0; i < HANDLED_COUNT; ++i) assert(same_action(&before->actions[i], &now.actions[i]));
    assert((now.alt.ss_flags & SS_DISABLE) == (before->alt.ss_flags & SS_DISABLE));
    if (!(now.alt.ss_flags & SS_DISABLE))
        assert(now.alt.ss_sp == before->alt.ss_sp && now.alt.ss_size == before->alt.ss_size);
}

/* Refused before anything starts: no guard, no stack limit, no handler, no
 * alternate stack, and the thread can still create a guard afterwards. */
static void expect_refused(size_t budget) {
    zorn_ctx_host_t host = {0};
    zorn_ctx_t ctx = {.api = &api, .host = &host, .stack_limit = LIMIT_SENTINEL};
    guard_world_t before;
    observe(&before);
    assert(!zorn_guard_create(&ctx, budget));
    assert(host.guard == NULL && ctx.stack_limit == LIMIT_SENTINEL);
    expect_unchanged(&before);
}

static void *small_stack_thread(void *arg) {
    (void)arg;
    expect_refused(0);
    expect_refused(ZORN_STACK_FRAME_MAX);
    expect_refused(SMALL_STACK_BYTES);
    return NULL;
}

static void test_bad_bounds_refused(void) {
    /* Undersized: the whole thread stack cannot hold 2F+H. */
    pthread_attr_t attr;
    pthread_t thread;
    assert(pthread_attr_init(&attr) == 0);
    assert(pthread_attr_setstacksize(&attr, SMALL_STACK_BYTES) == 0);
    assert(pthread_create(&thread, &attr, small_stack_thread, NULL) == 0);
    assert(pthread_join(thread, NULL) == 0);
    assert(pthread_attr_destroy(&attr) == 0);
}

static void raise_signal(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    assert(raise(*(const int *)arg) == 0);
}

/* Let the CPU fault rather than the sanitizer diagnosing intentional native UB. */
static __attribute__((no_sanitize("address", "undefined"))) void
null_read(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    (void)*(volatile const unsigned char *)arg;
}

/* This unchecked native frame must hit the mapped guard page, not a fake stack. */
static __attribute__((noinline, no_sanitize("address"))) void
unchecked_frames(zorn_ctx_t *ctx, void *arg) {
    size_t *remaining = arg;
    if (*remaining == 0) return;
    --*remaining;
    volatile unsigned char pad[4096];
    pad[0] = 0;
    __asm__ volatile ("" : : "r"(&pad) : "memory");
    unchecked_frames(ctx, arg);
    (void)pad[0];
}

static void abort_entry(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    (void)arg;
    abort();
}

#if defined(__x86_64__)
static void divide_by_zero(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    (void)arg;
    int quotient = 1;
    __asm__ volatile ("cltd\n\tidivl %%ecx" : "+a"(quotient) : "c"(0) : "edx", "cc");
}
#endif

static void no_poll(zorn_ctx_t *ctx, void *arg) {
    (void)ctx;
    (void)arg;
    for (;;) {}
}

static void expect_signal(const zorn_guard_result_t *out, int signo, bool forced) {
    assert(out->kind == ZORN_GUARD_SIGNAL && out->signo == signo && out->tainted);
    assert(out->forced == forced);
    sigset_t mask;
    assert(pthread_sigmask(SIG_SETMASK, NULL, &mask) == 0);
    assert(sigismember(&mask, signo) == 0 && sigismember(&mask, MASK_SENTINEL) == 1);
}

static void twice(zorn_guard_t *guard, zorn_guard_fn fn, void *arg, int signo) {
    for (unsigned i = 0; i < 2; ++i) {
        zorn_guard_result_t out;
        zorn_guard_run(guard, fn, arg, 0, &out);
        expect_signal(&out, signo, false);
    }
}

static void test_signals(zorn_guard_t *guard) {
    sigset_t blocked, previous;
    assert(sigemptyset(&blocked) == 0 && sigaddset(&blocked, MASK_SENTINEL) == 0);
    assert(pthread_sigmask(SIG_BLOCK, &blocked, &previous) == 0);
    int raised[] = {SIGSEGV, SIGBUS, SIGILL};
    for (size_t i = 0; i < sizeof(raised) / sizeof(*raised); ++i)
        twice(guard, raise_signal, &raised[i], raised[i]);
    twice(guard, null_read, NULL, SIGSEGV);
    size_t remaining = SIZE_MAX;
    twice(guard, unchecked_frames, &remaining, SIGSEGV);
    twice(guard, abort_entry, NULL, SIGABRT);
#if defined(__x86_64__)
    twice(guard, divide_by_zero, NULL, SIGFPE);
#endif

    zorn_guard_result_t out;
    zorn_guard_run(guard, no_poll, NULL, 20, &out);
    expect_signal(&out, ZORN_GUARD_FORCE_SIGNAL, true);
    assert(out.elapsed_ns >= 120 * MS);
    zorn_guard_set_grace(guard, 20);
    zorn_guard_run(guard, no_poll, NULL, 20, &out);
    expect_signal(&out, ZORN_GUARD_FORCE_SIGNAL, true);
    assert(out.elapsed_ns >= 40 * MS && out.elapsed_ns < 120 * MS);
    assert(pthread_sigmask(SIG_SETMASK, &previous, NULL) == 0);
    expect_healthy(guard, true);
}

static void test_unguarded_signal(void) {
    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        (void)raise(SIGSEGV);
        _exit(EXIT_FAILURE);
    }
    int status;
    pid_t waited;
    do {
        waited = waitpid(pid, &status, 0);
    } while (waited < 0 && errno == EINTR);
    assert(waited == pid && WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV);
}

/* Disarming and the watchdog may lock; only the cell's entry path must not. */
static _Thread_local bool entering;
int __real_pthread_mutex_lock(pthread_mutex_t *mutex);
int __wrap_pthread_mutex_lock(pthread_mutex_t *mutex) {
    assert(!entering);
    return __real_pthread_mutex_lock(mutex);
}

static void trap_with_changed_mask(zorn_ctx_t *ctx, void *arg) {
    zorn_stack_check(ctx, SITE_HEALTHY);
    zorn_safepoint(ctx, SITE_HEALTHY);
    entering = false;
    assert(pthread_sigmask(SIG_BLOCK, arg, NULL) == 0);
    zorn_trap(ctx, ZORN_TRAP_ASSERT, SITE_TRAP);
}

static void test_fast_path(zorn_guard_t *guard) {
    sigset_t sentinel, previous, after;
    assert(sigemptyset(&sentinel) == 0 && sigaddset(&sentinel, MASK_SENTINEL) == 0);
    assert(pthread_sigmask(SIG_UNBLOCK, &sentinel, &previous) == 0);
    zorn_guard_result_t out;
    entering = true;
    zorn_guard_run(guard, trap_with_changed_mask, &sentinel, 0, &out);
    expect_trap(&out, ZORN_TRAP_ASSERT, SITE_TRAP);
    /* A landing armed with sigsetjmp(env, 1) would undo the callback's mask. */
    assert(pthread_sigmask(SIG_SETMASK, &previous, &after) == 0);
    assert(sigismember(&after, MASK_SENTINEL) == 1);
}

static void sentinel_plain(int signo) {
    (void)signo;
    _exit(90);
}

static void sentinel_info(int signo, siginfo_t *info, void *context) {
    (void)signo;
    (void)info;
    (void)context;
    _exit(91);
}

/* Distinct prior dispositions: handler kind, flags and mask differ per signal. */
static void install_sentinels(struct sigaction *original, struct sigaction *sentinel) {
    for (size_t i = 0; i < HANDLED_COUNT; ++i) {
        struct sigaction *s = &sentinel[i];
        *s = (struct sigaction){0};
        assert(sigemptyset(&s->sa_mask) == 0);
        switch (i % 3) {
        case 0:
            s->sa_sigaction = sentinel_info;
            s->sa_flags = SA_SIGINFO | SA_RESTART;
            assert(sigaddset(&s->sa_mask, SIGHUP) == 0);
            break;
        case 1:
            s->sa_handler = SIG_IGN;
            break;
        default:
            s->sa_handler = sentinel_plain;
            s->sa_flags = SA_NODEFER;
            assert(sigaddset(&s->sa_mask, SIGTERM) == 0 && sigaddset(&s->sa_mask, SIGUSR1) == 0);
            break;
        }
        assert(sigaction(handled[i], s, &original[i]) == 0);
        assert(sigaction(handled[i], NULL, s) == 0); /* As the kernel reports it. */
    }
}

static void expect_backstop(void) {
    for (size_t i = 0; i < HANDLED_COUNT; ++i) {
        struct sigaction now;
        assert(sigaction(handled[i], NULL, &now) == 0);
        assert((now.sa_flags & (SA_SIGINFO | SA_ONSTACK)) == (SA_SIGINFO | SA_ONSTACK));
        assert(now.sa_sigaction != sentinel_info);
    }
}

static void *cell_thread(void *arg) {
    uintptr_t low = (uintptr_t)arg, high = low + STACK_BYTES;
    zorn_ctx_host_t host = {0};
    zorn_ctx_t ctx = {.api = &api, .host = &host};
    stack_t previous, current;
    assert(sigaltstack(NULL, &previous) == 0);
    assert(!zorn_guard_create(&ctx, STACK_RESERVE));
    /* Undersized, larger than the stack, and address-overflowing budgets. */
    expect_refused(STACK_RESERVE);
    expect_refused(STACK_RESERVE + 1);
    expect_refused(STACK_BYTES + 1);
    expect_refused(SIZE_MAX / 2);
    expect_refused(SIZE_MAX);
    zorn_guard_t *guard = zorn_guard_create(&ctx, 0);
    assert(guard && host.guard == guard);
    expect_backstop();
    assert(ctx.stack_limit >= low + STACK_RESERVE && ctx.stack_limit < high);
    assert(sigaltstack(NULL, &current) == 0);
    assert(!(current.ss_flags & SS_DISABLE) && current.ss_size >= 64 * 1024);

    expect_healthy(guard, false);
    test_traps(guard);
    test_return_traps(guard);
    test_rearm_in_new_frames(guard);
    test_watchdog(guard);
    test_requests(guard);
    test_handoff_deadline(guard);
    test_stack(guard, &ctx, high);
    test_stack_aggregates(guard, &ctx);
    test_fast_path(guard);
    test_unguarded_signal();
    test_signals(guard);
    zorn_guard_destroy(guard);
    assert(sigaltstack(NULL, &current) == 0);
    assert((current.ss_flags & SS_DISABLE) == (previous.ss_flags & SS_DISABLE));
    if (!(previous.ss_flags & SS_DISABLE))
        assert(current.ss_sp == previous.ss_sp && current.ss_size == previous.ss_size);
    return NULL;
}

static void *other_cell_thread(void *arg) {
    (void)arg;
    zorn_ctx_host_t host = {0};
    zorn_ctx_t ctx = {.api = &api, .host = &host};
    zorn_guard_t *guard = zorn_guard_create(&ctx, 0);
    assert(guard);
    expect_backstop();
    expect_healthy(guard, true);
    zorn_guard_destroy(guard);
    return NULL;
}

static void *new_cell_thread(void *arg) {
    uintptr_t high = (uintptr_t)arg + STACK_BYTES;
    const size_t budget = STACK_BYTES / 2;
    zorn_ctx_host_t host = {0};
    zorn_ctx_t ctx = {.api = &api, .host = &host};
    zorn_guard_t *guard = zorn_guard_create(&ctx, budget);
    assert(guard && ctx.stack_limit >= high - budget + STACK_RESERVE);
    expect_healthy(guard, true);
    /* Another thread's guard comes and goes: the dispositions stay installed. */
    pthread_attr_t attr;
    pthread_t thread;
    assert(pthread_attr_init(&attr) == 0);
    assert(pthread_attr_setstacksize(&attr, OTHER_STACK_BYTES) == 0);
    assert(pthread_create(&thread, &attr, other_cell_thread, NULL) == 0);
    assert(pthread_join(thread, NULL) == 0);
    assert(pthread_attr_destroy(&attr) == 0);
    expect_backstop();
    expect_healthy(guard, true);
    zorn_guard_destroy(guard);
    return NULL;
}

int main(void) {
    const struct rlimit no_core = {0, 0};
    assert(setrlimit(RLIMIT_CORE, &no_core) == 0);
    alarm(10); /* A regression that misses a poll or signal must not hang the suite. */

    struct sigaction original[HANDLED_COUNT], sentinel[HANDLED_COUNT];
    install_sentinels(original, sentinel);

    /* Unknown bounds: the initial thread's stack grows on demand, and a bound
     * is never inferred from the creating frame. */
    expect_refused(0);
    expect_refused(STACK_BYTES);
    test_bad_bounds_refused();

    long page = sysconf(_SC_PAGESIZE);
    assert(page > 0);
    size_t guard_bytes = ((ZORN_STACK_FRAME_MAX + (size_t)page - 1) / (size_t)page) * (size_t)page;
    size_t mapping_bytes = STACK_BYTES + 2 * guard_bytes;
    unsigned char *map = mmap(NULL, mapping_bytes, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(map != MAP_FAILED);
    unsigned char *stack = map + guard_bytes;
    assert(mprotect(stack, STACK_BYTES, PROT_READ | PROT_WRITE) == 0);

    pthread_attr_t attr;
    assert(pthread_attr_init(&attr) == 0);
    assert(pthread_attr_setstack(&attr, stack, STACK_BYTES) == 0);
    pthread_t thread;
    assert(pthread_create(&thread, &attr, cell_thread, stack) == 0);
    assert(pthread_join(thread, NULL) == 0);
    assert(pthread_create(&thread, &attr, new_cell_thread, stack) == 0);
    assert(pthread_attr_destroy(&attr) == 0);
    assert(pthread_join(thread, NULL) == 0);
    assert(munmap(map, mapping_bytes) == 0);

    /* The last guard's destruction restored every prior disposition. */
    for (size_t i = 0; i < HANDLED_COUNT; ++i) {
        struct sigaction restored;
        assert(sigaction(handled[i], NULL, &restored) == 0);
        assert(same_action(&restored, &sentinel[i]));
        assert(sigaction(handled[i], &original[i], NULL) == 0);
    }
    return 0;
}
