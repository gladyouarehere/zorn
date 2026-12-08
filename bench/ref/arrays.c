/* C reference of bench/programs/arrays.zorn: the same indexed reads and writes,
 * without bounds checks. */
#include "bench_ref.h"

#define N 4096

typedef struct { uint64_t a[N]; uint64_t passes, checksum, steps; } S;

static void init(void *p)
{
    S *s = p;
    for (size_t i = 0; i < N; i++) s->a[i] = (uint64_t)i * 7 + 1;
    s->passes = 48;
    s->checksum = 0;
    s->steps = 0;
}

static void step(void *p, double dt)
{
    (void)dt;
    S *s = p;
    for (uint64_t pass = 0; pass < s->passes; pass++) {
        for (size_t i = 1; i < N; i++) {
            size_t j = (size_t)(s->a[i - 1] & 4095);
            s->a[i] = (s->a[i] + s->a[j] + pass) & UINT64_C(0xFFFFFFFF);
        }
    }
    uint64_t acc = 0;
    for (size_t i = 0; i < N; i++) acc = acc + s->a[i];
    s->checksum = acc;
    s->steps = s->steps + 1;
}

static uint64_t result(const void *p) { return ((const S *)p)->checksum; }

static const bench_ref_t ref = {"arrays", sizeof(S), init, step, BENCH_RESULT_U64, result, NULL};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
