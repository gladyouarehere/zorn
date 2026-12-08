#!/bin/sh
# Command-line arguments and the exit status of a run-once program (DESIGN.md §10.6, §10.6.5):
# a .zorn tool reads its arguments with arg_count() and arg(i) and ends with exit(code). Run from
# the repository root:
#
#   sh tests/e2e/linux-language/args.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   whitespace_and_empty  `run tool.zorn -- "two words" ""`: the tool compares both arguments byte
#                         for byte, prints its verdict and exits 0; a changed argument changes the
#                         status the tool chose (11, 12, 13) and the CLI exits with it
#   json_status           --json: one envelope with ok true and result.exit_status equal to the
#                         CLI's own exit status (0, 1, 4, 255); program output on stderr
#   failures              a compile error (exit 1) and a trap (exit 4) are ok false with
#                         E_UNKNOWN_NAME / E_INIT_FAILED, distinct from a program that chose 1 or 4
#   statuses              falling off the end and `return;` exit 0; exit inside a loop that owns a
#                         buffer ends the program at once with its code
#   raw_arguments         arguments after `--` that look like flags, and bytes that are not UTF-8,
#                         reach the program unchanged; without `--` plain positionals do too
#   out_of_range          arg(arg_count()) traps TRAP_INDEX_OOB at its source site: E_INIT_FAILED
#   grant                 --grant '' and --grant stdout refuse a program that reads arguments
#                         (E_CAP_NOT_GRANTED for args) before it prints
#   lowering              check/build: caps ["args", "stdout"], the three zorn_arg_* imports, the u8
#                         exit-status state; E_EXIT_OUTSIDE_MAIN for exit in a function
#   cell_cli              an explicit cell keeps its lifecycle and reads the arguments of its
#                         launch: `run cell.zorn --paused --detach -- a b` stores 2, tick, stop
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

# run_text ARGS...: `zorn ARGS` in the tool directory without --json, bounded by a timeout;
# stdout and stderr in files, exit code in TEXT_RC.
run_text() {
    (cd "$tools" && timeout 60 "$ZORN" "$@" >"$E2E_TMP/text.out" 2>"$E2E_TMP/text.err")
    TEXT_RC=$?
}

