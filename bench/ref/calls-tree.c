#include "bench_ref.h"

typedef struct { uint32_t size; uint64_t steps, checksum; } S;

static uint64_t fib(uint64_t n)
{
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

static void init(void *p) { *(S *)p = (S){0}; }
int bench_ref_set_size(void *p, uint32_t size) { ((S *)p)->size = size; return 1; }
static void step(void *p, double dt)
{
    S *s = p;
    (void)dt;
    uint64_t value = fib(s->size);
    s->steps++;
    s->checksum = value + s->steps * UINT64_C(4294967296);
}
static uint64_t result(const void *p) { return ((const S *)p)->checksum; }
static const bench_ref_t ref = {"calls-tree", sizeof(S), init, step, BENCH_RESULT_U64, result, NULL};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
