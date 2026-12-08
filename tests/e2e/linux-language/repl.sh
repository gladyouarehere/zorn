#!/bin/sh
# Linux 1.0 interactive programming (DESIGN.md §10.6, §8.6.1): edit a running program from one
# interactive session. Run from the repository root:
#
#   sh tests/e2e/linux-language/repl.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   session_text    the existing counter runs; `zorn repl counter counter.zorn` reads its lines
#                   from a pipe the test keeps open. It inspects state, evaluates expressions,
#                   steps the cell; the test edits a function in counter.zorn (and adds an entry)
#                   while the session waits, `:apply` commits it against the session base, the
#                   count is retained (not reset by init), `:call` uses the new entry and a tick
#                   uses the new step. An invalid expression shows its diagnostic with excerpt;
#                   the corrected one answers, and `:quit` ends the session with exit 0 while the
#                   process keeps running the edited code
#   stale_base      a session without a program writes the live source with `:source mine.zorn`;
#                   another writer then changes the program. The session's `:apply` of its edit
#                   is E_PATCH_STALE_BASE and changes nothing; `:source mine.zorn` rebases, the
#                   re-made edit commits and the other writer's entry is still there
#   session_json    --json: exactly one envelope whose entries are the per-line envelopes (the
#                   failed eval with its <eval> span, the corrected eval, a call, an unknown
#                   session command), `lines` and `failed`; nothing after `:quit` runs; no stderr
#   attach_refused  a program file that is not the running program refuses to attach
#                   (E_PATCH_STALE_BASE, exit 1); an unknown target is E_TARGET_NOT_FOUND (exit 3)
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

# exact FILE TEXT: FILE holds exactly the bytes of printf TEXT.
exact() {
    printf "$2" >"$E2E_TMP/expected"
    cmp -s "$1" "$E2E_TMP/expected" || e2e_fail "$1 differs:
--- got
$(cat "$1")
--- expected
$(cat "$E2E_TMP/expected")"
}

# wait_for FILE PATTERN: waits up to 30 s until FILE has a line matching PATTERN (grep -E).
wait_for() {
    i=0
    until grep -Eq "$2" "$1" 2>/dev/null; do
        i=$((i + 1))
        [ "$i" -le 300 ] || e2e_fail "timed out waiting for /$2/ in $1: $(cat "$1" 2>/dev/null)"
        sleep 0.1
    done
}

