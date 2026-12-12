#ifndef ZORN_HOST_TRIAL_H
#define ZORN_HOST_TRIAL_H

/* Host-thread trial seam used by bounded providers (DESIGN.md §7.3 staging).
 *
 * While a retained candidate runs its trial, no live provider side effect may
 * happen. A provider checks `zorn_host_trial_active` first: it reads the replay
 * batches supplied with the stage request instead of the provider endpoint,
 * records proposals through `zorn_host_trial_submit`, and reports the pinned
 * trial epoch. The host never contacts the anchor during a trial, so a cloned
 * candidate cannot steal the active generation's session or its events.
 *
 * These calls run on the cell stack: they allocate nothing, do not call libc and
 * are bounded by the request's trial budget. They are valid only while the host
 * invokes cell code; outside a trial they report inactive/empty. */

#include "zorn_rt.h"

bool zorn_host_trial_active(const zorn_ctx_t *ctx);
/* The next replay batch, borrowed from the operator request. False: none.
 * An undersized receiver invalidates the entire pass, even if the cell
 * handles ENOSPC and continues. */
bool zorn_host_trial_batch(const zorn_ctx_t *ctx, const unsigned char **data, uint64_t *len,
                           uint64_t capacity);
/* Records one proposal as trial output; false when the bounded budget is full. */
bool zorn_host_trial_submit(const zorn_ctx_t *ctx, const void *data, uint64_t len, uint64_t capacity);
/* The pinned release epoch of the trial, or 0 outside a trial. */
uint64_t zorn_host_trial_epoch(const zorn_ctx_t *ctx);

#endif
