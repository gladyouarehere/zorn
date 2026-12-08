#!/bin/sh
. "$E2E_LIB/common.sh"

root=$E2E_LIB/../../..
counter=$root/examples/counter
sim=$root/examples/live_sim
fixtures=$(dirname "$0")/recovery

ok() {
    zr "$@"
    assert_exit 0
}

patch_fixture() {
    e2e_template "$1" "$E2E_TMP/patch.zorn" "$E2E_ID"
    shift
    zr patch "$E2E_ID" "$E2E_TMP/patch.zorn" "$@"
}

save_live() {
    ok tick "$E2E_ID" 1
    ok state "$E2E_ID"
    saved_state=$(json_field "$ZORN_OUT" result.value) || e2e_fail 'missing state'
    ok inspect "$E2E_ID" --brief
    base=$(json_field "$ZORN_OUT" result.ir_hash) || e2e_fail 'missing program hash'
    layout=$(json_field "$ZORN_OUT" result.state_type_hash) || e2e_fail 'missing state hash'
    attempt=1
}

assert_patch_failure() {
    assert_exit 4
    assert_field "$ZORN_OUT" error.code "$1"
    if [ "$2" = rejected ]; then
        assert_field "$ZORN_OUT" error.details.rolled_back false
    else
        assert_field "$ZORN_OUT" error.details.rolled_back true
    fi
    assert_field "$ZORN_OUT" error.details.base_ir_hash "$base"
    candidate=$(json_field "$ZORN_OUT" error.details.ir_hash) || e2e_fail 'missing candidate hash'
    fault=$(json_field "$ZORN_OUT" error.details.fault) || e2e_fail 'missing patch fault'
    assert_field "$fault" phase "$3"
    assert_field "$fault" tainted false

    ok history "$E2E_ID"
    entry=result.entries.$attempt
    assert_field "$ZORN_OUT" result.entries.0.status active
    assert_field "$ZORN_OUT" "$entry.kind" patch
    assert_field "$ZORN_OUT" "$entry.status" "$2"
    assert_field "$ZORN_OUT" "$entry.error" "$1"
    assert_field "$ZORN_OUT" "$entry.ir_hash" "$candidate"
    assert_field "$ZORN_OUT" "$entry.fault" "$fault"
    attempt=$((attempt + 1))

    ok inspect "$E2E_ID" --brief
    assert_field "$ZORN_OUT" result.ir_hash "$base"
    assert_field "$ZORN_OUT" result.state_type_hash "$layout"
    assert_field "$ZORN_OUT" result.generation 1
    assert_field "$ZORN_OUT" result.tick 1
    assert_field "$ZORN_OUT" result.status paused
    ok state "$E2E_ID"
    assert_field "$ZORN_OUT" result.value "$saved_state"
}

assert_site() {
    assert_field "$fault" trap "$1"
    assert_field "$fault" function "$2"
    assert_field "$fault" expr "$3"
    line=$(json_field "$fault" line) && column=$(json_field "$fault" column) &&
        [ "$line" -gt 0 ] && [ "$column" -gt 0 ] || e2e_fail "missing source location: $fault"
}

