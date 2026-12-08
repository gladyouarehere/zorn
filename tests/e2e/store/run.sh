#!/bin/sh
# Durable generation store suite (DESIGN.md §7.8): restarts through the real CLI, compiler and
# zorn-host with `--store DIR`. Every host is started paused and advanced only by explicit
# `tick`s, so each value below is exact. Hosts are crashed with SIGKILL, never with a sleep.
#
#   stop_restore        code-only patch, then a migrating patch; clean stop; `--restore` resumes
#                       from the shutdown checkpoint: same generation, ir_hash, tick and state
#   source_roundtrip    after `run <cell-name> --store DIR --restore`, `zorn source` compiles
#                       back to the active ir_hash (counter and particle simulation)
#   kill_after_patch    kill -9 right after a committed migrating patch: `--restore` comes back on
#                       the committed generation, ir_hash and migrated state
#   lineage_replay      paused from the root commit on: checkpoint at gen 1, two migrating
#                       zero-probation patches of an Arena element type, kill -9; `--restore`
#                       replays both patch commits to gen 3 and both handles still resolve
#   lineage_broken      as lineage_replay, with the gen 2 artifact deleted: startup fails with
#                       E_CHECKPOINT_LINEAGE_BROKEN
#   checkpoint_skipped  two optional checkpoints, kill -9, newest truncated: `--restore` resumes
#                       at the older checkpoint's tick with a checkpoint_skipped warning
#   replay_boundary     acknowledged code-only patch after two ticks, kill -9: `--restore` resumes
#                       the durable head (gen 2, tick 2); then uncheckpointed ticks and an `exec`,
#                       kill -9 again: `--restore` comes back on that same anchor, reports the
#                       exec in skipped_exec (seq, gen, tick, source) and replays neither the
#                       ticks nor the exec
. "$E2E_LIB/common.sh"
e2e_init

examples=$(pwd)/../../../examples
counter=$examples/counter
sim=$examples/live_sim
mass_patch=$(pwd)/patch_add_mass.zorn

# The store needs a host that accepts --store (the CLI's own live tests probe it the same way).
host=${ZORN_HOST:-$(pwd)/../../../runtime/build/zorn-host}
if [ -x "$host" ] && ! "$host" --store=/nonexistent --print-platform >/dev/null 2>&1; then
    e2e_skip "$host does not support --store"
fi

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

assert_exec_source() {
    printf '%s' "$1" | python3 -c '
import json, sys
from pathlib import Path

entry = json.load(sys.stdin)
for part in sys.argv[1].split("."):
    entry = entry[int(part)] if isinstance(entry, list) else entry[part]
assert entry["source"] == Path(sys.argv[2]).read_bytes().decode("utf-8"), "exec source differs from file"
assert "source_truncated" not in entry
' "$2" "$exec_file" || e2e_fail "exec source at $2"
}

# journal_last DIR TYPE: the last journal record of TYPE, as JSON.
journal_last() {
    python3 -c '
import json, sys
recs = [json.loads(l) for l in open(sys.argv[1] + "/journal.ndjson") if l.strip()]
seqs = [r["seq"] for r in recs]
if seqs != sorted(set(seqs)):
    sys.exit("journal seq is not strictly increasing: %s" % seqs)
recs = [r for r in recs if r["type"] == sys.argv[2]]
if not recs:
    sys.exit("no %s record" % sys.argv[2])
print(json.dumps(recs[-1]))
' "$1" "$2" || e2e_fail "reading the journal of $1"
}

# checkpoint_seq PATH: the journal seq a checkpoint file is named after.
checkpoint_seq() {
    basename "$1" .zornstate
}

inspect_brief() {
    zr inspect "$1" --brief
    assert_exit 0
    INSPECT=$ZORN_OUT
}
state_value() {
    zr state "$1"
    assert_exit 0
    json_field "$ZORN_OUT" result.value
}
tick() {
    zr tick "$1" "$2"
    assert_exit 0
    assert_field "$ZORN_OUT" result.ticks_run "$2"
}

# fingerprint TARGET: generation, ir_hash, state_type_hash, tick and the full state.
fingerprint() {
    inspect_brief "$1"
    for field in generation ir_hash state_type_hash tick status; do
        printf '%s=%s\n' "$field" "$(json_field "$INSPECT" "result.$field")"
    done
    printf 'state=%s\n' "$(state_value "$1")"
}

