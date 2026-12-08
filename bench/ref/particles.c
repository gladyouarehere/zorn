/* C reference of bench/programs/particles.zorn: the same particle update over a
 * plain array (an index instead of a generation-checked handle; -1 would mean
 * "no partner", like None), in the same order and with the same operations. */
#include "bench_ref.h"

#define N 4096

typedef struct { double x, y, vx, vy; int32_t partner; } P;
typedef struct { P ps[N]; uint64_t substeps; double checksum; uint64_t steps; } S;

static void init(void *p)
{
    S *s = p;
    for (size_t i = 0; i < N; i++) {
        s->ps[i] = (P){(double)(i % 97) + 0.5, (double)(i % 89) + 0.25, 0.0, 0.0, -1};
    }
    for (size_t i = 0; i < N; i++) s->ps[i].partner = (int32_t)((i * 17 + 5) % N);
    s->substeps = 24;
    s->checksum = 0.0;
    s->steps = 0;
}

static void step(void *p, double dt)
{
    (void)dt;
    S *s = p;
    const double k = 0.001;
    double sum = 0.0;
    for (uint64_t sub = 0; sub < s->substeps; sub++) {
        sum = 0.0;
        for (size_t h = 0; h < N; h++) {
            P *e = &s->ps[h];
            if (e->partner >= 0) {
                const P *q = &s->ps[e->partner];
                double ax = (q->x - e->x) * 0.5;
                double ay = (q->y - e->y) * 0.5 - 9.81;
                e->vx = (e->vx + ax * k) * 0.999;
                e->vy = (e->vy + ay * k) * 0.999;
            }
            e->x += e->vx * k;
            e->y += e->vy * k;
            if (e->x < 0.0) {
                e->x = -e->x;
                e->vx = -e->vx;
            }
            if (e->x > 100.0) {
                e->x = 200.0 - e->x;
                e->vx = -e->vx;
            }
            if (e->y < 0.0) {
                e->y = -e->y;
                e->vy = -e->vy;
            }
            if (e->y > 100.0) {
                e->y = 200.0 - e->y;
                e->vy = -e->vy;
            }
            sum = sum + e->x + e->y;
        }
    }
    s->checksum = sum;
    s->steps = s->steps + 1;
}

static double result(const void *p) { return ((const S *)p)->checksum; }

static const bench_ref_t ref = {"particles", sizeof(S), init, step, BENCH_RESULT_F64, NULL, result};
const bench_ref_t *bench_ref_describe(void) { return &ref; }
