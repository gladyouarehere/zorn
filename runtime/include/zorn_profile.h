#ifndef ZORN_PROFILE_H
#define ZORN_PROFILE_H

#include "zorn_host.h"

/* Production host admission (runtime/qualification/profile.c). True if the
 * record that check.py wrote next to this executable qualifies exactly this
 * executable and the objects loaded now, with a bound within the limit for
 * every native service. Otherwise sets E_TARGET_UNSUPPORTED with
 * details.reason: native_stack_unqualified (no record), profile_malformed,
 * profile_mismatch, profile_incomplete, profile_over_budget or
 * profile_binding. Call it before loading any cell. */
bool zorn_native_profile_admit(zorn_host_error_t *err);

#endif
