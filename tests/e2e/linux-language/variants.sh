#!/bin/sh
# Data-carrying enum variants (DESIGN.md §10.6.3, A63): a parser returns a number or the position of
# its first error, a job queue owns an arena payload, and both live in a running cell. Run from the
# repository root:
#
#   sh tests/e2e/linux-language/variants.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   rejects        `check` refuses a missing arm, a payload on a unit variant, a missing payload, a
#                  pattern without its binder, a payload of the wrong type, an owned payload bound from
#                  a place and a use after a consuming match, each with its registered code and position
#   run_once       a main block parses two inputs and prints which variant each produced
#   ir_roundtrip   `fmt --check`, `ir` and the canonical source of the running generation reproduce the
#                  program's ir_hash; the manifest records the payload-enum layout
#   inspect        the live state shows {"Ok": n}, {"Err": {...}} and the owned arena payload; `state
#                  --path` descends into the active variant and refuses an inactive one; `eval` returns a
#                  payload variant; `exec` changes the input; `call` passes a payload variant argument
#   migration      a patch that adds a variant without updating an inherited match is rejected with the
#                  function named; the complete patch adds a field to the active payload's struct, and
#                  the stored variant, the owned arena payload and the counters survive the migration
#   underivable    removing a variant without a `migrate` is rejected and the state is unchanged
#   checkpoint     a stored cell with an active payload and an arena payload is checkpointed, stopped and
#                  restored with an identical state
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

# expect_diag FILE CODE LINE COL: `check FILE` fails (exit 1) and its first error is CODE at LINE:COL
# (the fragments declare no cell, so E_CELL_COUNT is ignored).
expect_diag() {
    zr check "$1"
    assert_exit 1
    json_eval "$ZORN_OUT" "[(d['code'], d['span']['line'], d['span']['col']) for d in v['diagnostics'] if d['severity'] == 'error' and d['code'] != 'E_CELL_COUNT'][0] == ('$2', $3, $4)"
}

state_value() {
    zr state "$E2E_ID" "$@"
    assert_exit 0
    json_field "$ZORN_OUT" result.value
}

# ---- program ------------------------------------------------------------------------------------
prog=$E2E_TMP/parser.zorn
cat >"$prog" <<'ZORN'
struct ParseError {
    at: usize,
}

enum ParseResult {
    Ok(i64),
    Err(ParseError),
}

enum Jobs {
    Idle,
    Queue(Arena<u32>),
}

struct Parser {
    input: [u8; 4],
    last: ParseResult,
    parsed: u32,
    jobs: Jobs,
}

cell parser {
    state: Parser;
    caps: [];
}

fn parse(in input: [u8; 4]) -> ParseResult {
    let mut value: i64 = 0;
    for i in 0usize..4usize {
        let c = input[i];
        if c < 48u8 || c > 57u8 {
            return ParseResult::Err(ParseError { at: i });
        }
        value = value * 10 + cast<i64>(c - 48u8);
    }
    return ParseResult::Ok(value);
}

fn value_or(r: ParseResult, fallback: i64) -> i64 {
    match r {
        ParseResult::Ok(n) => {
            return n;
        },
        ParseResult::Err(_) => {
            return fallback;
        },
    }
}

fn parser.init() -> Parser {
    return Parser {
        input: [52u8, 50u8, 48u8, 55u8],
        last: ParseResult::Err(ParseError { at: 0usize }),
        parsed: 0u32,
        jobs: Jobs::Idle,
    };
}

fn parser.step(inout s: Parser, dt: f64) -> void {
    s.last = parse(in s.input);
    s.parsed = s.parsed + 1u32;
    let mut j = Jobs::Idle;
    swap(inout j, inout s.jobs);
    match move j {
        Jobs::Idle => {
            let mut fresh: Arena<u32> = arena_new();
            arena_alloc(inout fresh, s.parsed);
            s.jobs = Jobs::Queue(move fresh);
        },
        Jobs::Queue(q) => {
            let mut queue = move q;
            arena_alloc(inout queue, s.parsed);
            s.jobs = Jobs::Queue(move queue);
        },
    }
}

