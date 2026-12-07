/* Matched Are We Fast Yet NBody port and native host adapter (see AWFY-LICENSE.md). */
#include "bench_ref.h"

#ifdef AWFY_EXTERNAL_KERNEL
double nbody_energy(uint32_t steps);
#else
#include <math.h>

typedef struct {
    double x, y, z, vx, vy, vz, mass;
} body_t;

enum { BODY_COUNT = 5 };

static void initial_system(body_t bodies[BODY_COUNT])
{
    const double pi = 3.141592653589793;
    const double solar_mass = 4.0 * pi * pi;
    const double days_per_year = 365.24;
    const body_t initial[BODY_COUNT] = {
        {0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0}, /* Sun */
        {4.84143144246472090, -1.16032004402742839, -1.03622044471123109e-1,
         1.66007664274403694e-3, 7.69901118419740425e-3, -6.90460016972063023e-5, 9.54791938424326609e-4},
        {8.34336671824457987, 4.12479856412430479, -4.03523417114321381e-1,
         -2.76742510726862411e-3, 4.99852801234917238e-3, 2.30417297573763929e-5, 2.85885980666130812e-4},
        {1.28943695621391310e1, -1.51111514016986312e1, -2.23307578892655734e-1,
         2.96460137564761618e-3, 2.37847173959480950e-3, -2.96589568540237556e-5, 4.36624404335156298e-5},
        {1.53796971148509165e1, -2.59193146099879641e1, 1.79258772950371181e-1,
         2.68067772490389322e-3, 1.62824170038242295e-3, -9.51592254519715870e-5, 5.15138902046611451e-5},
    };
    double px = 0.0, py = 0.0, pz = 0.0;
    for (size_t i = 0; i < BODY_COUNT; i++) {
        body_t *b = &bodies[i];
        *b = initial[i];
        b->vx *= days_per_year;
        b->vy *= days_per_year;
        b->vz *= days_per_year;
        b->mass *= solar_mass;
        px += b->vx * b->mass;
        py += b->vy * b->mass;
        pz += b->vz * b->mass;
    }
    bodies[0].vx = -(px / solar_mass);
    bodies[0].vy = -(py / solar_mass);
    bodies[0].vz = -(pz / solar_mass);
}

static void advance(body_t bodies[BODY_COUNT], double dt)
{
    for (size_t i = 0; i < BODY_COUNT; i++) {
        body_t *a = &bodies[i];
        for (size_t j = i + 1; j < BODY_COUNT; j++) {
            body_t *b = &bodies[j];
            const double dx = a->x - b->x, dy = a->y - b->y, dz = a->z - b->z;
            const double squared = dx * dx + dy * dy + dz * dz;
            const double magnitude = dt / (squared * sqrt(squared));
            a->vx -= dx * b->mass * magnitude;
            a->vy -= dy * b->mass * magnitude;
            a->vz -= dz * b->mass * magnitude;
            b->vx += dx * a->mass * magnitude;
            b->vy += dy * a->mass * magnitude;
            b->vz += dz * a->mass * magnitude;
        }
    }
    for (size_t i = 0; i < BODY_COUNT; i++) {
        body_t *b = &bodies[i];
        b->x += dt * b->vx;
        b->y += dt * b->vy;
        b->z += dt * b->vz;
    }
}

static double nbody_energy(uint32_t steps)
{
    body_t bodies[BODY_COUNT];
    initial_system(bodies);
    for (uint32_t i = 0; i < steps; i++) advance(bodies, 0.01);
    double energy = 0.0;
    for (size_t i = 0; i < BODY_COUNT; i++) {
        const body_t *a = &bodies[i];
        energy += 0.5 * a->mass * (a->vx * a->vx + a->vy * a->vy + a->vz * a->vz);
        for (size_t j = i + 1; j < BODY_COUNT; j++) {
            const body_t *b = &bodies[j];
            const double dx = a->x - b->x, dy = a->y - b->y, dz = a->z - b->z;
            energy -= (a->mass * b->mass) / sqrt(dx * dx + dy * dy + dz * dz);
        }
    }
    return energy;
}
#endif

typedef struct {
    uint32_t size;
    double checksum;
} nbody_state_t;

static void init(void *state)
{
    *(nbody_state_t *)state = (nbody_state_t){.size = 250000};
}

int bench_ref_set_size(void *state, uint32_t size)
{
    ((nbody_state_t *)state)->size = size;
    return size != 0;
}

static void step(void *state, double dt)
{
    (void)dt;
    nbody_state_t *s = state;
    s->checksum = nbody_energy(s->size);
}

static double result(const void *state)
{
    return ((const nbody_state_t *)state)->checksum;
}

const bench_ref_t *bench_ref_describe(void)
{
    static const bench_ref_t desc = {
        .name = "nbody", .state_size = sizeof(nbody_state_t), .init = init, .step = step,
        .result_kind = BENCH_RESULT_F64, .result_f64 = result,
    };
    return &desc;
}