# fill TEMPLATE NAME TARGET: fills a patch template from the live process; prints its path.
fill() {
    out=$E2E_TMP/$2.zorn
    e2e_template "$1" "$out" "$3"
    echo "$out"
}

# patch TARGET FILE: a zero-probation patch that must succeed; PATCH holds the reply.
patch() {
    zr patch "$1" "$2" --probation-ticks 0
    assert_exit 0
    assert_field "$ZORN_OUT" result.probation_ticks 0
    PATCH=$ZORN_OUT
}

# crash ID PID: SIGKILL the host, wait until it is gone, and let `list` reap its sidecar.
crash() {
    kill -9 "$2" || e2e_fail "kill -9 $2"
    n=0
    while kill -0 "$2" 2>/dev/null; do
        n=$((n + 1))
        [ "$n" -le 100 ] || e2e_fail "host $2 survived SIGKILL"
        # Bounded wait for the host to exit after SIGKILL.
        python3 -c 'import time; time.sleep(0.05)'
    done
    zr list
    assert_exit 0
    case $ZORN_OUT in *"\"$1\""*) e2e_fail "$1 is still listed after SIGKILL: $ZORN_OUT" ;; esac
}

# restore NAME DIR [run flags...]: restarts the stored cell NAME from DIR with --restore (no
# source file); STORE holds the ready line's store object.
restore() {
    name=$1 dir=$2
    shift 2
    e2e_start "$name" --store "$dir" --restore --paused "$@"
    assert_field "$ZORN_OUT" result.store_dir "$dir"
    assert_field "$ZORN_OUT" result.cell_name "$name"
    STORE=$(json_field "$ZORN_OUT" result.store)
    assert_json "$STORE" dir "\"$dir\""
    assert_json "$STORE" new false
    assert_json "$STORE" restored true
    assert_json "$STORE" reinitialized false
}

# source_roundtrip TARGET: `zorn source` compiles back to the active ir_hash.
source_roundtrip() {
    inspect_brief "$1"
    active=$(json_field "$INSPECT" result.ir_hash)
    src=$E2E_TMP/source-$1.zorn
    "$ZORN" source "$1" >"$src" || e2e_fail "zorn source $1"
    zr check "$src"
    assert_exit 0
    assert_field "$ZORN_OUT" result.ir_hash "$active"
    echo "PASS store: source of $1 reproduces ir_hash $active"
}

# ---- stop_restore -------------------------------------------------------------------------------
s1=$E2E_TMP/s1
e2e_start "$counter/counter.zorn" --store "$s1" --paused
assert_field "$ZORN_OUT" result.store_dir "$s1"
assert_json "$ZORN_OUT" result.store.new true
assert_json "$ZORN_OUT" result.store.restored false
assert_json "$ZORN_OUT" result.store.gen 1
assert_json "$ZORN_OUT" result.store.tick 0
assert_json "$ZORN_OUT" result.store.replayed '[]'
tick "$E2E_ID" 2
assert_json "$(state_value "$E2E_ID")" . '{"count": 43, "step_size": 1}'

patch "$E2E_ID" "$(fill "$counter/patch_code_only.zorn" s1-add2 "$E2E_ID")"
assert_field "$PATCH" result.new_gen 2
assert_field "$PATCH" result.migrated false
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 45, "step_size": 1}'

patch "$E2E_ID" "$(fill "$counter/patch_v2_migrate.zorn" s1-v2 "$E2E_ID")"
assert_field "$PATCH" result.new_gen 3
assert_field "$PATCH" result.migrated true
hash3=$(json_field "$PATCH" result.ir_hash)
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 47, "step_size": 1, "multiplier": 2}'
before=$(fingerprint "$E2E_ID") || exit 1
commit=$(journal_last "$s1" commit)
assert_field "$commit" gen 3
assert_field "$commit" transition patch
assert_field "$commit" ir_hash "$hash3"
commit3=$(json_field "$commit" seq)
[ -d "$s1/artifacts/$(json_field "$commit" artifact)" ] || e2e_fail "the gen 3 artifact is not stored"
e2e_stop "$E2E_ID"

shutdown=$(journal_last "$s1" checkpoint)
assert_field "$shutdown" reason shutdown
assert_field "$shutdown" commit "$commit3"
assert_field "$shutdown" gen 3
assert_field "$shutdown" tick 4
shutdown_seq=$(json_field "$shutdown" seq)
[ -s "$s1/checkpoints/$shutdown_seq.zornstate" ] || e2e_fail "no shutdown checkpoint file $shutdown_seq.zornstate"

