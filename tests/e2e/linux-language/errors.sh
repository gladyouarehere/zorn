#!/bin/sh
# Linux 1.0 interactive programming (DESIGN.md §10.6): locate and correct a source error from the
# terminal. Run from the repository root:
#
#   sh tests/e2e/linux-language/errors.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   call_text         a misspelled call in the one-line program: exit 1, nothing on stdout, and stderr
#                     is exactly the path, line and column, the source line with carets under the
#                     callee, the cause and the error count (no follow-on diagnostic)
#   call_json         --json: one envelope; the registered E_UNKNOWN_NAME with its span and details,
#                     the same diagnostics as `check`; the program's own output channel stays empty
#   argument          a wrong argument type: E_TYPE_MISMATCH under the argument, text and JSON
#   call_corrected    the corrected file runs and prints exactly its line
#   member_text       a multi-file project run from its parent directory: an unknown field in one
#                     member and a missing marker in another are reported at the member's path
#                     (manifest directory + member spelling), with excerpt, cause and the fix
#   member_json       the spans name the member file and its own byte offsets and positions; the
#                     machine-applicable fix is present; `check` and `build` report the same list
#   member_corrected  the field is corrected by hand and the JSON fix is applied by its byte span;
#                     the project checks cleanly and runs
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

# run_text DIR ARGS...: `zorn ARGS` in DIR without --json; stdout and stderr in files, exit
# code in TEXT_RC.
run_text() {
    dir=$1
    shift
    (cd "$dir" && timeout 60 "$ZORN" "$@" >"$E2E_TMP/text.out" 2>"$E2E_TMP/text.err")
    TEXT_RC=$?
}

