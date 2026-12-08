#!/bin/sh
# Linux 1.0 interactive programming (DESIGN.md §10.6 "Interactive programming", §§7.5, 8.2, 8.6.1):
# inspect a failed job, correct its input or skip it, and resume processing in the same process
# while preserving completed work. Run from the repository root:
#
#   sh tests/e2e/linux-language/recover.sh
#
# The program is examples/job-processor/jobs.zorn: a running cell that finishes one submitted job per
# tick. An invalid record is a domain error that traps inside the step before the step records
# anything, so the cell parks with that job still pending. Each case prints one machine-readable
# line `{"case": NAME, ...}` on stdout.
#
#   correct   one `zorn --json repl` session: a valid job is processed; an invalid one
#             (people = 0) parks the cell with TRAP_DIV_ZERO at `total / j.people`. While parked a
#             third job is queued; `:inspect` shows the fault, an expression shows the pending
#             record, a wrong state edit is refused by the invariants and restored, the corrected
#             value is written with `:exec`, and `:resume` processes the corrected job and then
#             the queued one. A second `:resume` is E_NOT_PARKED and the session continues
#   skip      a text-mode session: an invalid record (qty < 0) parks the cell with TRAP_ASSERT;
#             `:call skip` with a stale id changes nothing, with the pending id it skips the
#             record; `:resume` continues and the next job submitted in the session is processed
#   ledger    the same process (pid, generation 1, ir_hash, no patch in history) holds every job
#             id exactly once in submission order with its expected result; counters agree with
#             the outcomes; history records each submission, both skip calls and the correction
#             exactly once, and not the refused edit
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
case $ZORN in /*) ;; *) ZORN=$root/$ZORN ;; esac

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

# json_eval JSON PYTHON-EXPR: the expression over `v` (the parsed JSON) must be true.
json_eval() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)
' "$2" || e2e_fail "not ($2): $1"
}

# json_test JSON PYTHON-EXPR: like json_eval, but only sets the exit status.
json_test() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)
' "$2" 2>/dev/null
}

# wait_until PYTHON-EXPR ARGS...: repeats `zr ARGS` for up to 30 s until the expression over its
# reply `v` is true. The cell runs on its own ticks, so the test waits for it, never for a time.
wait_until() {
    cond=$1
    shift
    i=0
    while :; do
        zr "$@"
        [ "$ZORN_RC" -eq 0 ] && json_test "$ZORN_OUT" "$cond" && return 0
        i=$((i + 1))
        [ "$i" -le 300 ] || e2e_fail "timed out waiting for ($cond) from $*: $ZORN_OUT $ZORN_ERR"
        sleep 0.1
    done
}

wait_done() { wait_until "v['result']['value'] == $1" state "$E2E_ID" --path done; }
wait_parked() { wait_until "v['result']['status'] == 'parked'" inspect "$E2E_ID" --brief; }

# session_open NAME ARGS...: starts `zorn ARGS` (a repl) in $work with stdin from a pipe the
# test writes with `say`; stdout and stderr go to $E2E_TMP/NAME.out and .err.
session_open() {
    S_OUT=$E2E_TMP/$1.out
    S_ERR=$E2E_TMP/$1.err
    fifo=$E2E_TMP/$1.in
    shift
    mkfifo "$fifo" || e2e_fail "mkfifo"
    (cd "$work" && exec timeout 120 "$ZORN" "$@" <"$fifo" >"$S_OUT" 2>"$S_ERR") &
    S_PID=$!
    exec 3>"$fifo"
}

say() { printf '%s\n' "$@" >&3; }

# session_close: ends input and waits; the session's exit code in S_RC.
session_close() {
    exec 3>&-
    wait "$S_PID"
    S_RC=$?
}

work=$E2E_TMP/work
mkdir "$work"
cp "$root/examples/job-processor/jobs.zorn" "$work/jobs.zorn"
zr fmt "$work/jobs.zorn" --check
assert_exit 0
e2e_start "$work/jobs.zorn"
pid=$E2E_PID
zr inspect "$E2E_ID" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.status running
ir_hash=$(json_field "$ZORN_OUT" result.ir_hash)

# ---- correct ------------------------------------------------------------------------------------
session_open correct --json repl "$E2E_ID"
say ':call submit {"id": 1, "qty": 3, "unit_cents": 250, "people": 2}'
wait_done 1
say ':call submit {"id": 2, "qty": 3, "unit_cents": 100, "people": 0}'
wait_parked
say ':call submit {"id": 3, "qty": 1, "unit_cents": 90, "people": 3}' \
    ':inspect' \
    'state.slots[state.next].job' \
    ':state slots[1]' \
    ':exec state.next = 9usize;' \
    ':state next' \
    ':exec state.slots[state.next].job.people = 4;'
# Nothing ran while the cell was parked: the third job waits behind the one being corrected.
wait_until "v['result']['value'] == {'job': {'id': 2, 'qty': 3, 'unit_cents': 100, 'people': 4}, 'outcome': 'Pending'}" \
    state "$E2E_ID" --path 'slots[1]'
zr state "$E2E_ID" --path done
assert_field "$ZORN_OUT" result.value 1
say ':resume'
wait_done 3
say ':resume' ':quit' 'state.done'
session_close
[ "$S_RC" -eq 0 ] || e2e_fail "session exited $S_RC: $(cat "$S_ERR")"
[ ! -s "$S_ERR" ] || e2e_fail "JSON session wrote to stderr: $(cat "$S_ERR")"
v=$(cat "$S_OUT")
json_eval "$v" 'v["ok"] and v["command"] == "repl" and v["result"]["lines"] == 12 and v["result"]["failed"] == 2'
json_eval "$v" '[e["input"] for e in v["result"]["entries"]][-1] == ":resume"'
json_eval "$v" '[e["ok"] for e in v["result"]["entries"]] == [True, True, True, True, True, True, False, True, True, True, False]'
# The two accepted jobs, and the job queued while parked.
json_eval "$v" '[e["result"]["value"] for e in v["result"]["entries"] if e["input"].startswith(":call submit")] == [True, True, True]'
# The fault names the failing operation; the pending record is the one that caused it.
json_eval "$v" 'v["result"]["entries"][3]["result"]["status"] == "parked"'
json_eval "$v" '{k: v["result"]["entries"][3]["result"]["last_fault"][k] for k in ("kind", "phase", "trap", "function", "expr")} == {"kind": "trap", "phase": "step", "trap": "TRAP_DIV_ZERO", "function": "share_cents", "expr": "total / j.people"}'
json_eval "$v" 'v["result"]["entries"][4]["result"]["value"] == {"id": 2, "qty": 3, "unit_cents": 100, "people": 0}'
json_eval "$v" 'v["result"]["entries"][5]["result"]["value"] == {"job": {"id": 2, "qty": 3, "unit_cents": 100, "people": 0}, "outcome": "Pending"}'
# A wrong edit is refused by the invariants and restored; the cursor still points at job 2.
json_eval "$v" 'v["result"]["entries"][6]["error"]["code"] == "E_INVARIANT_VIOLATION" and v["result"]["entries"][6]["error"]["details"]["restored"] is True'
json_eval "$v" 'v["result"]["entries"][6]["error"]["details"]["fault"]["invariant"] == "state.next <= state.len"'
json_eval "$v" 'v["result"]["entries"][7]["result"]["value"] == 1'
json_eval "$v" 'v["result"]["entries"][9]["result"]["status"] == "running"'
json_eval "$v" 'v["result"]["entries"][10]["error"]["code"] == "E_NOT_PARKED"'
zr state "$E2E_ID" --path slots --limit 3
assert_exit 0
json_eval "$ZORN_OUT" '[s["outcome"] for s in v["result"]["value"]] == [{"Done": 375}, {"Done": 75}, {"Done": 30}]'
result correct trap='"TRAP_DIV_ZERO"' refused_edit='"E_INVARIANT_VIOLATION"' corrected='{"Done": 75}' \
    queued_while_parked='{"Done": 30}' second_resume='"E_NOT_PARKED"'

# ---- skip ---------------------------------------------------------------------------------------
session_open skip repl "$E2E_ID"
say ':call submit {"id": 4, "qty": -2, "unit_cents": 100, "people": 1}'
wait_parked
say ':inspect' ':call skip 3' ':state next' ':call skip 4' ':resume'
wait_done 3
say ':call submit {"id": 5, "qty": 2, "unit_cents": 30, "people": 1}'
wait_done 4
say ':quit'
session_close
[ "$S_RC" -eq 0 ] || e2e_fail "session exited $S_RC: $(cat "$S_ERR")"
grep -q '^zorn: attached to jobs-'"$pid"' (generation 1, #'"$ir_hash"')' "$S_ERR" || e2e_fail "attach line: $(cat "$S_ERR")"
! grep -q '^error' "$S_ERR" || e2e_fail "unexpected errors: $(cat "$S_ERR")"
grep -Fqx 'status: parked' "$S_OUT" || e2e_fail ":inspect did not show the parked cell: $(cat "$S_OUT")"
fault=$(sed -n 's/^last_fault: //p' "$S_OUT")
json_eval "$fault" '(v["trap"], v["function"], v["expr"], v["phase"]) == ("TRAP_ASSERT", "share_cents", "assert j.qty >= 0", "step")'
# Everything after the inspect output: the refused skip, the cursor, the skip, the resume, the
# submission in the session.
sed -n '/^last_fault: /,$p' "$S_OUT" | sed 1d >"$E2E_TMP/skip.tail"
usize_hash=$(json_field "$(cat "$E2E_TMP/correct.out")" result.entries.7.result.type_hash)
printf 'false\nusize #%s\n3\ntrue\nstatus: running\ntrue\n' "$usize_hash" >"$E2E_TMP/skip.expected"
cmp -s "$E2E_TMP/skip.tail" "$E2E_TMP/skip.expected" || e2e_fail "skip session output:
$(cat "$E2E_TMP/skip.tail")
--- expected
$(cat "$E2E_TMP/skip.expected")"
result skip trap='"TRAP_ASSERT"' stale_skip=false skipped=true resumed='"running"'

# ---- ledger -------------------------------------------------------------------------------------
zr inspect "$E2E_ID" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.status running
assert_field "$ZORN_OUT" result.generation 1
assert_field "$ZORN_OUT" result.ir_hash "$ir_hash"
# Both sessions attached to the process started at the beginning, and it is the only one.
assert_field "$(cat "$E2E_TMP/correct.out")" result.pid "$pid"
kill -0 "$pid" || e2e_fail "process $pid is gone"
zr list
assert_exit 0
json_eval "$ZORN_OUT" '[(p["cell_name"], p["pid"]) for p in v["result"]["processes"]] == [("jobs", '"$pid"')]'
zr state "$E2E_ID"
assert_exit 0
json_eval "$ZORN_OUT" '{k: v["result"]["value"][k] for k in ("len", "next", "done", "skipped", "rejected")} == {"len": 5, "next": 5, "done": 4, "skipped": 1, "rejected": 0}'
json_eval "$ZORN_OUT" '[(s["job"]["id"], s["outcome"]) for s in v["result"]["value"]["slots"][:5]] == [(1, {"Done": 375}), (2, {"Done": 75}), (3, {"Done": 30}), (4, "Skipped"), (5, {"Done": 60})]'
# No slot past the submitted jobs was touched, and the counters agree with the outcomes.
json_eval "$ZORN_OUT" 'all(s == {"job": {"id": 0, "qty": 0, "unit_cents": 0, "people": 0}, "outcome": "Pending"} for s in v["result"]["value"]["slots"][5:])'
json_eval "$ZORN_OUT" 'sum(isinstance(s["outcome"], dict) for s in v["result"]["value"]["slots"]) == v["result"]["value"]["done"]'
zr history "$E2E_ID"
assert_exit 0
json_eval "$ZORN_OUT" '[e["kind"] for e in v["result"]["entries"] if e["kind"] not in ("exec",)] == ["start"]'
json_eval "$ZORN_OUT" 'all(e["gen"] == 1 and e["ir_hash"] == "'"$ir_hash"'" for e in v["result"]["entries"])'
# Each submission and the effective skip appear exactly once.
json_eval "$ZORN_OUT" 'sorted(i for i in range(1, 6) for e in v["result"]["entries"] if "jobs.submit(" in e.get("source", "") and ("id: %du32," % i) in e["source"]) == [1, 2, 3, 4, 5]'
json_eval "$ZORN_OUT" '[e["source"] for e in v["result"]["entries"] if "jobs.skip(" in e.get("source", "")] == ["return jobs.skip(inout state, 3u32);", "return jobs.skip(inout state, 4u32);"]'
# The corrected value was written once; the refused edit left no record.
json_eval "$ZORN_OUT" '[e["source"] for e in v["result"]["entries"] if e["kind"] == "exec" and not e["source"].startswith("return jobs.")] == ["state.slots[state.next].job.people = 4;"]'
json_eval "$ZORN_OUT" 'all(e["status"] == "applied" for e in v["result"]["entries"] if e["kind"] == "exec")'
e2e_stop "$E2E_ID"
result ledger ids='[1, 2, 3, 4, 5]' done=4 skipped=1 generation=1 same_process=true