fn parser.set(inout s: Parser, r: ParseResult) -> void {
    s.last = r;
}
ZORN

# ---- rejects ------------------------------------------------------------------------------------
bad=$E2E_TMP/bad
mkdir "$bad"
decls='enum R {
    Ok(i64),
    Err(usize),
    Empty,
}

enum Jobs {
    Idle,
    Queue(Arena<u32>),
}
'
# Line 11 is the first line after the declarations.
printf '%sfn f(r: R) -> i64 {\n    match r {\n        R::Ok(n) => { return n; }\n        R::Empty => { return 0; }\n    }\n}\n' "$decls" >"$bad/missing_arm.zorn"
expect_diag "$bad/missing_arm.zorn" E_MATCH_NOT_EXHAUSTIVE 12 5
json_eval "$ZORN_OUT" "[d['details']['missing'] for d in v['diagnostics'] if d['code'] == 'E_MATCH_NOT_EXHAUSTIVE'] == [['Err']]"
printf '%sfn f() -> R {\n    return R::Empty(1);\n}\n' "$decls" >"$bad/unit_payload.zorn"
expect_diag "$bad/unit_payload.zorn" E_VARIANT_PAYLOAD 12 12
json_eval "$ZORN_OUT" "[d['details'] for d in v['diagnostics'] if d['code'] == 'E_VARIANT_PAYLOAD'][0] == {'enum': 'R', 'variant': 'Empty', 'payload': None}"
printf '%sfn f() -> R {\n    return R::Ok;\n}\n' "$decls" >"$bad/missing_payload.zorn"
expect_diag "$bad/missing_payload.zorn" E_VARIANT_PAYLOAD 12 12
json_eval "$ZORN_OUT" "[d['details'] for d in v['diagnostics'] if d['code'] == 'E_VARIANT_PAYLOAD'][0] == {'enum': 'R', 'variant': 'Ok', 'payload': 'i64'}"
printf '%sfn f(r: R) -> i64 {\n    match r {\n        R::Ok => { return 1; }\n        _ => { return 0; }\n    }\n}\n' "$decls" >"$bad/pattern_payload.zorn"
expect_diag "$bad/pattern_payload.zorn" E_VARIANT_PAYLOAD 13 9
printf '%sfn f() -> R {\n    return R::Ok(true);\n}\n' "$decls" >"$bad/wrong_type.zorn"
expect_diag "$bad/wrong_type.zorn" E_TYPE_MISMATCH 12 18
printf '%sfn f(in j: Jobs) -> usize {\n    match j {\n        Jobs::Queue(q) => { return arena_len(in q); }\n        Jobs::Idle => { return 0usize; }\n    }\n}\n' "$decls" >"$bad/owned_place.zorn"
expect_diag "$bad/owned_place.zorn" E_PARTIAL_MOVE 13 21
printf '%sfn f(move j: Jobs) -> Jobs {\n    match move j {\n        Jobs::Queue(_) => {}\n        Jobs::Idle => {}\n    }\n    return move j;\n}\n' "$decls" >"$bad/use_after.zorn"
expect_diag "$bad/use_after.zorn" E_USE_AFTER_MOVE 16 17
e2e_assert_clean
result rejects missing_arm='"E_MATCH_NOT_EXHAUSTIVE"' payload='"E_VARIANT_PAYLOAD"' type='"E_TYPE_MISMATCH"' owned='["E_PARTIAL_MOVE", "E_USE_AFTER_MOVE"]'

# ---- run_once -----------------------------------------------------------------------------------
once=$E2E_TMP/once
mkdir "$once"
cat >"$once/main.zorn" <<'ZORN'
enum ParseResult {
    Ok(i64),
    Err(usize),
}

