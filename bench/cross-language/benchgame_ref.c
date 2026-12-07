/* Matched scalar Benchmarks Game kernels and native harness adapter. */
#ifdef __cplusplus
extern "C" {
#endif
#include "bench_ref.h"
#ifdef __cplusplus
}
#endif
#include <math.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif
#ifdef EXTERNAL_KERNEL
uint64_t benchgame_kernel(uint32_t n);
#else
static uint64_t benchgame_kernel(uint32_t n)
{
#ifdef FANNKUCH
    uint32_t perm[12], work[12], count[12] = {0};
    for (uint32_t i = 0; i < n; ++i) perm[i] = i;
    uint32_t r = n, max_flips = 0;
    int64_t sum = 0;
    int positive = 1;
    for (;;) {
        while (r > 1) { count[r - 1] = r; --r; }
        for (uint32_t i = 0; i < n; ++i) work[i] = perm[i];
        uint32_t flips = 0;
        while (work[0]) {
            for (uint32_t l = 0, h = work[0]; l < h; ++l, --h) {
                uint32_t t = work[l]; work[l] = work[h]; work[h] = t;
            }
            ++flips;
        }
        if (flips > max_flips) max_flips = flips;
        sum += positive ? (int64_t)flips : -(int64_t)flips;
        for (;;) {
            if (r == n) return (uint64_t)(sum + 1) * 128 + max_flips;
            uint32_t first = perm[0];
            for (uint32_t i = 0; i < r; ++i) perm[i] = perm[i + 1];
            perm[r] = first;
            if (--count[r]) break;
            ++r;
        }
        positive = !positive;
    }
#else
    double u[5500], v[5500], tmp[5500];
    for (uint32_t i = 0; i < n; ++i) u[i] = 1.0;
    for (int iteration = 0; iteration < 10; ++iteration) {
        const double *src = u;
        double *dst = tmp;
        for (int pass = 0; pass < 4; ++pass) {
            for (uint32_t i = 0; i < n; ++i) {
                double sum = 0.0;
                for (uint32_t j = 0; j < n; ++j) {
                    uint32_t k = i + j;
                    uint32_t d = k * (k + 1) / 2 + ((pass & 1) ? j : i) + 1;
                    sum += src[j] / (double)d;
                }
                dst[i] = sum;
            }
            if (pass == 0) { src = tmp; dst = v; }
            else if (pass == 1) { src = v; dst = tmp; }
            else if (pass == 2) { src = tmp; dst = u; }
        }
    }
    double uv = 0.0, vv = 0.0;
    for (uint32_t i = 0; i < n; ++i) { uv += u[i] * v[i]; vv += v[i] * v[i]; }
    return (uint64_t)(sqrt(uv / vv) * 1000000000.0 + 0.5);
#endif
}
#endif

typedef struct { uint32_t size; uint64_t checksum; } state_t;
static void init(void *state) { ((state_t *)state)->size = 1; }
int bench_ref_set_size(void *state, uint32_t n)
{
#ifdef FANNKUCH
    if (!n || n > 12) return 0;
#else
    if (!n || n > 5500) return 0;
#endif
    ((state_t *)state)->size = n;
    return 1;
}
static void step(void *state, double dt)
{
    state_t *s = (state_t *)state;
    (void)dt;
    s->checksum = benchgame_kernel(s->size);
}
static uint64_t result(const void *state) { return ((const state_t *)state)->checksum; }
const bench_ref_t *bench_ref_describe(void)
{
    static const bench_ref_t desc = {"benchgame", sizeof(state_t), init, step,
                                     BENCH_RESULT_U64, result, NULL};
    return &desc;
}
#ifdef __cplusplus
}
#endif