restore counter "$s1"
assert_json "$STORE" gen 3
assert_json "$STORE" commit_id "$commit3"
assert_json "$STORE" tick 4
assert_json "$STORE" replayed '[]'
assert_json "$STORE" checkpoint.seq "$shutdown_seq"
assert_json "$STORE" checkpoint.tick 4
after=$(fingerprint "$E2E_ID") || exit 1
[ "$after" = "$before" ] || e2e_fail "restore after stop changed the process:
before: $before
after:  $after"
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 3
assert_field "$INSPECT" result.ir_hash "$hash3"
assert_field "$INSPECT" result.tick 4
echo "PASS store: stop_restore resumes gen 3 at tick 4"

# ---- source_roundtrip (counter) -----------------------------------------------------------------
source_roundtrip "$E2E_ID"
# The migrated step (count + step_size * multiplier) is the code that runs.
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 49, "step_size": 1, "multiplier": 2}'
e2e_stop "$E2E_ID"

# ---- kill_after_patch ---------------------------------------------------------------------------
s2=$E2E_TMP/s2
e2e_start "$counter/counter.zorn" --store "$s2" --paused
tick "$E2E_ID" 3
patch "$E2E_ID" "$(fill "$counter/patch_v2_migrate.zorn" s2-v2 "$E2E_ID")"
assert_field "$PATCH" result.new_gen 2
assert_field "$PATCH" result.migrated true
hash2=$(json_field "$PATCH" result.ir_hash)
type2=$(json_field "$PATCH" result.state_type_hash)
assert_json "$(state_value "$E2E_ID")" . '{"count": 44, "step_size": 1, "multiplier": 2}'
commit=$(journal_last "$s2" commit)
assert_field "$commit" gen 2
assert_field "$commit" ir_hash "$hash2"
commit2=$(json_field "$commit" seq)
crash "$E2E_ID" "$E2E_PID"

restore counter "$s2"
assert_json "$STORE" gen 2
assert_json "$STORE" commit_id "$commit2"
assert_json "$STORE" tick 3
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 2
assert_field "$INSPECT" result.ir_hash "$hash2"
assert_field "$INSPECT" result.state_type_hash "$type2"
assert_field "$INSPECT" result.tick 3
assert_json "$(state_value "$E2E_ID")" . '{"count": 44, "step_size": 1, "multiplier": 2}'
zr eval "$E2E_ID" 'state.step_size > 0 && state.multiplier >= 1'
assert_exit 0
assert_json "$ZORN_OUT" result.value true
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 46, "step_size": 1, "multiplier": 2}'
e2e_stop "$E2E_ID"
echo "PASS store: kill_after_patch restores committed gen 2"

# ---- lineage setup: checkpoint at gen 1, two migrating zero-probation patches, kill -9 -----------
# Sets CKPT1 (checkpoint seq), P1 and P2 (patch commit seqs), A1 (gen 2 artifact), HASH3 and
# SIM_BEFORE (fingerprint of gen 3).
lineage_setup() {
    dir=$1
    e2e_start "$sim/sim.zorn" --store "$dir" --paused --grant log
    zr checkpoint "$E2E_ID"
    assert_exit 0
    assert_field "$ZORN_OUT" result.tick 0
    CKPT1=$(checkpoint_seq "$(json_field "$ZORN_OUT" result.path)")
    record=$(journal_last "$dir" checkpoint)
    assert_field "$record" seq "$CKPT1"
    assert_field "$record" gen 1
    assert_field "$record" reason request

    patch "$E2E_ID" "$(fill "$sim/patch_add_drag.zorn" "$(basename "$dir")-drag" "$E2E_ID")"
    assert_field "$PATCH" result.new_gen 2
    assert_field "$PATCH" result.migrated true
    commit=$(journal_last "$dir" commit)
    P1=$(json_field "$commit" seq)
    A1=$(json_field "$commit" artifact)
    # No tick, exec or probation since the root: the patch binds no checkpoint of its own.
    assert_json "$commit" checkpoint null

    patch "$E2E_ID" "$(fill "$mass_patch" "$(basename "$dir")-mass" "$E2E_ID")"
    assert_field "$PATCH" result.new_gen 3
    assert_field "$PATCH" result.migrated true
    HASH3=$(json_field "$PATCH" result.ir_hash)
    commit=$(journal_last "$dir" commit)
    P2=$(json_field "$commit" seq)
    assert_json "$commit" checkpoint null
    assert_json "$commit" parent "$P1"
    [ "$(json_field "$commit" artifact)" != "$A1" ] || e2e_fail "both patches share artifact $A1"

    zr eval "$E2E_ID" "$leader.mass == 11.0f32 && $leader.position == 10.0f32 && $follower.mass == 1.0f32 && $follower.position == 0.0f32"
    assert_exit 0
    assert_json "$ZORN_OUT" result.value true
    SIM_BEFORE=$(fingerprint "$E2E_ID") || exit 1
    crash "$E2E_ID" "$E2E_PID"
}
leader='state.particles[state.leader]'
follower='state.particles[unwrap(state.follower)]'