fn parse_digit(c: u8) -> ParseResult {
    if c < 48u8 || c > 57u8 {
        return ParseResult::Err(0usize);
    }
    return ParseResult::Ok(cast<i64>(c - 48u8));
}

fn report(r: ParseResult) caps [stdout] -> void {
    match r {
        ParseResult::Ok(n) => {
            assert n == 7;
            println("ok");
        }
        ParseResult::Err(at) => {
            assert at == 0usize;
            println("error");
        }
    }
}

report(parse_digit(55u8));
report(parse_digit(120u8));
ZORN
(cd "$once" && timeout 60 "$ZORN" run main.zorn >"$E2E_TMP/once.out" 2>"$E2E_TMP/once.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "run main.zorn exited $rc: $(cat "$E2E_TMP/once.err")"
printf 'ok\nerror\n' >"$E2E_TMP/once.expected"
cmp -s "$E2E_TMP/once.out" "$E2E_TMP/once.expected" || e2e_fail "run-once output: $(cat "$E2E_TMP/once.out")"
e2e_assert_clean
result run_once output='"ok\nerror\n"' exit=0

# ---- ir_roundtrip -------------------------------------------------------------------------------
zr fmt "$prog" --check
assert_exit 0
zr check "$prog"
assert_exit 0
checked_hash=$(json_field "$ZORN_OUT" result.ir_hash)
"$ZORN" ir "$prog" >"$E2E_TMP/ir.json" 2>"$E2E_TMP/ir.err" || e2e_fail "ir: $(cat "$E2E_TMP/ir.err")"
json_eval "$(cat "$E2E_TMP/ir.json")" '[i["kind"]["enum"]["variants"][1]["kind"] for i in v["tree"]["kind"]["program"] if "enum" in i["kind"]][0] == {"name": "Err", "payload": {"kind": {"type_kind": "named", "value": {"name": "ParseError", "hash": None}}}}'
zr build "$prog" -o "$E2E_TMP/parser.zornbundle"
assert_exit 0
manifest=$(cat "$E2E_TMP/parser.zornbundle/manifest.json")
json_eval "$manifest" '[t for t in v["types"].values() if t["name"] == "ParseResult"][0]["kind"] == "payload_enum"'
json_eval "$manifest" '[(t["size"], t["align"], t["payload_offset"], t["variants"], [(f["name"], f["type"], f["offset"]) for f in t["fields"]]) for t in v["types"].values() if t["name"] == "ParseResult"][0] == (16, 8, 8, ["Ok", "Err"], [("Ok", "i64", 8), ("Err", "ParseError", 8)])'
json_eval "$manifest" '[(t["copy"], t["size"]) for t in v["types"].values() if t["name"] == "Jobs"][0] == (False, 48)'
grep -q 'offsetof(zorn_t_ParseResult, payload) == 8' "$E2E_TMP/parser.zornbundle/generated.c" \
    || e2e_fail "generated code does not assert the payload offset"

e2e_start "$prog" --paused
zr inspect "$E2E_ID" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$checked_hash"
"$ZORN" source "$E2E_ID" >"$E2E_TMP/running.zorn" || e2e_fail "zorn source"
zr check "$E2E_TMP/running.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$checked_hash"
result ir_roundtrip ir_hash_stable=true layout='"payload_enum"'

# ---- inspect ------------------------------------------------------------------------------------
json_eval "$(state_value)" 'v["last"] == {"Err": {"at": 0}} and v["jobs"] == "Idle" and v["parsed"] == 0'
zr tick "$E2E_ID" 1
assert_exit 0
json_eval "$(state_value)" 'v["last"] == {"Ok": 4207} and v["parsed"] == 1'
json_eval "$(state_value)" 'v["jobs"] == {"Queue": {"len": 1, "slots": 1, "items": [{"handle": {"index": 0, "gen": 1}, "value": 1}]}}'
zr state "$E2E_ID" --path last.Ok
assert_exit 0
assert_field "$ZORN_OUT" result.value 4207
zr state "$E2E_ID" --path last.Err
[ "$ZORN_RC" -ne 0 ] || e2e_fail "state --path last.Err of an Ok value succeeded: $ZORN_OUT"
assert_field "$ZORN_OUT" error.code E_PATH_INVALID
assert_field "$ZORN_OUT" error.details.reason "inactive variant"
zr exec "$E2E_ID" 'state.input[1] = 120u8;'
assert_exit 0
zr eval "$E2E_ID" 'parse(in state.input)'
assert_exit 0
assert_field "$ZORN_OUT" result.type ParseResult
json_eval "$ZORN_OUT" 'v["result"]["value"] == {"Err": {"at": 1}}'
zr eval "$E2E_ID" 'value_or(state.last, -1)'
assert_exit 0
assert_field "$ZORN_OUT" result.value 4207
zr tick "$E2E_ID" 1
assert_exit 0
json_eval "$(state_value)" 'v["last"] == {"Err": {"at": 1}} and v["parsed"] == 2 and v["jobs"]["Queue"]["len"] == 2'
zr call "$E2E_ID" parser.set '{"Ok": 7}'
assert_exit 0
json_eval "$(state_value)" 'v["last"] == {"Ok": 7}'
zr call "$E2E_ID" parser.set '{"Ok": 7, "Err": {"at": 0}}'
assert_exit 1
assert_field "$ZORN_OUT" error.code E_CALL_ARG
zr exec "$E2E_ID" 'state.last = ParseResult::Err(ParseError { at: 1usize });'
assert_exit 0
result inspect ok='{"Ok": 4207}' err='{"Err": {"at": 1}}' queue_len=2 call='{"Ok": 7}'

# ---- migration ----------------------------------------------------------------------------------
patch_head='patch parser base #{{ir_hash}} {
    struct ParseError {
        at: usize,
        byte: u8,
    }

    enum ParseResult {
        Empty,
        Ok(i64),
        Err(ParseError),
    }

    migrate ParseError#{{type_hash:ParseError}} -> ParseError (old) {
        return ParseError { byte: 0u8, ..old };
    }

    fn parse(in input: [u8; 4]) -> ParseResult {
        let mut value: i64 = 0;
        for i in 0usize..4usize {
            let c = input[i];
            if c < 48u8 || c > 57u8 {
                return ParseResult::Err(ParseError { at: i, byte: c });
            }
            value = value * 10 + cast<i64>(c - 48u8);
        }
        return ParseResult::Ok(value);
    }

    fn parser.init() -> Parser {
        return Parser {
            input: [52u8, 50u8, 48u8, 55u8],
            last: ParseResult::Empty,
            parsed: 0u32,
            jobs: Jobs::Idle,
        };
    }
