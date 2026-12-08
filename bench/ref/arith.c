/* C reference of bench/programs/arith.zorn: the same LCG folded into an
 * accumulator, with plain (unchecked) C arithmetic. */
#include "bench_ref.h"

typedef struct { uint64_t seed, iters, checksum, steps; } S;

static void init(void *p)
{
    S *s = p;
    s->seed = 12345;
    s->iters = 400000;
    s->checksum = 0;
    s->steps = 0;
}

static void step(void *p, double dt)
{
    (void)dt;
    S *s = p;
    uint64_t x = s->seed, acc = 0;
    for (uint64_t i = 0; i < s->iters; i++) {
        x = (x * UINT64_C(2654435761) + i) & UINT64_C(0xFFFFFFFF);
        acc = acc + (x >> 7) + ((x << 3) & UINT64_C(0xFFFF));
    }
    s->checksum = acc;
    s->steps = s->steps + 1;
}

static uint64_t result(const void *p) { return ((const S *)p)->checksum; }

static const bench_ref_t ref = {"arith", sizeof(S), init, step, BENCH_RESULT_U64, result, NULL};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
