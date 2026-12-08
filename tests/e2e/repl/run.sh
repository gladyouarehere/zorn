#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
e2e_start "$(dirname "$0")/counter.zorn" --paused --grant log

zr eval "$E2E_ID" 'state.count * 2'; assert_exit 0
assert_field "$ZORN_OUT" result.value 4
assert_field "$ZORN_OUT" result.type i64
zr eval "$E2E_ID" state.pair; assert_exit 0
assert_field "$ZORN_OUT" result.value.tag Red
zr eval "$E2E_ID" state.last; assert_exit 0
assert_field "$ZORN_OUT" result.value.some 4
zr eval "$E2E_ID" 'twice(state.pair.delta)'; assert_exit 0
assert_field "$ZORN_OUT" result.value 6
zr eval "$E2E_ID" state.parts; assert_exit 1
assert_field "$ZORN_OUT" error.code E_EVAL_RESULT_NOT_COPY

zr exec "$E2E_ID" 'state.step_size = 5;'; assert_exit 0
zr tick "$E2E_ID"; assert_exit 0
zr eval "$E2E_ID" state.count; assert_exit 0
assert_field "$ZORN_OUT" result.value 7
zr history "$E2E_ID"; assert_exit 0
assert_field "$ZORN_OUT" result.entries.1.kind exec
assert_field "$ZORN_OUT" result.entries.1.status applied
assert_field "$ZORN_OUT" result.entries.1.source 'state.step_size = 5;'

zr exec "$E2E_ID" 'state.count = 0; state.step_size = -1;'; assert_exit 4
assert_field "$ZORN_OUT" error.code E_INVARIANT_VIOLATION
assert_field "$ZORN_OUT" error.details.restored true
assert_field "$ZORN_OUT" error.details.fault.invariant 'state.step_size > 0'
zr eval "$E2E_ID" state.count; assert_exit 0
assert_field "$ZORN_OUT" result.value 7
zr exec "$E2E_ID" 'let h = arena_alloc(inout state.parts, 9); return arena_len(in state.parts);' --returns usize; assert_exit 0
assert_field "$ZORN_OUT" result.value 1

zr exec "$E2E_ID" 'state.fail_tick = true;'; assert_exit 0
zr tick "$E2E_ID"; assert_exit 4
assert_field "$ZORN_OUT" error.code E_STEP_TRAP
zr eval "$E2E_ID" state.fail_tick; assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr exec "$E2E_ID" 'state.fail_tick = false;'; assert_exit 0
zr inspect "$E2E_ID" --brief; assert_exit 0
assert_field "$ZORN_OUT" result.status parked
zr resume "$E2E_ID"; assert_exit 0
assert_field "$ZORN_OUT" result.status running
zr eval "$E2E_ID" 'state.count * 2'; assert_exit 0
assert_field "$ZORN_OUT" result.type i64
zr pause "$E2E_ID"; assert_exit 0
[ "$(json_field "$ZORN_OUT" result.tick)" -gt 1 ] || e2e_fail 'cell stopped ticking during eval'
e2e_stop "$E2E_ID"
e2e_assert_clean
