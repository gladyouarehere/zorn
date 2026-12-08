#!/bin/sh
# The first Linux 1.0 workload (DESIGN.md §10.6, §10.6.1): a file containing only
# `println("Hello, world!");` runs with `zorn run hello.zorn`. Run from the repository root:
#
#   sh tests/e2e/linux-language/hello.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   hello               text mode in a fresh directory: stdout is exactly "Hello, world!\n", stderr
#                       is empty, exit 0, the host has exited and nothing is left behind
#   json_envelope       --json: stdout is exactly one envelope (ok, run_once, exit_status 0); the
#                       program's line goes to stderr
#   lowering            check/ir/fmt: canonical source, implicit cell `main`, requested caps
#                       ["stdout"], the main-block IR item and the stdout import
#   grant               --grant '' refuses the program (E_CAP_NOT_GRANTED) before it prints
#   malformed           a missing `;` and a misspelled call: exit 1, registered diagnostics with
#                       spans, nothing on stdout in text mode, one envelope in JSON mode, no host
#   trap                output before a failing assert is delivered; E_INIT_FAILED, exit 4
#   run_once_flags      --detach is refused for a run-once program (E_USAGE, exit 2)
#   long_running_cell   an explicit cell keeps its lifecycle: println from step on every tick,
#                       --max-ticks 3 in the foreground, and a detached paused counter is ticked,
#                       inspected and stopped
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

# run_text DIR ARGS...: `zorn ARGS` in DIR without --json, bounded by a timeout; stdout and
# stderr in files, exit code in TEXT_RC, elapsed milliseconds in TEXT_MS.
run_text() {
    dir=$1
    shift
    start=$(python3 -c 'import time; print(time.monotonic_ns())')
    (cd "$dir" && timeout 60 "$ZORN" "$@" >"$E2E_TMP/text.out" 2>"$E2E_TMP/text.err")
    TEXT_RC=$?
    TEXT_MS=$(python3 -c 'import sys, time; print((time.monotonic_ns() - int(sys.argv[1])) // 1000000)' "$start")
}

# exact FILE TEXT: FILE holds exactly the bytes of printf TEXT.
exact() {
    printf "$2" >"$E2E_TMP/expected"
    cmp -s "$1" "$E2E_TMP/expected" || e2e_fail "$1 is $(od -c "$1" | head -5), expected $(od -c "$E2E_TMP/expected" | head -5)"
}

# json_eval JSON PYTHON-EXPR: the expression over `v` (the parsed JSON) must be true.
json_eval() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)
' "$2" || e2e_fail "not ($2): $1"
}

# A fresh directory with nothing but the one-line program.
fresh=$E2E_TMP/fresh
mkdir "$fresh"
printf 'println("Hello, world!");\n' >"$fresh/hello.zorn"

# ---- hello -------------------------------------------------------------------------------------
run_text "$fresh" run hello.zorn
[ "$TEXT_RC" -eq 0 ] || e2e_fail "zorn run hello.zorn exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'Hello, world!\n'
[ ! -s "$E2E_TMP/text.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/text.err")"
[ "$TEXT_MS" -lt 30000 ] || e2e_fail "the program took ${TEXT_MS} ms to terminate"
left=$(ls -A "$fresh")
[ "$left" = hello.zorn ] || e2e_fail "the run left files in the program directory: $left"
e2e_assert_clean
result hello stdout='"Hello, world!\n"' exit=0 stderr_bytes=0 terminated=true

