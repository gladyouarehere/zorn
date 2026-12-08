/* C reference of bench/programs/matrix.zorn: the same 64x64 f64 matrix product
 * in the same summation order, without bounds checks or safepoints. */
#include "bench_ref.h"

#define N 64

typedef struct { double a[N][N], b[N][N], c[N][N]; uint64_t reps; double checksum; uint64_t steps; } S;

static void init(void *p)
{
    S *s = p;
    for (size_t i = 0; i < N; i++)
        for (size_t j = 0; j < N; j++) s->a[i][j] = s->b[i][j] = s->c[i][j] = 0.0;
    s->reps = 3;
    s->checksum = 0.0;
    s->steps = 0;
}

static void step(void *p, double dt)
{
    (void)dt;
    S *s = p;
    for (size_t i = 0; i < N; i++) {
        for (size_t j = 0; j < N; j++) {
            s->a[i][j] = (double)((i * 64 + j) % 7) * 0.5 - 1.0;
            s->b[i][j] = (double)((i + 3 * j) % 11) * 0.25;
        }
    }
    double sum = 0.0;
    for (uint64_t r = 0; r < s->reps; r++) {
        sum = 0.0;
        for (size_t i = 0; i < N; i++) {
            for (size_t j = 0; j < N; j++) {
                double acc = 0.0;
                for (size_t k = 0; k < N; k++) acc = acc + s->a[i][k] * s->b[k][j];
                s->c[i][j] = acc;
                sum = sum + acc;
            }
        }
    }
    s->checksum = sum;
    s->steps = s->steps + 1;
}

static double result(const void *p) { return ((const S *)p)->checksum; }

static const bench_ref_t ref = {"matrix", sizeof(S), init, step, BENCH_RESULT_F64, NULL, result};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