'
printf '%s}\n' "$patch_head" >"$E2E_TMP/partial.in.zorn"
e2e_template "$E2E_TMP/partial.in.zorn" "$E2E_TMP/partial.zorn" "$E2E_ID"
before=$(state_value)
zr patch "$E2E_ID" "$E2E_TMP/partial.zorn" --probation-ticks 0
assert_exit 1
json_eval "$ZORN_OUT" '[(d["code"], d["details"].get("missing"), d["details"].get("inherited"), d["span"]["line"]) for d in v["diagnostics"] if d["severity"] == "error"] == [("E_MATCH_NOT_EXHAUSTIVE", ["Empty"], True, 40)]'
[ "$(state_value)" = "$before" ] || e2e_fail "a rejected patch changed the state"

printf '%s
    fn value_or(r: ParseResult, fallback: i64) -> i64 {
        match r {
            ParseResult::Ok(n) => {
                return n;
            }
            ParseResult::Err(_) => {
                return fallback;
            }
            ParseResult::Empty => {
                return fallback;
            }
        }
    }
}\n' "$patch_head" >"$E2E_TMP/full.in.zorn"
e2e_template "$E2E_TMP/full.in.zorn" "$E2E_TMP/full.zorn" "$E2E_ID"
zr patch "$E2E_ID" "$E2E_TMP/full.zorn" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.migrated true
after=$(state_value)
json_eval "$after" 'v["last"] == {"Err": {"at": 1, "byte": 0}} and v["parsed"] == 2 and v["input"] == [52, 120, 48, 55]'
json_eval "$after" '[i["value"] for i in v["jobs"]["Queue"]["items"]] == [1, 2]'
zr tick "$E2E_ID" 1
assert_exit 0
json_eval "$(state_value)" 'v["last"] == {"Err": {"at": 1, "byte": 120}} and v["parsed"] == 3 and v["jobs"]["Queue"]["len"] == 3'
zr exec "$E2E_ID" 'state.last = ParseResult::Empty;'
assert_exit 0
json_eval "$(state_value)" 'v["last"] == "Empty"'
result migration rejected_inherited='"E_MATCH_NOT_EXHAUSTIVE"' migrated='{"Err": {"at": 1, "byte": 0}}' queue_preserved=true