# ---- lineage_replay -----------------------------------------------------------------------------
s3=$E2E_TMP/s3
lineage_setup "$s3"
restore sim "$s3" --grant log
assert_json "$STORE" checkpoint.seq "$CKPT1"
assert_json "$STORE" checkpoint.tick 0
assert_json "$STORE" replayed "[$P1, $P2]"
assert_json "$STORE" gen 3
assert_json "$STORE" commit_id "$P2"
assert_json "$STORE" tick 0
after=$(fingerprint "$E2E_ID") || exit 1
[ "$after" = "$SIM_BEFORE" ] || e2e_fail "lineage replay changed the process:
before: $SIM_BEFORE
after:  $after"
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 3
assert_field "$INSPECT" result.ir_hash "$HASH3"
# Each handle resolves to its own element: mass was derived from that element's position.
zr eval "$E2E_ID" "$leader.mass == 11.0f32 && $leader.position == 10.0f32 && $leader.drag == 0.5f32 && $leader.energy == 8.0f32"
assert_exit 0
assert_json "$ZORN_OUT" result.value true
zr eval "$E2E_ID" "$follower.mass == 1.0f32 && $follower.position == 0.0f32 && $follower.drag == 0.5f32 && $follower.energy == 2.0f32"
assert_exit 0
assert_json "$ZORN_OUT" result.value true
tick "$E2E_ID" 1
zr eval "$E2E_ID" "$leader.position == 12.0f32 && $follower.position == 1.0f32 && $leader.mass == 11.0f32"
assert_exit 0
assert_json "$ZORN_OUT" result.value true
echo "PASS store: lineage_replay replays commits $P1 and $P2 to gen 3 with handles intact"
source_roundtrip "$E2E_ID"
e2e_stop "$E2E_ID"

# ---- lineage_broken -----------------------------------------------------------------------------
s4=$E2E_TMP/s4
lineage_setup "$s4"
[ -d "$s4/artifacts/$A1" ] || e2e_fail "no artifact directory $A1"
rm -rf "${s4:?}/artifacts/$A1"
zr run sim --store "$s4" --restore --paused --grant log --detach
[ "$ZORN_RC" -ne 0 ] || e2e_fail "restore without the gen 2 artifact started: $ZORN_OUT"
assert_field "$ZORN_OUT" ok false
assert_field "$ZORN_OUT" error.code E_CHECKPOINT_LINEAGE_BROKEN
assert_field "$ZORN_OUT" error.details.missing artifact
zr list
assert_exit 0
assert_json "$ZORN_OUT" result.processes '[]'
echo "PASS store: lineage_broken fails with E_CHECKPOINT_LINEAGE_BROKEN"

# ---- checkpoint_skipped -------------------------------------------------------------------------
s5=$E2E_TMP/s5
e2e_start "$counter/counter.zorn" --store "$s5" --paused
tick "$E2E_ID" 2
zr checkpoint "$E2E_ID"
assert_exit 0
assert_field "$ZORN_OUT" result.tick 2
older_path=$(json_field "$ZORN_OUT" result.path)
older=$(checkpoint_seq "$older_path")
tick "$E2E_ID" 3
zr checkpoint "$E2E_ID"
assert_exit 0
assert_field "$ZORN_OUT" result.tick 5
newer_path=$(json_field "$ZORN_OUT" result.path)
newer_bytes=$(json_field "$ZORN_OUT" result.bytes)
newer=$(checkpoint_seq "$newer_path")
[ "$newer" -gt "$older" ] || e2e_fail "checkpoint seqs $older, $newer are not increasing"
[ "$newer_path" = "$s5/checkpoints/$newer.zornstate" ] || e2e_fail "unexpected checkpoint path $newer_path"
crash "$E2E_ID" "$E2E_PID"
[ "$(wc -c <"$newer_path")" -eq "$newer_bytes" ] || e2e_fail "$newer_path is not $newer_bytes bytes"
python3 -c 'import os, sys; os.truncate(sys.argv[1], int(sys.argv[2]) // 2)' "$newer_path" "$newer_bytes" \
    || e2e_fail "truncating $newer_path"

