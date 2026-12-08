/* C reference of bench/programs/calls.zorn: the same recursive functions,
 * without stack checks or safepoint polls. */
#include "bench_ref.h"

typedef struct { uint64_t n, d, checksum, steps; } S;

static uint64_t fib(uint64_t n)
{
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

static uint64_t depth(uint64_t n)
{
    if (n == 0) return 0;
    return depth(n - 1) + 1;
}

static void init(void *p)
{
    S *s = p;
    s->n = 25;
    s->d = 2000;
    s->checksum = 0;
    s->steps = 0;
}

static void step(void *p, double dt)
{
    (void)dt;
    S *s = p;
    s->checksum = fib(s->n) + depth(s->d);
    s->steps = s->steps + 1;
}

static uint64_t result(const void *p) { return ((const S *)p)->checksum; }

static const bench_ref_t ref = {"calls", sizeof(S), init, step, BENCH_RESULT_U64, result, NULL};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
