#!/bin/sh
# Live counter acceptance suite (tk-c7a30d): the smallest end-to-end loop through the real CLI,
# compiler, bundle builder and zorn-host. Every host is started paused and advanced only by
# explicit `tick`s, so each value below is exact. Each case prints one machine-readable result
# line `{"case": NAME, ...}` on stdout; later proof and demo suites refer to these case names.
#
#   baseline            41 + one ordinary tick (+1)                         -> 42
#   code_patch          +2 code-only patch, zero probation ticks: same PID, new active hash,
#                       still 41; one tick                                  -> 43
#   probation_rollback  full-snapshot patch whose first probation tick writes 999 and traps:
#                       E_PROBATION_TRAP, rolled_back, history, old hash; still 43; one tick
#                       of the recovered +2 code                            -> 45
#   migration           add multiplier = 3 by migration, zero probation ticks, count kept at 45;
#                       the new step adds 2 * 3                             -> 51
#   migration_trap      (own host) a trapping migration is rejected: old layout, hash and +1
#                       behavior remain                                     -> 42
#   cleanup_on_failure  a failing suite still stops its host and removes its temporary files
. "$E2E_LIB/common.sh"
e2e_init

fixtures=$(pwd)/fixtures
example=$(pwd)/../../../examples/counter

# assert_json JSON PATH EXPECTED_JSON: compares the value at PATH (`.` for the whole value) with
# EXPECTED_JSON as JSON values (object key order is irrelevant; 41 and "41" differ).
assert_json() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
for part in [] if sys.argv[1] == "." else sys.argv[1].split("."):
    if isinstance(v, list):
        v = v[int(part)]
    elif isinstance(v, dict) and part in v:
        v = v[part]
    else:
        sys.exit("no field %s" % sys.argv[1])
want = json.loads(sys.argv[2])
if v != want:
    sys.exit("%s is %s, expected %s" % (sys.argv[1], json.dumps(v), json.dumps(want)))
' "$2" "$3" || e2e_fail "$2 (reply: $1)"
}

# assert_len JSON PATH N: the array at PATH has exactly N elements.
assert_len() {
    json_field "$1" "$2" | python3 -c 'import json, sys; sys.exit(len(json.load(sys.stdin)) != int(sys.argv[1]))' "$3" \
        || e2e_fail "$2 does not have $3 elements (reply: $1)"
}

# result NAME KEY=JSON...: prints one result line for a case.
result() {
    name=$1
    shift
    python3 -c '
import json, sys
out = {"case": sys.argv[1]}
for kv in sys.argv[2:]:
    k, _, v = kv.partition("=")
    out[k] = json.loads(v)
print(json.dumps(out, sort_keys=True))
' "$name" "$@"
}

# instantiate FIXTURE NAME: fills the fixture's hashes from the live process into a distinct
# file under the private temporary directory and prints its path.
instantiate() {
    out=$E2E_TMP/$2.zorn
    [ ! -e "$out" ] || e2e_fail "instantiated twice: $out"
    e2e_template "$1" "$out" "$E2E_ID"
    echo "$out"
}

# The state as a JSON value, and the brief inspect reply.
state_value() {
    zr state "$E2E_ID"
    assert_exit 0
    json_field "$ZORN_OUT" result.value
}
inspect_brief() {
    zr inspect "$E2E_ID" --brief
    assert_exit 0
    INSPECT=$ZORN_OUT
}
tick1() {
    zr tick "$E2E_ID" 1
    assert_exit 0
    assert_field "$ZORN_OUT" result.ticks_run 1
    assert_field "$ZORN_OUT" result.status paused
}

start_counter() {
    e2e_start "$example/counter.zorn" --paused
    inspect_brief
    assert_field "$INSPECT" result.status paused
    assert_field "$INSPECT" result.generation 1
    assert_field "$INSPECT" result.tick 0
    assert_json "$(state_value)" . '{"count": 41, "step_size": 1}'
}

# ---- baseline: an independent run of the unpatched program ------------------------------------
start_counter
tick1
assert_json "$(state_value)" . '{"count": 42, "step_size": 1}'
result baseline "count=42"

# The published §4.6 migration copies the live fields, not the initializer.
zr patch "$E2E_ID" "$(instantiate "$example/patch_v2_migrate.zorn" v2)" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.migrated true
assert_json "$(state_value)" . '{"count": 42, "step_size": 1, "multiplier": 2}'
tick1
assert_json "$(state_value)" . '{"count": 44, "step_size": 1, "multiplier": 2}'
result example_migration "count_after_migration=42" "count=44"
e2e_stop "$E2E_ID"