restore counter "$s5"
assert_json "$STORE" checkpoint.seq "$older"
assert_json "$STORE" checkpoint.tick 2
assert_json "$STORE" tick 2
assert_json "$STORE" gen 1
printf '%s' "$STORE" | python3 -c '
import json, sys
w = [w for w in json.load(sys.stdin)["warnings"] if w.get("kind") == "checkpoint_skipped"]
if not any(x.get("code") == "E_CHECKPOINT_INVALID" and x.get("seq") == int(sys.argv[1]) for x in w):
    sys.exit("no checkpoint_skipped E_CHECKPOINT_INVALID warning for seq %s in %s" % (sys.argv[1], w))
' "$newer" || e2e_fail "store warnings: $STORE"
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 1
assert_field "$INSPECT" result.tick 2
assert_json "$(state_value "$E2E_ID")" . '{"count": 43, "step_size": 1}'
e2e_stop "$E2E_ID"
echo "PASS store: checkpoint_skipped skips seq $newer and resumes at tick 2 from seq $older"

# ---- replay_boundary ----------------------------------------------------------------------------
s6=$E2E_TMP/s6
e2e_start "$counter/counter.zorn" --store "$s6" --paused
tick "$E2E_ID" 2
patch "$E2E_ID" "$(fill "$counter/patch_code_only.zorn" s6-add2 "$E2E_ID")"
assert_field "$PATCH" result.new_gen 2
assert_field "$PATCH" result.migrated false
hash2=$(json_field "$PATCH" result.ir_hash)
commit=$(journal_last "$s6" commit)
assert_field "$commit" gen 2
assert_field "$commit" ir_hash "$hash2"
# Two ticks since the root: the patch commit binds its own state of tick 2.
assert_field "$commit" tick 2
[ "$(json_field "$commit" checkpoint.bytes)" -gt 0 ] || e2e_fail "commit binds no checkpoint: $commit"
commit2=$(json_field "$commit" seq)
crash "$E2E_ID" "$E2E_PID"

# The acknowledged patch is the durable head.
restore counter "$s6"
assert_json "$STORE" gen 2
assert_json "$STORE" commit_id "$commit2"
assert_json "$STORE" tick 2
assert_json "$STORE" checkpoint.commit_id "$commit2"
assert_json "$STORE" checkpoint.tick 2
assert_json "$STORE" replayed '[]'
assert_json "$STORE" skipped_exec '[]'
assert_json "$STORE" skipped_ticks 0
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 2
assert_field "$INSPECT" result.ir_hash "$hash2"
assert_field "$INSPECT" result.tick 2
assert_json "$(state_value "$E2E_ID")" . '{"count": 43, "step_size": 1}'
# The anchor is the patch commit itself, which carries the tick 2 state.
assert_json "$STORE" checkpoint.seq "$commit2"

# Uncheckpointed ordinary steps and an exec after the anchor, then kill -9.
tick "$E2E_ID" 3
assert_json "$(state_value "$E2E_ID")" . '{"count": 49, "step_size": 1}'
exec_file=$E2E_TMP/long-exec.zorn
oversized_exec=$E2E_TMP/oversized-exec.zorn
python3 - "$exec_file" "$oversized_exec" <<'PY' || e2e_fail "writing exec sources"
import sys
from pathlib import Path

# The old byte limit cut the multibyte character in half.
Path(sys.argv[1]).write_bytes(b"//" + b"x" * (512 * 1024 - 3) + "é\n".encode()
                             + b"state.count = state.count + 1000; state.step_size = 5;\n")
# Raw text fits, but JSON escaping doubles the backslashes. The trap detects any execution.
Path(sys.argv[2]).write_bytes(b"//" + b"\\" * (512 * 1024) + b"\nassert false;\n")
PY
zr exec "$E2E_ID" -f "$oversized_exec"
assert_exit 4
assert_field "$ZORN_OUT" error.code E_STORE_WRITE
assert_json "$ZORN_OUT" error.details.max_record_bytes 1048575
assert_json "$(state_value "$E2E_ID")" . '{"count": 49, "step_size": 1}'
zr history "$E2E_ID"
assert_exit 0
printf '%s' "$ZORN_OUT" | python3 -c 'import json, sys; assert len(json.load(sys.stdin)["result"]["entries"]) == 2' \
    || e2e_fail "oversized exec was recorded"

