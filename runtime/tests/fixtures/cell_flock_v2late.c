/* Migrating flock patch (base F1) whose step traps only once the count
 * exceeds 3, so a probation from count 2 completes one step and traps on the
 * next: the fault must carry the candidate's tick, not the parent's. */
#include "zorn_rt.h"

#define zorn_cell_describe zorn_fx_base_describe
const zorn_cell_descriptor_t *zorn_fx_base_describe(void);
#define FIXTURE_FLOCK
#define FLOCK_IR H64("fa7efa7e")
#define FLOCK_BASE IR_F1
#define FLOCK_STATE 2
#define FLOCK_MIGRATE FMIG_OK
#define FLOCK_STEP FSTEP_GROW
#include "cell_fixture.h"
#undef zorn_cell_describe

static void zorn_ce_5_flock_late_step(zorn_ctx_t *ctx, void *state, double v_dt)
{
    zorn_ce_5_flock_step(ctx, state, v_dt);
    const zorn_t_FlockState *v_s = state;
    if (v_s->f_count > 3) zorn_trap(ctx, ZORN_TRAP_ASSERT, FS_STEP_ASSERT);
}

static zorn_cell_descriptor_t late_descriptor;

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    late_descriptor = *zorn_fx_base_describe();
    late_descriptor.step = zorn_ce_5_flock_late_step;
    return &late_descriptor;
}