# ---- code_patch: +2 with zero probation ticks on a fresh host ----------------------------------
start_counter
pid0=$E2E_PID
hash1=$(json_field "$INSPECT" result.ir_hash)
state_hash=$(json_field "$INSPECT" result.state_type_hash)

zr patch "$E2E_ID" "$(instantiate "$example/patch_code_only.zorn" add2)" --probation-ticks 0 --note add2
assert_exit 0
assert_field "$ZORN_OUT" result.old_gen 1
assert_field "$ZORN_OUT" result.new_gen 2
assert_field "$ZORN_OUT" result.migrated false
assert_field "$ZORN_OUT" result.probation_ticks 0
hash2=$(json_field "$ZORN_OUT" result.ir_hash)
[ "$hash2" != "$hash1" ] || e2e_fail "the patch did not change ir_hash ($hash1)"

# Same process: the only host in the runtime directory is still the one we started.
kill -0 "$pid0" 2>/dev/null || e2e_fail "host $pid0 is gone after the patch"
zr list
assert_exit 0
assert_len "$ZORN_OUT" result.processes 1
assert_field "$ZORN_OUT" result.processes.0.pid "$pid0"
assert_field "$ZORN_OUT" result.processes.0.id "$E2E_ID"

inspect_brief
assert_field "$INSPECT" result.ir_hash "$hash2"
assert_field "$INSPECT" result.base_ir_hash "$hash1"
assert_field "$INSPECT" result.state_type_hash "$state_hash"
assert_field "$INSPECT" result.generation 2
assert_field "$INSPECT" result.tick 0
assert_json "$(state_value)" . '{"count": 41, "step_size": 1}'
tick1
assert_json "$(state_value)" . '{"count": 43, "step_size": 1}'
result code_patch "pid=$pid0" "old_hash=\"$hash1\"" "new_hash=\"$hash2\"" "count_after_patch=41" "count=43"

# ---- probation_rollback: write 999, trap, restore the full snapshot ----------------------------
inspect_brief
images=$(json_field "$INSPECT" result.images_loaded)
zr patch "$E2E_ID" "$(instantiate "$fixtures/patch_write999_trap.zorn" write999)" --snapshot full --probation-ticks 1 --note write999
assert_exit 4
assert_field "$ZORN_OUT" ok false
assert_field "$ZORN_OUT" error.code E_PROBATION_TRAP
assert_json "$ZORN_OUT" error.details.rolled_back true
assert_field "$ZORN_OUT" error.details.base_ir_hash "$hash2"
assert_field "$ZORN_OUT" error.details.fault.kind trap
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_ASSERT
assert_field "$ZORN_OUT" error.details.fault.phase probation
assert_field "$ZORN_OUT" error.details.fault.function counter.step
assert_field "$ZORN_OUT" error.details.fault.expr 'assert s.count != 999'
assert_field "$ZORN_OUT" error.details.fault.gen 3
assert_json "$ZORN_OUT" error.details.fault.tainted false
hash_bad=$(json_field "$ZORN_OUT" error.details.ir_hash)

zr history "$E2E_ID"
assert_exit 0
hist=$ZORN_OUT
assert_len "$hist" result.entries 3
assert_field "$hist" result.entries.1.gen 2
assert_field "$hist" result.entries.1.ir_hash "$hash2"
assert_field "$hist" result.entries.1.status active
assert_field "$hist" result.entries.2.kind patch
assert_field "$hist" result.entries.2.gen 3
assert_field "$hist" result.entries.2.parent_gen 2
assert_field "$hist" result.entries.2.ir_hash "$hash_bad"
assert_field "$hist" result.entries.2.status rolled_back
assert_field "$hist" result.entries.2.error E_PROBATION_TRAP
assert_field "$hist" result.entries.2.fault.trap TRAP_ASSERT
assert_field "$hist" result.entries.2.note write999

inspect_brief
assert_field "$INSPECT" result.ir_hash "$hash2"
assert_field "$INSPECT" result.generation 2
assert_field "$INSPECT" result.status paused
assert_field "$INSPECT" result.tick 1
assert_field "$INSPECT" result.images_loaded "$images"
assert_json "$(state_value)" . '{"count": 43, "step_size": 1}'
tick1
assert_json "$(state_value)" . '{"count": 45, "step_size": 1}'
result probation_rollback "error=\"E_PROBATION_TRAP\"" "rolled_back=true" "active_hash=\"$hash2\"" \
    "count_after_rollback=43" "count=45"