# session_open NAME ARGS...: starts `zorn repl ARGS` in $work with stdin from a pipe the test
# writes with `say`; stdout and stderr go to $E2E_TMP/NAME.out and .err.
session_open() {
    S_OUT=$E2E_TMP/$1.out
    S_ERR=$E2E_TMP/$1.err
    fifo=$E2E_TMP/$1.in
    shift
    mkfifo "$fifo" || e2e_fail "mkfifo"
    (cd "$work" && exec timeout 120 "$ZORN" repl "$@" <"$fifo" >"$S_OUT" 2>"$S_ERR") &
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
cp "$root/examples/counter/counter.zorn" "$work/counter.zorn"
e2e_start "$work/counter.zorn" --paused
zr inspect counter
assert_exit 0
base1=$(json_field "$ZORN_OUT" result.ir_hash)
type_hash=$(json_field "$ZORN_OUT" result.state_type_hash)

# ---- session_text ------------------------------------------------------------------------------
session_open text counter counter.zorn
wait_for "$S_ERR" '^zorn: attached to counter-[0-9]+ \(generation 1, #'"$base1"'\)'
say 'state.count' ':state' 'state.count + 1' '// a comment line is skipped' '' ':tick 2'
# The author edits a function in their editor and adds an entry while the session waits.
python3 - "$work/counter.zorn" <<'PY'
import sys
path = sys.argv[1]
text = open(path).read()
assert "s.count = s.count + s.step_size;" in text
text = text.replace("s.count = s.count + s.step_size;", "s.count = s.count + s.step_size * 10;")
text += """
fn counter.add(inout s: CounterState, n: i64) -> i64 {
    s.count = s.count + n;
    return s.count;
}
"""
open(path, "w").write(text)
PY
say ':apply --probation-ticks 0' 'state.count' ':call add 5' ':tick' 'state.cout' 'state.count' ':quit'
session_close
[ "$S_RC" -eq 0 ] || e2e_fail "session exited $S_RC: $(cat "$S_ERR")"
zr inspect counter
assert_exit 0
assert_field "$ZORN_OUT" result.generation 2
base2=$(json_field "$ZORN_OUT" result.ir_hash)
[ "$base2" != "$base1" ] || e2e_fail "the edit did not change the program"
exact "$S_OUT" "41
CounterState #$type_hash
{
  \"count\": 41,
  \"step_size\": 1
}
42
ticks_run: 2
tick: 2
status: paused
committed generation 2 (from 1): #$base1 → #$base2
43
48
ticks_run: 1
tick: 3
status: paused
58
"
# The only error is the invalid expression, shown with its location and excerpt.
[ "$(grep -c '^error\[' "$S_ERR")" -eq 1 ] || e2e_fail "unexpected errors: $(cat "$S_ERR")"
grep -Fqx 'error[E_UNKNOWN_FIELD]: CounterState has no field cout' "$S_ERR" || e2e_fail "no diagnostic: $(cat "$S_ERR")"
grep -Fqx '  --> <eval>:1:7' "$S_ERR" || e2e_fail "no location: $(cat "$S_ERR")"
grep -Fqx '1 | state.cout' "$S_ERR" || e2e_fail "no excerpt: $(cat "$S_ERR")"
# Leaving the session left the process running the edited code.
zr source counter
assert_exit 0
json_eval "$ZORN_OUT" '"s.count = s.count + s.step_size * 10;" in v["result"]["text"] and "fn counter.add(" in v["result"]["text"]'
zr state counter
json_eval "$ZORN_OUT" 'v["result"]["value"] == {"count": 58, "step_size": 1}'
result session_text retained_count=43 after_call=48 after_tick=58 generation=2 exit=0

# ---- stale_base --------------------------------------------------------------------------------
session_open stale counter
wait_for "$S_ERR" '^zorn: attached to counter-'
say ':source mine.zorn'
wait_for "$S_OUT" '^wrote the running source \(#'"$base2"'\) to mine\.zorn'
cmp -s "$work/mine.zorn" "$work/counter.zorn" || e2e_fail ":source did not write the running program"
# Another writer changes the program after the session read it.
cp "$work/counter.zorn" "$work/other.zorn"
cat >>"$work/other.zorn" <<'ZORN'

fn counter.get(in s: CounterState) -> i64 {
    return s.count;
}
ZORN
zr apply counter "$work/other.zorn" --base "$base2" --probation-ticks 0
assert_exit 0
base3=$(json_field "$ZORN_OUT" result.ir_hash)
sed 's/s.step_size \* 10;/s.step_size * 100;/' "$work/mine.zorn" >"$E2E_TMP/mine.zorn" && cat "$E2E_TMP/mine.zorn" >"$work/mine.zorn"
say ':apply --probation-ticks 0' ':source mine.zorn'
wait_for "$S_OUT" '^wrote the running source \(#'"$base3"'\)'
grep -q 'fn counter.get(' "$work/mine.zorn" || e2e_fail "the rebased file lacks the other writer's entry"
sed 's/s.step_size \* 10;/s.step_size * 100;/' "$work/mine.zorn" >"$E2E_TMP/mine.zorn" && cat "$E2E_TMP/mine.zorn" >"$work/mine.zorn"
say ':apply --probation-ticks 0' ':call get' ':quit'
session_close
[ "$S_RC" -eq 0 ] || e2e_fail "session exited $S_RC: $(cat "$S_ERR")"
[ "$(grep -c '^error\[' "$S_ERR")" -eq 1 ] || e2e_fail "unexpected errors: $(cat "$S_ERR")"
grep -q '^error\[E_PATCH_STALE_BASE\]' "$S_ERR" || e2e_fail "no stale-base refusal: $(cat "$S_ERR")"
[ "$(grep -c '^committed generation' "$S_OUT")" -eq 1 ] || e2e_fail "commits: $(cat "$S_OUT")"
grep -q '^committed generation 4 (from 3): #'"$base3"' → ' "$S_OUT" || e2e_fail "commit: $(cat "$S_OUT")"
[ "$(tail -n 1 "$S_OUT")" = 58 ] || e2e_fail ":call get after the rebased edit: $(cat "$S_OUT")"
zr source counter
json_eval "$ZORN_OUT" '"s.step_size * 100;" in v["result"]["text"] and "fn counter.get(" in v["result"]["text"]'
result stale_base refused='"E_PATCH_STALE_BASE"' rebased=true other_writer_kept=true

# ---- session_json ------------------------------------------------------------------------------
(cd "$work" && printf '%s\n' 'state.cout' 'state.count' ':call add 1' ':bogus' ':quit' 'state.count' |
    timeout 60 "$ZORN" --json repl counter >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "--json session exited $rc: $(cat "$E2E_TMP/json.out" "$E2E_TMP/json.err")"
[ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
[ ! -s "$E2E_TMP/json.err" ] || e2e_fail "JSON mode wrote to stderr: $(cat "$E2E_TMP/json.err")"
ENV=$(cat "$E2E_TMP/json.out")
json_eval "$ENV" 'v["ok"] is True and v["command"] == "repl" and v["diagnostics"] == []'
json_eval "$ENV" 'v["result"]["lines"] == 5 and v["result"]["failed"] == 2 and v["result"]["cell_name"] == "counter"'
json_eval "$ENV" '[(e["line"], e["input"], e["command"], e["ok"]) for e in v["result"]["entries"]] == [(1, "state.cout", "eval", False), (2, "state.count", "eval", True), (3, ":call add 1", "call", True), (4, ":bogus", "repl", False)]'
json_eval "$ENV" 'v["result"]["entries"][0]["error"]["code"] == "E_UNKNOWN_FIELD"'
json_eval "$ENV" '[(d["code"], d["span"]["file"], d["span"]["line"], d["span"]["col"]) for d in v["result"]["entries"][0]["diagnostics"]] == [("E_UNKNOWN_FIELD", "<eval>", 1, 7)]'
json_eval "$ENV" 'v["result"]["entries"][1]["result"]["value"] == 58 and v["result"]["entries"][1]["result"]["type"] == "i64"'
json_eval "$ENV" 'v["result"]["entries"][2]["result"]["value"] == 59'
json_eval "$ENV" 'v["result"]["entries"][3]["error"]["code"] == "E_USAGE"'
zr state counter --path count
json_eval "$ZORN_OUT" 'v["result"]["value"] == 59'
result session_json envelopes=1 lines=5 failed=2 after_quit_ran=false

# ---- attach_refused ----------------------------------------------------------------------------
zr repl counter "$root/examples/counter/counter.zorn"
[ "$ZORN_RC" -eq 1 ] || e2e_fail "a stale program attached (exit $ZORN_RC): $ZORN_OUT"
json_eval "$ZORN_OUT" 'v["ok"] is False and v["command"] == "repl" and v["error"]["code"] == "E_PATCH_STALE_BASE"'
json_eval "$ZORN_OUT" 'v["error"]["details"]["expected"] != v["error"]["details"]["actual"] and v["error"]["details"]["program"].endswith("counter.zorn")'
zr repl no-such-cell </dev/null
assert_exit 3
assert_field "$ZORN_OUT" error.code E_TARGET_NOT_FOUND
e2e_stop counter
e2e_assert_clean
result attach_refused stale='"E_PATCH_STALE_BASE"' unknown='"E_TARGET_NOT_FOUND"'

echo "PASS repl: 4 cases"
