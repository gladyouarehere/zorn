/* Code-only flock repair (base F1) whose invariant table is replaced: the
 * growing step breaks "state.count < 4" on a later probation step, so a
 * multi-tick probation must check the invariant after every step. */
#include "zorn_rt.h"

#define zorn_cell_describe zorn_fx_base_describe
const zorn_cell_descriptor_t *zorn_fx_base_describe(void);
#define FIXTURE_FLOCK
#define FLOCK_IR H64("fecafeca")
#define FLOCK_BASE IR_F1
#define FLOCK_STEP FSTEP_GROW
#include "cell_fixture.h"
#undef zorn_cell_describe

static const char *const cap_invariants[] = {"state.count < 4"};

static int32_t zorn_ce_5_flock_cap_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, FS_INV);
    const zorn_t_FlockState *v_state = state;
    if (!(v_state->f_count < 4)) return 0;
    return -1;
}

static zorn_cell_descriptor_t cap_descriptor;

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    cap_descriptor = *zorn_fx_base_describe();
    cap_descriptor.invariants = cap_invariants;
    cap_descriptor.invariant_count = 1;
    cap_descriptor.check_invariants = zorn_ce_5_flock_cap_invariants;
    return &cap_descriptor;
}
