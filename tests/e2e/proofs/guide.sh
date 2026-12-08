#!/bin/sh
. "$E2E_LIB/common.sh"
e2e_init
set -e
export TMPDIR="$E2E_TMP"
cd "$E2E_LIB/../../.."

# Source the published blocks, not copies of the commands. The shared shell
# preserves the variables that a reader carries between blocks.
block() {
    awk -v marker="<!-- guide: $2 -->" '
        $0 == marker { found = 1; next }
        found && /^```sh$/ { inside = 1; next }
        inside && /^```$/ { done = 1; exit }
        inside { print }
        END { if (!done) exit 1 }
    ' "$1" > "$E2E_TMP/guide-block.sh" || e2e_fail "missing $2 block in $1"
    . "$E2E_TMP/guide-block.sh"
}

launch_demo() {
    block README.md launch || e2e_fail 'launching the documented counter'
    if [ "$(json_field "$started" ok)" != true ]; then
        code=$(json_field "$started" error.code)
        reason=$(json_field "$started" error.details.reason 2>/dev/null || true)
        if [ "$code" = E_TARGET_UNSUPPORTED ] && [ "$reason" = native_stack_unqualified ]; then
            e2e_skip 'zorn-host profile not admitted (E_TARGET_UNSUPPORTED, tk-53b022)'
        fi
        e2e_fail "launching the documented counter: $started"
    fi
}

assert_counter() {
    zr inspect counter --brief; assert_exit 0
    assert_field "$ZORN_OUT" result.generation "$1"
    assert_field "$ZORN_OUT" result.tick "$2"
    assert_field "$ZORN_OUT" result.status paused
    zr state counter --path count; assert_exit 0
    assert_field "$ZORN_OUT" result.value "$3"
}

launch_demo
block README.md apply
assert_field "$query" result.value 82
assert_counter 2 1 47
block README.md code-rollback
assert_counter 3 2 50
block README.md migrate
assert_counter 4 3 56
zr state counter --path multiplier; assert_exit 0
assert_field "$ZORN_OUT" result.value 2
block README.md snapshot-rollback
assert_field "$(cat "$work/refused.json")" error.code E_ROLLBACK_NEEDS_MIGRATION
assert_field "$snapshot" result.discarded_ticks 1
assert_counter 5 2 50
block README.md restart
assert_field "$stopped" result.stopped true
assert_field "$restored" result.store.restored true
[ ! -e "$(json_field "$started" result.socket)" ] || e2e_fail 'old socket survived restart'
assert_counter 5 2 50
block README.md cleanup
assert_field "$stopped" result.stopped true
[ ! -e "$work" ] || e2e_fail 'quickstart left temporary files'
echo 'PASS guide: README quickstart'

skill=skill/zorn/SKILL.md
launch_demo
block "$skill" live-edit
assert_counter 2 0 41
block "$skill" park
assert_field "$(cat "$work/fault.json")" error.code E_STEP_TRAP
# A failed tick is not transactional (DESIGN.md §7.5): no step completed, the
# trapped step did not advance the tick, and the cell is parked on that state.
assert_field "$(cat "$work/fault.json")" error.details.ticks_run 0
assert_field "$(cat "$work/fault.json")" error.details.fault.tick 1
assert_field "$parked" result.status parked
assert_field "$parked" result.tick 1
assert_field "$parked" result.last_fault.trap TRAP_INT_OVERFLOW
assert_field "$parked" result.last_fault.function counter.step
assert_field "$parked" result.last_fault.expr 's.count + 2'
zr state counter --path count; assert_exit 0
assert_field "$ZORN_OUT" result.value 9223372036854775807
assert_field "$parked" result.generation 2
zr history counter; assert_exit 0 # the block's exec is still the newest entry: no fault entry, no rollback
assert_field "$ZORN_OUT" result.entries.-1.kind exec
assert_field "$ZORN_OUT" result.entries.-1.gen 2
block "$skill" repair
assert_field "$resumed" result.status running
block README.md cleanup
assert_field "$stopped" result.stopped true
[ ! -e "$work" ] || e2e_fail 'skill left temporary files'
echo 'PASS guide: agent skill'
