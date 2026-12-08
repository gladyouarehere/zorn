#!/bin/sh
# Exercise Seq<T> through a live queue of jobs that own byte buffers.
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
prog=$root/tests/conformance/run/seq_jobs.zorn
store=$E2E_TMP/store

zr check "$root/tests/conformance/check/fail/seq-mutates-borrow.zorn"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_ALIAS_CONFLICT

# An element borrow cannot overlap a call that removes or reallocates its storage.
e2e_start "$prog" --paused --store "$store"
zr eval queue 'seq_get(in state.jobs, 0)'
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PARTIAL_MOVE
zr call queue count '[]'
assert_exit 1
assert_field "$ZORN_OUT" error.code E_CALL_ARG_UNSUPPORTED
zr eval queue 'seq_get(in state.ids, 0)'
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INDEX_OOB
zr exec queue 'let mut pairs: Seq<[usize; 2]> = seq_new(); for i in 0..16usize { seq_push(inout pairs, [i, i]); } seq_push(inout pairs, pairs[15]); assert pairs[16][1] == 15;'
assert_exit 0
zr tick queue 35
assert_exit 0
zr call queue take 16
assert_exit 0
assert_field "$ZORN_OUT" result.value 16
zr call queue take 0
assert_exit 0
assert_field "$ZORN_OUT" result.value 0
zr call queue take 32
assert_exit 0
assert_field "$ZORN_OUT" result.value 34
zr call queue ordered
assert_exit 0
assert_field "$ZORN_OUT" result.value true
zr state queue --path ids --offset 13 --limit 4
assert_exit 0
assert_field "$ZORN_OUT" result.value '[14, 15, 17, 18]'
assert_field "$ZORN_OUT" result.total 32

check_queue() {
    zr state queue --limit 128
    assert_exit 0
    printf '%s' "$ZORN_OUT" | python3 -c '
import sys, json
state = json.load(sys.stdin)["result"]["value"]
ids = [*range(1, 16), *range(17, 34)]
assert state["ids"] == ids
jobs = [{"data": {"len": 1, "hex": f"{i:02x}"}} for i in ids]
if sys.argv[1] == "migrated":
    for job, i in zip(jobs, ids): job["priority"] = i
assert state["jobs"] == jobs, state["jobs"]
' "$1" || e2e_fail 'queue order, ownership or contents changed'
}
check_queue original
zr eval queue 'seq_get(in state.ids, 32)'
assert_field "$ZORN_OUT" error.code E_EVAL_TRAP
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INDEX_OOB
zr exec queue 'let job = seq_remove(inout state.jobs, 32);'
assert_field "$ZORN_OUT" error.code E_EXEC_TRAP
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INDEX_OOB
check_queue original
zr checkpoint queue
assert_exit 0
e2e_stop queue
e2e_start queue --store "$store" --restore --paused
check_queue original

cat >"$E2E_TMP/priority.tmpl.zorn" <<'ZORN'
patch queue base #{{ir_hash}} {
    struct Job { data: Bytes, priority: u8 }
    fn make_job(id: usize) -> Job {
        let mut b = bytes_new();
        bytes_push(inout b, truncate<u8>(id));
        return Job { data: move b, priority: 0 };
    }
    migrate Job#{{type_hash:Job}} -> Job (old) {
        return Job { priority: bytes_get(in old.data, 0), ..old };
    }
}
ZORN
e2e_template "$E2E_TMP/priority.tmpl.zorn" "$E2E_TMP/priority.zorn" queue
zr patch queue "$E2E_TMP/priority.zorn" --probation-ticks 0
assert_exit 0
check_queue migrated
zr checkpoint queue
assert_exit 0
e2e_stop queue
e2e_start queue --store "$store" --restore --paused
check_queue migrated
e2e_stop queue

cat >"$E2E_TMP/burst.zorn" <<'ZORN'
struct Burst { data: Seq<u64> }
cell burst { state: Burst; caps: []; }
fn burst.init() -> Burst { return Burst { data: seq_new() }; }
fn burst.step(inout s: Burst, dt: f64) -> void {
    for i in 0..4096u64 { seq_push(inout s.data, i); }
}
ZORN
e2e_start "$E2E_TMP/burst.zorn" --paused --mem-limit 20000
zr tick burst 1
zr inspect burst --brief
assert_exit 0
assert_field "$ZORN_OUT" result.status parked
assert_field "$ZORN_OUT" result.last_fault.trap TRAP_OOM
zr state burst --limit 4096
assert_exit 0
printf '%s' "$ZORN_OUT" | python3 -c '
import sys, json
a = json.load(sys.stdin)["result"]["value"]["data"]
assert 16 <= len(a) < 4096 and a == list(range(len(a)))
' || e2e_fail 'failed growth did not retain the successful prefix'
e2e_stop burst
e2e_assert_clean
printf '%s\n' 'typed sequence: growth, traversal, removal, bounds, borrow rejection, owned migration, restart and OOM passed'