proof_4() (
    e2e_init
    e2e_start "$sim/sim.zorn" --paused --grant log
    save_live

    patch_fixture "$sim/patch_bad_migration.zorn" --probation-ticks 0
    assert_patch_failure E_INVARIANT_VIOLATION rejected invariant
    assert_field "$fault" kind invariant
    assert_field "$fault" invariant_index 0
    assert_field "$fault" invariant 'valid(in state)'

    patch_fixture "$sim/patch_bad_stale_handle.zorn"
    assert_patch_failure E_PROBATION_TRAP rolled_back probation
    assert_site TRAP_STALE_HANDLE sim.step 'w.particles[leader]'

    ok tick "$E2E_ID" 1
    ok eval "$E2E_ID" 'state.particles[state.leader].position == 18.0f32 && state.particles[unwrap(state.follower)].position == 4.0f32'
    assert_field "$ZORN_OUT" result.value true
    e2e_stop "$E2E_ID"

    e2e_start "$counter/counter.zorn" --paused
    save_live

    patch_fixture "$fixtures/patch_invariant_trap.zorn"
    assert_patch_failure E_INVARIANT_VIOLATION rejected invariant
    assert_field "$fault" kind invariant
    assert_field "$fault" invariant_index 1
    assert_field "$fault" invariant 'positive_ratio(in state)'
    assert_site TRAP_DIV_ZERO positive_ratio '100 / (state.step_size - 1)'

    patch_fixture "$root/tests/e2e/counter/fixtures/patch_migrate_trap.zorn"
    assert_patch_failure E_MIGRATION_TRAP rejected migrate
    assert_site TRAP_INT_OVERFLOW "migrate CounterState#$(printf '%.8s' "$layout") -> CounterState" 'old.count + 9223372036854775807'

    patch_fixture "$fixtures/patch_div_zero.zorn"
    assert_patch_failure E_PROBATION_TRAP rolled_back probation
    assert_site TRAP_DIV_ZERO counter.step 's.count / zero'

    patch_fixture "$fixtures/patch_overflow.zorn"
    assert_patch_failure E_PROBATION_TRAP rolled_back probation
    assert_site TRAP_INT_OVERFLOW counter.step 's.count + 9223372036854775807'

    patch_fixture "$fixtures/patch_spin.zorn" --deadline-ms 200
    assert_patch_failure E_PROBATION_TIMEOUT rolled_back probation
    assert_site TRAP_DEADLINE counter.step 'while s.step_size == 1'

    ok tick "$E2E_ID" 1
    ok state "$E2E_ID" --path count
    assert_field "$ZORN_OUT" result.value 43
    e2e_stop "$E2E_ID"
    e2e_assert_clean
)

wait_for_status() {
    # Use observed status and completed ticks, not sleeps as completion barriers.
    tries=0
    while [ "$tries" -lt 100 ]; do
        ok inspect "$E2E_ID" --brief
        status=$(json_field "$ZORN_OUT" result.status) && tick=$(json_field "$ZORN_OUT" result.tick) ||
            e2e_fail "missing status or tick: $ZORN_OUT"
        if [ "$status" = "$1" ] && [ "$tick" -ge "$2" ]; then return; fi
        tries=$((tries + 1))
        sleep 0.02
    done
    e2e_fail "did not reach $1 at or after tick $2: $ZORN_OUT"
}