# run_json DIR ARGS...: `zorn --json ARGS` in DIR; the single envelope in ENV, exit code in
# JSON_RC. Fails unless stdout is exactly one line.
run_json() {
    dir=$1
    shift
    (cd "$dir" && timeout 60 "$ZORN" --json "$@" >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
    JSON_RC=$?
    [ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
    ENV=$(cat "$E2E_TMP/json.out")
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

# json_eval JSON PYTHON-EXPR: the expression over `v` (the parsed JSON) must be true.
json_eval() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)
' "$2" || e2e_fail "not ($2): $1"
}

# spans JSON: the (code, file, line, col, end_line, end_col) of every diagnostic, one per line.
spans() {
    printf '%s' "$1" | python3 -c '
import json, sys
for d in json.load(sys.stdin)["diagnostics"]:
    s = d["span"]
    print(d["code"], s["file"], s["line"], s["col"], s["end_line"], s["end_col"])
'
}

one=$E2E_TMP/one
mkdir "$one"

# ---- call_text ---------------------------------------------------------------------------------
printf 'printn("Hello, world!");\n' >"$one/hello.zorn"
run_text "$one" run hello.zorn
[ "$TEXT_RC" -eq 1 ] || e2e_fail "a broken call exited $TEXT_RC, expected 1: $(cat "$E2E_TMP/text.err")"
[ ! -s "$E2E_TMP/text.out" ] || e2e_fail "a broken program printed on stdout: $(cat "$E2E_TMP/text.out")"
exact "$E2E_TMP/text.err" 'error[E_UNKNOWN_NAME]: Unknown function printn
  --> hello.zorn:1:1
  |
1 | printn("Hello, world!");
  | ^^^^^^
error: 1 error reported
'
e2e_assert_clean
result call_text code='"E_UNKNOWN_NAME"' at='"hello.zorn:1:1"' exit=1 diagnostics=1

# ---- call_json ---------------------------------------------------------------------------------
run_json "$one" run hello.zorn
[ "$JSON_RC" -eq 1 ] || e2e_fail "--json broken call exited $JSON_RC"
[ ! -s "$E2E_TMP/json.err" ] || e2e_fail "a refused program wrote to stderr: $(cat "$E2E_TMP/json.err")"
json_eval "$ENV" 'v["ok"] is False and v["command"] == "run" and v["error"]["code"] == "E_UNKNOWN_NAME"'
[ "$(spans "$ENV")" = 'E_UNKNOWN_NAME hello.zorn 1 1 1 7' ] || e2e_fail "spans: $(spans "$ENV")"
json_eval "$ENV" 'v["diagnostics"][0]["details"] == {"name": "printn"} and v["diagnostics"][0]["severity"] == "error"'
json_eval "$ENV" '(v["diagnostics"][0]["span"]["start"], v["diagnostics"][0]["span"]["end"]) == (0, 6)'
run_diags=$(printf '%s' "$ENV" | python3 -c 'import json, sys; print(json.dumps(json.load(sys.stdin)["diagnostics"]))')
run_json "$one" check hello.zorn
[ "$JSON_RC" -eq 1 ] || e2e_fail "check exited $JSON_RC"
json_eval "$ENV" "v['diagnostics'] == $run_diags"
e2e_assert_clean
result call_json code='"E_UNKNOWN_NAME"' span='[1, 1, 1, 7]' envelopes=1 same_as_check=true

# ---- argument ----------------------------------------------------------------------------------
printf 'println(42);\n' >"$one/hello.zorn"
run_text "$one" run hello.zorn
[ "$TEXT_RC" -eq 1 ] || e2e_fail "a wrong argument exited $TEXT_RC, expected 1"
[ ! -s "$E2E_TMP/text.out" ] || e2e_fail "a broken program printed on stdout: $(cat "$E2E_TMP/text.out")"
exact "$E2E_TMP/text.err" 'error[E_TYPE_MISMATCH]: Expected str, found i64
  --> hello.zorn:1:9
  |
1 | println(42);
  |         ^^
error: 1 error reported
'
run_json "$one" run hello.zorn
[ "$(spans "$ENV")" = 'E_TYPE_MISMATCH hello.zorn 1 9 1 11' ] || e2e_fail "spans: $(spans "$ENV")"
json_eval "$ENV" 'v["diagnostics"][0]["details"] == {"expected": "str", "found": "i64"}'
printf 'println("Hello,", "world!");\n' >"$one/hello.zorn"
run_json "$one" run hello.zorn
[ "$(spans "$ENV")" = 'E_ARG_COUNT hello.zorn 1 1 1 28' ] || e2e_fail "argument count spans: $(spans "$ENV")"
json_eval "$ENV" 'v["diagnostics"][0]["message"] == "println takes 1 argument, found 2"'
e2e_assert_clean
result argument code='"E_TYPE_MISMATCH"' at='"hello.zorn:1:9"' count='"E_ARG_COUNT"'

# ---- call_corrected ----------------------------------------------------------------------------
printf 'println("Hello, world!");\n' >"$one/hello.zorn"
run_text "$one" run hello.zorn
[ "$TEXT_RC" -eq 0 ] || e2e_fail "the corrected program exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'Hello, world!\n'
[ ! -s "$E2E_TMP/text.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/text.err")"
e2e_assert_clean
result call_corrected stdout='"Hello, world!\n"' exit=0

# ---- member_text -------------------------------------------------------------------------------
# A three-member project, run from the directory above the manifest.
work=$E2E_TMP/work
mkdir -p "$work/app/lib"
cat >"$work/app/types.zorn" <<'ZORN'
struct Greeting {
    count: i64,
}
ZORN
cat >"$work/app/lib/greet.zorn" <<'ZORN'
// Greets when there is someone to greet.
fn greet(in g: Greeting) caps [stdout] -> void {
    if g.cout > 0 {
        println("Hello from a library");
    }
    return;
}
ZORN
cat >"$work/app/main.zorn" <<'ZORN'
let g = Greeting { count: 2 };
greet(g);
println("done");
ZORN
printf '{"format":"zorn.project/v1","sources":["types.zorn","lib/greet.zorn","main.zorn"]}\n' >"$work/app/app.zornproj"
run_text "$work" run app/app.zornproj
[ "$TEXT_RC" -eq 1 ] || e2e_fail "a broken project exited $TEXT_RC, expected 1: $(cat "$E2E_TMP/text.err")"
[ ! -s "$E2E_TMP/text.out" ] || e2e_fail "a broken project printed on stdout: $(cat "$E2E_TMP/text.out")"
exact "$E2E_TMP/text.err" 'error[E_UNKNOWN_FIELD]: Greeting has no field cout
  --> app/lib/greet.zorn:3:10
  |
3 |     if g.cout > 0 {
  |          ^^^^
  = doc: zorn doc struct
error[E_ARG_MODE_MISMATCH]: Argument 1 of greet is passed by-value, but the parameter is in
  --> app/main.zorn:2:7
  |
2 | greet(g);
  |       ^
  = fix: Insert the in marker (replace 2:7 with `in `)
  = doc: zorn doc inout
error: 2 errors reported
'
e2e_assert_clean
result member_text codes='["E_UNKNOWN_FIELD", "E_ARG_MODE_MISMATCH"]' files='["app/lib/greet.zorn", "app/main.zorn"]' exit=1

# ---- member_json -------------------------------------------------------------------------------
run_json "$work" run app/app.zornproj
[ "$JSON_RC" -eq 1 ] || e2e_fail "--json broken project exited $JSON_RC"
expected_spans='E_UNKNOWN_FIELD app/lib/greet.zorn 3 10 3 14
E_ARG_MODE_MISMATCH app/main.zorn 2 7 2 8'
[ "$(spans "$ENV")" = "$expected_spans" ] || e2e_fail "spans: $(spans "$ENV")"
json_eval "$ENV" 'v["error"]["code"] == "E_UNKNOWN_FIELD" and v["error"]["details"] == {"errors": 2}'
json_eval "$ENV" 'v["diagnostics"][0]["details"] == {"type": "Greeting", "field": "cout", "fields": ["count"]}'
json_eval "$ENV" '[(f["replacement"], f["span"]["file"], f["span"]["line"], f["span"]["col"]) for f in v["diagnostics"][1]["fixes"]] == [("in ", "app/main.zorn", 2, 7)]'
# Byte offsets are the member's own: they select the reported text in that file.
printf '%s' "$ENV" | python3 -c '
import json, os, sys
for d in json.load(sys.stdin)["diagnostics"]:
    s = d["span"]
    text = open(os.path.join(sys.argv[1], s["file"]), "rb").read()[s["start"]:s["end"]].decode()
    want = {"E_UNKNOWN_FIELD": "cout", "E_ARG_MODE_MISMATCH": "g"}[d["code"]]
    assert text == want, (d["code"], text)
' "$work" || e2e_fail "spans do not select the member text: $ENV"
printf '%s' "$ENV" >"$E2E_TMP/member.json"
run_diags=$(python3 -c 'import json, sys; print(json.dumps(json.load(open(sys.argv[1]))["diagnostics"]))' "$E2E_TMP/member.json")
for cmd in check build; do
    run_json "$work" "$cmd" app/app.zornproj
    [ "$JSON_RC" -eq 1 ] || e2e_fail "$cmd exited $JSON_RC"
    json_eval "$ENV" "v['diagnostics'] == $run_diags"
done
[ ! -e "$work/app/app.zornbundle" ] || e2e_fail "a failed build wrote a bundle"
e2e_assert_clean
result member_json spans_select_member_text=true fix='"in "' same_as='["check", "build"]'

# ---- member_corrected --------------------------------------------------------------------------
sed 's/g\.cout/g.count/' "$work/app/lib/greet.zorn" >"$E2E_TMP/greet.zorn" && cat "$E2E_TMP/greet.zorn" >"$work/app/lib/greet.zorn"
# Apply the reported fix exactly as an agent would: by file and byte span.
python3 -c '
import json, os, sys
env = json.load(open(sys.argv[1]))
fix = env["diagnostics"][1]["fixes"][0]
path = os.path.join(sys.argv[2], fix["span"]["file"])
data = open(path, "rb").read()
s = fix["span"]
open(path, "wb").write(data[:s["start"]] + fix["replacement"].encode() + data[s["end"]:])
' "$E2E_TMP/member.json" "$work" || e2e_fail "cannot apply the fix"
grep -qx 'greet(in g);' "$work/app/main.zorn" || e2e_fail "the fix produced: $(cat "$work/app/main.zorn")"
zr check "$work/app/app.zornproj"
assert_exit 0
json_eval "$ZORN_OUT" 'v["diagnostics"] == [] and v["result"]["caps"] == ["stdout"]'
run_text "$work" run app/app.zornproj
[ "$TEXT_RC" -eq 0 ] || e2e_fail "the corrected project exited $TEXT_RC: $(cat "$E2E_TMP/text.err")"
exact "$E2E_TMP/text.out" 'Hello from a library\ndone\n'
[ ! -s "$E2E_TMP/text.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/text.err")"
e2e_assert_clean
result member_corrected stdout='"Hello from a library\ndone\n"' exit=0

echo "PASS errors: 7 cases"