# ---- underivable --------------------------------------------------------------------------------
cat >"$E2E_TMP/remove.in.zorn" <<'ZORN'
patch parser base #{{ir_hash}} {
    enum Jobs {
        Queue(Arena<u32>),
    }

    fn parser.init() -> Parser {
        return Parser { input: [52u8, 50u8, 48u8, 55u8], last: ParseResult::Empty, parsed: 0u32, jobs: Jobs::Queue(arena_new()) };
    }

    fn parser.step(inout s: Parser, dt: f64) -> void {
        s.parsed = s.parsed + 1u32;
    }
}
ZORN
e2e_template "$E2E_TMP/remove.in.zorn" "$E2E_TMP/remove.zorn" "$E2E_ID"
before=$(state_value)
zr patch "$E2E_ID" "$E2E_TMP/remove.zorn" --probation-ticks 0
assert_exit 1
code=$(json_field "$ZORN_OUT" error.code)
case $code in E_PATCH_MISSING_MIGRATE|E_MIGRATE_UNDERIVABLE) ;; *) e2e_fail "removing a variant: $ZORN_OUT" ;; esac
json_eval "$ZORN_OUT" 'any("Idle" in str(d.get("details", {})) for d in v["diagnostics"])'
[ "$(state_value)" = "$before" ] || e2e_fail "a rejected patch changed the state"
e2e_stop "$E2E_ID"
e2e_assert_clean
result underivable code="\"$code\"" state_unchanged=true

# ---- checkpoint ---------------------------------------------------------------------------------
host=$(dirname "$ZORN")/../../../runtime/build/zorn-host
if [ -x "$host" ] && ! "$host" --store=/nonexistent --print-platform >/dev/null 2>&1; then
    e2e_skip "$host does not support --store"
fi
store=$E2E_TMP/store
e2e_start "$prog" --store "$store" --paused
zr tick "$E2E_ID" 2
assert_exit 0
zr exec "$E2E_ID" 'state.input[2] = 33u8;'
assert_exit 0
zr tick "$E2E_ID" 1
assert_exit 0
saved=$(state_value)
json_eval "$saved" 'v["last"] == {"Err": {"at": 2}} and v["jobs"]["Queue"]["len"] == 3'
zr checkpoint "$E2E_ID"
assert_exit 0
e2e_stop "$E2E_ID"
e2e_start parser --store "$store" --restore --paused
restored=$(state_value)
[ "$restored" = "$saved" ] || e2e_fail "restored state $restored, expected $saved"
zr tick "$E2E_ID" 1
assert_exit 0
json_eval "$(state_value)" 'v["jobs"]["Queue"]["len"] == 4 and v["parsed"] == 4'
e2e_stop "$E2E_ID"
e2e_assert_clean
result checkpoint restored=true queue_len=3

echo "PASS variants: 7 cases"
