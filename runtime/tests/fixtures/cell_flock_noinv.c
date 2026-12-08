/* Code-only flock repair (base F1) with an empty invariant table: the candidate's
 * own (empty) table is what the pre-commit gate and probation check. */
#include "zorn_rt.h"

#define zorn_cell_describe zorn_fx_base_describe
const zorn_cell_descriptor_t *zorn_fx_base_describe(void);
#define FIXTURE_FLOCK
#define FLOCK_IR H64("f0f0f0f0")
#define FLOCK_BASE IR_F1
#define FLOCK_STEP FSTEP_GROW
#include "cell_fixture.h"
#undef zorn_cell_describe

static int32_t zorn_ce_5_flock_noinv_invariants(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, FS_INV);
    (void)state;
    return -1;
}

static zorn_cell_descriptor_t noinv_descriptor;

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    noinv_descriptor = *zorn_fx_base_describe();
    noinv_descriptor.invariants = NULL;
    noinv_descriptor.invariant_count = 0;
    noinv_descriptor.check_invariants = zorn_ce_5_flock_noinv_invariants;
    return &noinv_descriptor;
}
