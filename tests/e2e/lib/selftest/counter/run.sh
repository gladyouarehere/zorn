#!/bin/sh
# Self-test of lib/common.sh: start and stop the counter cell (DESIGN.md §4.6).
. "$E2E_LIB/common.sh"
e2e_init
e2e_start counter.zorn --paused
zr tick "$E2E_ID" 3
assert_exit 0
assert_field "$ZORN_OUT" result.tick 3
zr state "$E2E_ID" --path count
assert_field "$ZORN_OUT" result.value 3
e2e_stop "$E2E_ID"
e2e_assert_clean