# ---- json_envelope -----------------------------------------------------------------------------
(cd "$fresh" && timeout 60 "$ZORN" --json run hello.zorn >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "--json run exited $rc: $(cat "$E2E_TMP/json.out" "$E2E_TMP/json.err")"
lines=$(wc -l <"$E2E_TMP/json.out")
[ "$lines" -eq 1 ] || e2e_fail "stdout has $lines lines, expected one envelope: $(cat "$E2E_TMP/json.out")"
env=$(cat "$E2E_TMP/json.out")
json_eval "$env" 'v["ok"] is True and v["command"] == "run" and v["diagnostics"] == []'
json_eval "$env" 'v["result"]["run_once"] is True and v["result"]["exit_status"] == 0 and v["result"]["detached"] is False'
json_eval "$env" 'v["result"]["cell_name"] == "main" and v["result"]["state_type"] == "u8"'
pid=$(json_field "$env" result.pid)
! kill -0 "$pid" 2>/dev/null || e2e_fail "host $pid still running after the envelope"
exact "$E2E_TMP/json.err" 'Hello, world!\n'
e2e_assert_clean
result json_envelope envelopes=1 ok=true program_output_on='"stderr"'

# ---- lowering ----------------------------------------------------------------------------------
zr check "$fresh/hello.zorn"
assert_exit 0
json_eval "$ZORN_OUT" 'v["result"]["caps"] == ["stdout"] and v["result"]["cell_name"] == "main"'
zr fmt "$fresh/hello.zorn" --check
assert_exit 0
"$ZORN" ir "$fresh/hello.zorn" >"$E2E_TMP/ir.json" 2>"$E2E_TMP/ir.err" || e2e_fail "ir: $(cat "$E2E_TMP/ir.err")"
json_eval "$(cat "$E2E_TMP/ir.json")" '[i["kind"] for i in v["tree"]["kind"]["program"]][0].keys() == {"main"}'
zr build "$fresh/hello.zorn" -o "$E2E_TMP/hello.zornbundle"
assert_exit 0
manifest=$(cat "$E2E_TMP/hello.zornbundle/manifest.json")
json_eval "$manifest" 'v["caps"] == ["stdout"] and v["cell_name"] == "main" and v["state_type"] == "u8"'
json_eval "$manifest" 'v["imports"] == [{"name": "zorn_stdout_line", "sig": "fn zorn_stdout_line(in str) caps [stdout] -> void", "cap": "stdout"}]'
grep -q '\.step = NULL' "$E2E_TMP/hello.zornbundle/generated.c" || e2e_fail "generated code has a step hook"
# The built bundle runs once as well.
run_text "$fresh" run "$E2E_TMP/hello.zornbundle"
[ "$TEXT_RC" -eq 0 ] || e2e_fail "run bundle exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'Hello, world!\n'
result lowering caps='["stdout"]' cell='"main"' step=null

# ---- grant -------------------------------------------------------------------------------------
run_text "$fresh" run hello.zorn --grant ''
[ "$TEXT_RC" -eq 4 ] || e2e_fail "--grant '' exited $TEXT_RC, expected 4"
[ ! -s "$E2E_TMP/text.out" ] || e2e_fail "a refused program printed: $(cat "$E2E_TMP/text.out")"
grep -q 'E_CAP_NOT_GRANTED' "$E2E_TMP/text.err" || e2e_fail "no E_CAP_NOT_GRANTED: $(cat "$E2E_TMP/text.err")"
zr run "$fresh/hello.zorn" --grant ''
assert_exit 4
assert_field "$ZORN_OUT" error.code E_CAP_NOT_GRANTED
assert_field "$ZORN_OUT" error.details.cap stdout
e2e_assert_clean
result grant code='"E_CAP_NOT_GRANTED"' exit=4 printed=false

# ---- malformed ---------------------------------------------------------------------------------
broken=$E2E_TMP/broken
mkdir "$broken"
printf 'println("Hello, world!")\n' >"$broken/hello.zorn"
run_text "$broken" run hello.zorn
[ "$TEXT_RC" -eq 1 ] || e2e_fail "a malformed program exited $TEXT_RC, expected 1"
[ ! -s "$E2E_TMP/text.out" ] || e2e_fail "a malformed program printed on stdout: $(cat "$E2E_TMP/text.out")"
grep -q 'E_PARSE_TAIL_EXPR' "$E2E_TMP/text.err" || e2e_fail "no parse diagnostic: $(cat "$E2E_TMP/text.err")"
(cd "$broken" && timeout 60 "$ZORN" --json run hello.zorn >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
rc=$?
[ "$rc" -eq 1 ] || e2e_fail "--json malformed run exited $rc"
[ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
env=$(cat "$E2E_TMP/json.out")
json_eval "$env" 'v["ok"] is False and v["command"] == "run"'
json_eval "$env" '[(d["code"], d["span"]["line"], d["span"]["col"]) for d in v["diagnostics"]] == [("E_PARSE_TAIL_EXPR", 1, 1)]'
printf 'prinln("Hello, world!");\n' >"$broken/hello.zorn"
zr run "$broken/hello.zorn"
assert_exit 1
json_eval "$ZORN_OUT" '[(d["code"], d["span"]["line"], d["span"]["col"]) for d in v["diagnostics"]][0] == ("E_UNKNOWN_NAME", 1, 1)'
assert_field "$ZORN_OUT" error.code E_UNKNOWN_NAME
e2e_assert_clean
result malformed parse='"E_PARSE_TAIL_EXPR"' call='"E_UNKNOWN_NAME"' exit=1 envelopes=1

# ---- trap --------------------------------------------------------------------------------------
printf 'println("before");\nassert false;\nprintln("after");\n' >"$broken/trap.zorn"
run_text "$broken" run trap.zorn
[ "$TEXT_RC" -eq 4 ] || e2e_fail "a trapping program exited $TEXT_RC, expected 4: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'before\n'
zr run "$broken/trap.zorn"
assert_exit 4
assert_field "$ZORN_OUT" error.code E_INIT_FAILED
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_ASSERT
assert_field "$ZORN_OUT" error.details.fault.phase init
e2e_assert_clean
result trap code='"E_INIT_FAILED"' fault='"TRAP_ASSERT"' delivered='"before\n"' exit=4

# ---- run_once_flags ----------------------------------------------------------------------------
zr run "$fresh/hello.zorn" --detach
assert_exit 2
assert_field "$ZORN_OUT" error.code E_USAGE
assert_field "$ZORN_OUT" error.details.flag --detach
e2e_assert_clean
result run_once_flags flag='"--detach"' code='"E_USAGE"' exit=2

# ---- long_running_cell -------------------------------------------------------------------------
cat >"$E2E_TMP/ticker.zorn" <<'ZORN'
struct Ticks {
    n: i64,
}

cell ticker {
    state: Ticks;
    caps: [stdout];
}

fn ticker.init() -> Ticks {
    return Ticks { n: 0 };
}

fn ticker.step(inout s: Ticks, dt: f64) caps [stdout] -> void {
    s.n = s.n + 1;
    println("tick");
}
ZORN
run_text "$E2E_TMP" run ticker.zorn --max-ticks 3 --tick-ms 1
[ "$TEXT_RC" -eq 0 ] || e2e_fail "ticker exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
head -n 3 "$E2E_TMP/text.out" >"$E2E_TMP/ticks"
exact "$E2E_TMP/ticks" 'tick\ntick\ntick\n'
tail -n 1 "$E2E_TMP/text.out" | grep -Eq '^ticker-[0-9]+ exited with status 0$' \
    || e2e_fail "no exit summary for the cell: $(cat "$E2E_TMP/text.out")"
grep -q 'running (socket' "$E2E_TMP/text.err" || e2e_fail "no running message for the cell: $(cat "$E2E_TMP/text.err")"
e2e_start "$root/examples/counter/counter.zorn" --paused
zr tick "$E2E_ID" 2
assert_exit 0
assert_field "$ZORN_OUT" result.ticks_run 2
zr inspect "$E2E_ID" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.status paused
e2e_stop "$E2E_ID"
e2e_assert_clean
result long_running_cell ticks=3 counter_ticks=2 stopped=true

echo "PASS hello: 8 cases"