# ---- migration: multiplier = 3, zero probation ticks -------------------------------------------
zr patch "$E2E_ID" "$(instantiate "$fixtures/patch_multiplier.zorn" multiplier)" --probation-ticks 0 --note multiplier
assert_exit 0
assert_field "$ZORN_OUT" result.old_gen 2
assert_field "$ZORN_OUT" result.new_gen 4
assert_field "$ZORN_OUT" result.migrated true
assert_field "$ZORN_OUT" result.probation_ticks 0
hash3=$(json_field "$ZORN_OUT" result.ir_hash)
state_hash3=$(json_field "$ZORN_OUT" result.state_type_hash)
[ "$state_hash3" != "$state_hash" ] || e2e_fail "the migration did not change state_type_hash"

inspect_brief
assert_field "$INSPECT" result.ir_hash "$hash3"
assert_field "$INSPECT" result.state_type_hash "$state_hash3"
assert_field "$INSPECT" result.generation 4
assert_json "$(state_value)" . '{"count": 45, "step_size": 1, "multiplier": 3}'
tick1
assert_json "$(state_value)" . '{"count": 51, "step_size": 1, "multiplier": 3}'
kill -0 "$pid0" 2>/dev/null || e2e_fail "host $pid0 is gone after the migration"
result migration "pid=$pid0" "new_hash=\"$hash3\"" "count_after_migration=45" "count=51"
e2e_stop "$E2E_ID"

# ---- migration_trap: a trapping migration leaves the old program running -----------------------
start_counter
hash1=$(json_field "$INSPECT" result.ir_hash)
zr patch "$E2E_ID" "$(instantiate "$fixtures/patch_migrate_trap.zorn" migrate_trap)" --probation-ticks 0 --note migrate_trap
assert_exit 4
assert_field "$ZORN_OUT" error.code E_MIGRATION_TRAP
assert_json "$ZORN_OUT" error.details.rolled_back false
assert_field "$ZORN_OUT" error.details.base_ir_hash "$hash1"
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INT_OVERFLOW
assert_field "$ZORN_OUT" error.details.fault.phase migrate
assert_field "$ZORN_OUT" error.details.fault.expr 'old.count + 9223372036854775807'

zr history "$E2E_ID"
assert_exit 0
assert_len "$ZORN_OUT" result.entries 2
assert_field "$ZORN_OUT" result.entries.0.status active
assert_field "$ZORN_OUT" result.entries.1.status rejected
assert_json "$ZORN_OUT" result.entries.1.gen null
assert_field "$ZORN_OUT" result.entries.1.error E_MIGRATION_TRAP

inspect_brief
assert_field "$INSPECT" result.ir_hash "$hash1"
assert_field "$INSPECT" result.state_type_hash "$state_hash"
assert_field "$INSPECT" result.generation 1
assert_field "$INSPECT" result.images_loaded 1
assert_json "$(state_value)" . '{"count": 41, "step_size": 1}'
tick1
assert_json "$(state_value)" . '{"count": 42, "step_size": 1}'
result migration_trap "error=\"E_MIGRATION_TRAP\"" "rolled_back=false" "active_hash=\"$hash1\"" "count=42"
e2e_stop "$E2E_ID"

# ---- cleanup_on_failure: a failing run still stops its host and removes its files ---------------
record=$E2E_TMP/failing.record
(
    unset ZORN_RUNTIME_DIR E2E_TMP
    . "$E2E_LIB/common.sh"
    e2e_init
    e2e_start "$example/counter.zorn" --paused
    echo "$E2E_PID $E2E_TMP" >"$record"
    e2e_fail "deliberate failure"
) >/dev/null 2>&1
status=$?
[ "$status" -eq 1 ] || e2e_fail "the failing run exited $status, expected 1"
[ -s "$record" ] || e2e_fail "the failing run did not start its host"
read -r fpid ftmp <"$record"
n=0
while kill -0 "$fpid" 2>/dev/null; do
    n=$((n + 1))
    [ "$n" -le 50 ] || e2e_fail "host $fpid of the failing run is still alive"
    # Bounded wait for the host to exit after SIGKILL.
    python3 -c 'import time; time.sleep(0.1)'
done
[ ! -e "$ftmp" ] || e2e_fail "the failing run left $ftmp behind"
result cleanup_on_failure "host_stopped=true" "tmp_removed=true"

e2e_assert_clean