# run_json ARGS...: `zorn --json ARGS` in the tool directory; the envelope in JSON_OUT, the
# program's output (stderr) in a file, the exit code in JSON_RC. stdout must be one line.
run_json() {
    (cd "$tools" && timeout 60 "$ZORN" --json "$@" >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
    JSON_RC=$?
    [ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
    JSON_OUT=$(cat "$E2E_TMP/json.out")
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

tools=$E2E_TMP/tools
mkdir "$tools"

# tool.zorn: exactly two arguments, "two words" and the empty argument. It decides in zorn and
# reports its verdict as output and as its exit status.
cat >"$tools/tool.zorn" <<'ZORN'
fn same(in a: Bytes, want: [u8; 9]) -> bool {
    if bytes_len(in a) != 9 {
        return false;
    }
    for i in 0usize..9usize {
        if bytes_get(in a, i) != want[i] {
            return false;
        }
    }
    return true;
}

if arg_count() != 2 {
    println("usage: tool \"two words\" \"\"");
    exit(11);
}
let first = arg(0);
let second = arg(1);
if !same(in first, [116, 119, 111, 32, 119, 111, 114, 100, 115]) {
    println("first argument differs");
    exit(12);
}
if bytes_len(in second) != 0 {
    println("second argument is not empty");
    exit(13);
}
println("two words");
println("<empty>");
ZORN

# status.zorn: exits with the decimal status given as its only argument (0..255).
cat >"$tools/status.zorn" <<'ZORN'
let text = arg(0);
let mut code: u8 = 0;
for i in 0usize..bytes_len(in text) {
    code = code * 10 + (bytes_get(in text, i) - 48);
}
println("chosen");
exit(code);
ZORN

# ---- whitespace_and_empty ----------------------------------------------------------------------
run_text run tool.zorn -- "two words" ""
[ "$TEXT_RC" -eq 0 ] || e2e_fail "tool exited $TEXT_RC: $(cat "$E2E_TMP/text.out" "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'two words\n<empty>\n'
[ ! -s "$E2E_TMP/text.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/text.err")"
run_text run tool.zorn -- "two words"
[ "$TEXT_RC" -eq 11 ] || e2e_fail "one argument: exit $TEXT_RC, expected 11"
run_text run tool.zorn -- "two  words" ""
[ "$TEXT_RC" -eq 12 ] || e2e_fail "two spaces: exit $TEXT_RC, expected 12"
exact "$E2E_TMP/text.out" 'first argument differs\n'
run_text run tool.zorn -- "two words" " "
[ "$TEXT_RC" -eq 13 ] || e2e_fail "a blank instead of empty argument: exit $TEXT_RC, expected 13"
e2e_assert_clean
result whitespace_and_empty exit=0 one_argument=11 changed_space=12 blank_not_empty=13

# ---- json_status -------------------------------------------------------------------------------
for code in 0 1 4 255; do
    run_json run status.zorn -- "$code"
    [ "$JSON_RC" -eq "$code" ] || e2e_fail "--json status $code: CLI exited $JSON_RC: $JSON_OUT"
    json_eval "$JSON_OUT" "v['ok'] is True and v['result']['run_once'] is True and v['result']['exit_status'] == $code"
    exact "$E2E_TMP/json.err" 'chosen\n'
    run_text run status.zorn -- "$code"
    [ "$TEXT_RC" -eq "$code" ] || e2e_fail "status $code: CLI exited $TEXT_RC"
    exact "$E2E_TMP/text.out" 'chosen\n'
done
e2e_assert_clean
result json_status statuses='[0, 1, 4, 255]' ok=true cli_exit_equals_status=true

# ---- failures ----------------------------------------------------------------------------------
printf 'let n = arg_cuont();\nexit(1);\n' >"$tools/broken.zorn"
run_json run broken.zorn
[ "$JSON_RC" -eq 1 ] || e2e_fail "compile error: CLI exited $JSON_RC"
json_eval "$JSON_OUT" 'v["ok"] is False and v["error"]["code"] == "E_UNKNOWN_NAME" and "result" not in v'
printf 'println("before");\nlet a = arg(0);\nassert bytes_len(in a) == 0;\nexit(1);\n' >"$tools/trap.zorn"
run_json run trap.zorn -- x
[ "$JSON_RC" -eq 4 ] || e2e_fail "trap: CLI exited $JSON_RC"
json_eval "$JSON_OUT" 'v["ok"] is False and v["error"]["code"] == "E_INIT_FAILED"'
json_eval "$JSON_OUT" 'v["error"]["details"]["fault"]["trap"] == "TRAP_ASSERT"'
# The host's structured error follows the delivered output on stderr.
head -n 1 "$E2E_TMP/json.err" >"$E2E_TMP/first"
exact "$E2E_TMP/first" 'before\n'
e2e_assert_clean
result failures compile='"E_UNKNOWN_NAME"' compile_exit=1 trap='"E_INIT_FAILED"' trap_exit=4 ok=false

# ---- statuses ----------------------------------------------------------------------------------
printf 'println("done");\n' >"$tools/end.zorn"
run_text run end.zorn
[ "$TEXT_RC" -eq 0 ] || e2e_fail "falling off the end exited $TEXT_RC"
printf 'if arg_count() == 0 {\n    return;\n}\nexit(9);\n' >"$tools/ret.zorn"
run_text run ret.zorn
[ "$TEXT_RC" -eq 0 ] || e2e_fail "return; exited $TEXT_RC"
run_text run ret.zorn -- x
[ "$TEXT_RC" -eq 9 ] || e2e_fail "exit(9) after return check exited $TEXT_RC"
cat >"$tools/loop.zorn" <<'ZORN'
let mut kept = bytes_new();
let mut i: usize = 0;
while true {
    let a = arg(i);
    bytes_push(inout kept, 1);
    if bytes_len(in a) == 0 {
        println("empty argument");
        exit(cast<u8>(i) + 20);
    }
    i = i + 1;
}
ZORN
run_text run loop.zorn -- a b "" c
[ "$TEXT_RC" -eq 22 ] || e2e_fail "exit in a loop exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'empty argument\n'
e2e_assert_clean
result statuses end=0 return=0 exit_in_loop=22

# ---- raw_arguments -----------------------------------------------------------------------------
cat >"$tools/raw.zorn" <<'ZORN'
// -x, --json, then one byte 0xff and one byte 0x01: exit 0 when all match, else 30 + index.
let a = arg(0);
if bytes_len(in a) != 2 || bytes_get(in a, 0) != 45 || bytes_get(in a, 1) != 120 {
    exit(30);
}
let b = arg(1);
if bytes_len(in b) != 6 || bytes_get(in b, 0) != 45 || bytes_get(in b, 2) != 106 {
    exit(31);
}
let c = arg(2);
if bytes_len(in c) != 2 || bytes_get(in c, 0) != 255 || bytes_get(in c, 1) != 1 {
    exit(32);
}
exit(cast<u8>(arg_count()));
ZORN
run_text run raw.zorn -- -x --json "$(printf '\377\001')"
[ "$TEXT_RC" -eq 3 ] || e2e_fail "raw arguments exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
run_json run raw.zorn -- -x --json "$(printf '\377\001')" extra
[ "$JSON_RC" -eq 4 ] || e2e_fail "--json raw arguments exited $JSON_RC: $JSON_OUT"
json_eval "$JSON_OUT" 'v["ok"] is True and v["result"]["exit_status"] == 4'
run_text run status.zorn 7
[ "$TEXT_RC" -eq 7 ] || e2e_fail "a plain positional argument exited $TEXT_RC"
e2e_assert_clean
result raw_arguments dash_flags=true non_utf8=true positional=true

# ---- out_of_range ------------------------------------------------------------------------------
printf 'println("before");\nlet a = arg(arg_count());\nexit(1);\n' >"$tools/oob.zorn"
run_json run oob.zorn -- one
[ "$JSON_RC" -eq 4 ] || e2e_fail "arg past the last: CLI exited $JSON_RC: $JSON_OUT"
json_eval "$JSON_OUT" 'v["ok"] is False and v["error"]["code"] == "E_INIT_FAILED"'
json_eval "$JSON_OUT" 'v["error"]["details"]["fault"]["trap"] == "TRAP_INDEX_OOB"'
json_eval "$JSON_OUT" 'v["error"]["details"]["fault"]["line"] == 2 and v["error"]["details"]["fault"]["expr"] == "arg(arg_count())"'
head -n 1 "$E2E_TMP/json.err" >"$E2E_TMP/first"
exact "$E2E_TMP/first" 'before\n'
e2e_assert_clean
result out_of_range code='"E_INIT_FAILED"' trap='"TRAP_INDEX_OOB"' line=2

# ---- grant -------------------------------------------------------------------------------------
for grant in '' stdout; do
    run_json run tool.zorn --grant "$grant" -- "two words" ""
    [ "$JSON_RC" -eq 4 ] || e2e_fail "--grant '$grant': CLI exited $JSON_RC"
    json_eval "$JSON_OUT" 'v["ok"] is False and v["error"]["code"] == "E_CAP_NOT_GRANTED" and v["error"]["details"]["cap"] == "args"'
    ! grep -q -e 'two words' -e '<empty>' -e usage "$E2E_TMP/json.err" || e2e_fail "a refused program printed: $(cat "$E2E_TMP/json.err")"
done
run_text run tool.zorn --grant args,stdout -- "two words" ""
[ "$TEXT_RC" -eq 0 ] || e2e_fail "--grant args,stdout exited $TEXT_RC"
e2e_assert_clean
result grant code='"E_CAP_NOT_GRANTED"' cap='"args"' exit=4

# ---- lowering ----------------------------------------------------------------------------------
zr check "$tools/tool.zorn"
assert_exit 0
json_eval "$ZORN_OUT" 'v["result"]["caps"] == ["args", "stdout"] and v["result"]["cell_name"] == "main"'
zr fmt "$tools/tool.zorn" --check
assert_exit 0
zr build "$tools/tool.zorn" -o "$E2E_TMP/tool.zornbundle"
assert_exit 0
manifest=$(cat "$E2E_TMP/tool.zornbundle/manifest.json")
json_eval "$manifest" 'v["state_type"] == "u8" and v["caps"] == ["args", "stdout"]'
json_eval "$manifest" '[i["name"] for i in v["imports"]] == ["zorn_arg_byte", "zorn_arg_count", "zorn_arg_len", "zorn_stdout_line"]'
json_eval "$manifest" 'all(i["cap"] == "args" for i in v["imports"] if i["name"].startswith("zorn_arg"))'
run_text run "$E2E_TMP/tool.zornbundle" -- "two words" ""
[ "$TEXT_RC" -eq 0 ] || e2e_fail "the built bundle exited $TEXT_RC"
printf 'fn fail() -> void {\n    exit(3);\n}\n\nfail();\n' >"$tools/outside.zorn"
zr check "$tools/outside.zorn"
assert_exit 1
json_eval "$ZORN_OUT" '[(d["code"], d["span"]["line"], d["span"]["col"]) for d in v["diagnostics"]] == [("E_EXIT_OUTSIDE_MAIN", 2, 5)]'
zr explain E_EXIT_OUTSIDE_MAIN
assert_exit 0
e2e_assert_clean
result lowering caps='["args", "stdout"]' state='"u8"' imports=4 outside='"E_EXIT_OUTSIDE_MAIN"'

# ---- cell_cli ----------------------------------------------------------------------------------
cat >"$tools/argcell.zorn" <<'ZORN'
struct Seen {
    args: usize,
    ticks: i64,
}

cell argcell {
    state: Seen;
    caps: [args];
}

fn argcell.init() caps [args] -> Seen {
    return Seen { args: arg_count(), ticks: 0 };
}

fn argcell.step(inout s: Seen, _dt: f64) -> void {
    s.ticks = s.ticks + 1;
}
ZORN
# e2e_start appends --detach, which after `--` would be a program argument.
zr run "$tools/argcell.zorn" --paused --detach -- a b
assert_exit 0
E2E_ID=$(json_field "$ZORN_OUT" result.id)
zr tick "$E2E_ID" 2
assert_exit 0
zr state "$E2E_ID"
assert_exit 0
json_eval "$ZORN_OUT" 'v["result"]["value"] == {"args": 2, "ticks": 2}'
e2e_stop "$E2E_ID"
e2e_start "$root/examples/counter/counter.zorn" --paused
zr tick "$E2E_ID" 1
assert_exit 0
e2e_stop "$E2E_ID"
e2e_assert_clean
result cell_cli args=2 ticks=2 stopped=true

echo "PASS args: 9 cases"