zr exec "$E2E_ID" -f "$exec_file"
assert_exit 0
assert_json "$(state_value "$E2E_ID")" . '{"count": 1049, "step_size": 5}'
exec_rec=$(journal_last "$s6" exec)
assert_field "$exec_rec" status applied
assert_field "$exec_rec" gen 2
assert_field "$exec_rec" tick 5
exec_seq=$(json_field "$exec_rec" seq)
zr history "$E2E_ID"
assert_exit 0
assert_exec_source "$ZORN_OUT" result.entries.2
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 1051, "step_size": 5}'
# Neither the ticks nor the exec published a checkpoint or a commit: the exec is the last record.
python3 -c '
import json, sys
recs = [json.loads(l) for l in open(sys.argv[1] + "/journal.ndjson") if l.strip()]
if recs[-1]["seq"] != int(sys.argv[2]) or any(r["type"] == "checkpoint" for r in recs):
    sys.exit("unexpected journal tail %s" % [(r["seq"], r["type"]) for r in recs])
' "$s6" "$exec_seq" || e2e_fail "journal of $s6"
crash "$E2E_ID" "$E2E_PID"

# Restore the last durable anchor; the exec is reported, not repeated.
restore counter "$s6"
assert_json "$STORE" gen 2
assert_json "$STORE" commit_id "$commit2"
assert_json "$STORE" tick 2
assert_json "$STORE" checkpoint.seq "$commit2"
assert_json "$STORE" checkpoint.tick 2
assert_json "$STORE" replayed '[]'
assert_field "$STORE" skipped_exec.0.seq "$exec_seq"
assert_field "$STORE" skipped_exec.0.gen 2
assert_field "$STORE" skipped_exec.0.tick 5
assert_exec_source "$STORE" skipped_exec.0
# The journal proves the ticks up to the exec (tick 5) were lost; the last tick left no record.
assert_json "$STORE" skipped_ticks 3
inspect_brief "$E2E_ID"
assert_field "$INSPECT" result.generation 2
assert_field "$INSPECT" result.ir_hash "$hash2"
assert_field "$INSPECT" result.tick 2
assert_json "$(state_value "$E2E_ID")" . '{"count": 43, "step_size": 1}'
# The history keeps the skipped exec as an event of the past.
zr history "$E2E_ID"
assert_exit 0
assert_field "$ZORN_OUT" result.entries.2.kind exec
assert_field "$ZORN_OUT" result.entries.2.seq "$exec_seq"
assert_exec_source "$ZORN_OUT" result.entries.2
# Gen 2 code with the anchored step_size: +2 per tick from count 43.
tick "$E2E_ID" 1
assert_json "$(state_value "$E2E_ID")" . '{"count": 45, "step_size": 1}'
e2e_stop "$E2E_ID"
echo "PASS store: replay_boundary restores gen 2 at tick 2 and skips exec $exec_seq"

# ---- arena_stop_restore: preserve the next allocation, not just the live particles ---------------
for run in reference restarted; do
    store=$E2E_TMP/arena-$run
    e2e_start "$sim/sim.zorn" --store "$store" --paused --grant log
    zr exec "$E2E_ID" 'let extra = arena_alloc(inout state.particles, particle(1.0f32, 1.0f32));
        let follower = unwrap(state.follower);
        state.follower = None;
        assert arena_free(inout state.particles, follower);
        assert arena_free(inout state.particles, extra);'
    assert_exit 0
    if [ "$run" = restarted ]; then
        e2e_stop "$E2E_ID"
        restore sim "$store" --grant log
    fi
    zr exec "$E2E_ID" 'let h = arena_alloc(inout state.particles, particle(3.0f32, 1.0f32)); state.leader = h;'
    assert_exit 0
    zr state "$E2E_ID" --path leader
    assert_exit 0
    if [ "$run" = reference ]; then
        handle=$(json_field "$ZORN_OUT" result.value)
        [ "$(json_field "$handle" gen)" -gt 1 ] || e2e_fail "expected a reused slot: $handle"
    else
        assert_json "$ZORN_OUT" result.value "$handle"
    fi
    e2e_stop "$E2E_ID"
done
echo "PASS store: arena_stop_restore preserves the next handle's index and generation"

e2e_assert_clean