proof_5() (
    e2e_init
    e2e_start "$counter/counter.zorn" --paused
    patch_fixture "$fixtures/patch_div_zero.zorn" --probation-ticks 0
    assert_exit 0
    ok resume "$E2E_ID"
    wait_for_status parked 0
    assert_field "$ZORN_OUT" result.tick 0
    fault=$(json_field "$ZORN_OUT" result.last_fault) || e2e_fail 'missing steady-state fault'
    assert_field "$fault" phase step
    assert_site TRAP_DIV_ZERO counter.step 's.count / zero'
    ok source "$E2E_ID"
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
fault = json.loads(sys.argv[1])
lines = json.load(sys.stdin)["result"]["text"].splitlines()
line = fault["line"]
column = fault["column"]
assert lines[line - 1][column - 1:].startswith(fault["expr"]), (fault, lines[line - 1])
' "$fault" || e2e_fail 'inspect coordinates do not point to the fault in live source'
    ok state "$E2E_ID" --path count
    assert_field "$ZORN_OUT" result.value 999

    patch_fixture "$counter/patch_code_only.zorn" --probation-ticks 0
    assert_exit 0
    assert_field "$ZORN_OUT" result.new_gen 3
    wait_for_status running 1
    ok pause "$E2E_ID"
    assert_field "$ZORN_OUT" result.status paused
    frozen_tick=$(json_field "$ZORN_OUT" result.tick) || e2e_fail 'missing pause tick'
    ok state "$E2E_ID" --path count
    assert_field "$ZORN_OUT" result.value "$((999 + 2 * frozen_tick))"
    e2e_stop "$E2E_ID"

    # The unmodified step fails on bad input; change the data rather than the code.
    e2e_start "$counter/counter.zorn" --paused
    ok exec "$E2E_ID" 'state.count = 9223372036854775807;'
    ok resume "$E2E_ID"
    wait_for_status parked 0
    fault=$(json_field "$ZORN_OUT" result.last_fault) || e2e_fail 'missing bad-state fault'
    assert_site TRAP_INT_OVERFLOW counter.step 's.count + s.step_size'
    ok exec "$E2E_ID" 'state.count = 50;'
    ok state "$E2E_ID" --path count
    assert_field "$ZORN_OUT" result.value 50
    ok resume "$E2E_ID"
    assert_field "$ZORN_OUT" result.status running
    wait_for_status running 1
    assert_field "$ZORN_OUT" result.generation 1
    e2e_stop "$E2E_ID"

    e2e_start "$counter/counter.zorn" --paused --request-timeout-ms 100
    patch_fixture "$fixtures/patch_spin.zorn" --probation-ticks 0
    assert_exit 0
    ok resume "$E2E_ID"
    # A busy reply with a running step is a barrier before interrupting the loop.
    tries=0
    while [ "$tries" -lt 100 ]; do
        zr inspect "$E2E_ID" --brief
        if [ "$ZORN_RC" -ne 0 ]; then
            assert_exit 4
            assert_field "$ZORN_OUT" error.code E_CELL_BUSY
            running_ms=$(json_field "$ZORN_OUT" error.details.step_running_ms) || e2e_fail 'missing step running time'
            [ "$running_ms" -gt 0 ] && break
        fi
        tries=$((tries + 1))
        sleep 0.02
    done
    [ "$tries" -lt 100 ] || e2e_fail 'step never entered the spin loop'
    ok interrupt "$E2E_ID"
    assert_field "$ZORN_OUT" result.interrupted true
    wait_for_status parked 0
    assert_field "$ZORN_OUT" result.tick 0
    fault=$(json_field "$ZORN_OUT" result.last_fault) || e2e_fail 'missing interrupt fault'
    assert_field "$fault" phase step
    assert_site TRAP_INTERRUPT counter.step 'while s.step_size == 1'
    ok exec "$E2E_ID" 'state.step_size = 2;'
    ok resume "$E2E_ID"
    assert_field "$ZORN_OUT" result.status running
    wait_for_status running 1

    ok pause "$E2E_ID"
    assert_field "$ZORN_OUT" result.status paused
    frozen_tick=$(json_field "$ZORN_OUT" result.tick) || e2e_fail 'missing pause tick'
    ok eval "$E2E_ID" 'state.count'
    assert_field "$ZORN_OUT" result.value "$((999 + 2 * frozen_tick))"
    ok tick "$E2E_ID" 1
    assert_field "$ZORN_OUT" result.status paused
    assert_field "$ZORN_OUT" result.tick "$((frozen_tick + 1))"
    assert_field "$ZORN_OUT" result.ticks_run 1
    ok eval "$E2E_ID" 'state.count'
    assert_field "$ZORN_OUT" result.value "$((999 + 2 * (frozen_tick + 1)))"
    e2e_stop "$E2E_ID"
    e2e_assert_clean
)

failed=0
for proof in '4 automatic rollback' '5 debugger loop'; do
    "proof_${proof%% *}"
    case $? in
        0) echo "PASS proof $proof" ;;
        77) [ "$failed" -eq 0 ] && exit 77 ;;
        *) echo "FAIL proof $proof" >&2; failed=1 ;;
    esac
done
exit "$failed"
