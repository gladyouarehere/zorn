#!/bin/sh
# UTF-8 text (DESIGN.md §10.6, §10.6.18, A79): a program joins non-ASCII text at runtime, searches
# it and prints it; a running cell stores text, which is inspected, checkpointed, reopened,
# migrated and rolled back. Run from the repository root:
#
#   sh tests/e2e/linux-language/text.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   join_search_print    a run-once program joins literals and runtime text, finds a name by byte
#                        offset, slices at boundaries and prints; stdout holds exactly those UTF-8
#                        bytes, including an embedded zero byte; in JSON mode one envelope
#   store_inspect        100 ticks append alternating 4- and 2-byte code points; `state` shows
#                        {"chars", "text"} paginated by code points, `eval` reads the byte and code
#                        point counts, `call` decodes at a boundary and traps inside a code point
#   utf8_input           ill-formed bytes are refused as a value (state unchanged) or replaced by
#                        U+FFFD per maximal subpart; U+0000 is stored and inspected as `\u0000`
#   checkpoint_reopen    the ZRSTATE1 payload is u32 len + the exact UTF-8 bytes (independent
#                        decoder); stop, `--restore`: the same generation and the identical text
#   migrate_rollback     a patch adds a field computed from the stored text and `..old` copies the
#                        text; a migration that traps keeps the old text; `rollback --mode
#                        snapshot` restores the text exactly
#   canonical            "é", "\u{E9}" and "\xC3\xA9" are one literal with one ir_hash; `String` has
#                        one type_hash in every program, the IR node type_kind string and the
#                        manifest layout {kind string, size 16, align 8}; `fmt --check` round trip
#   types                String is owned: `eval state.text` is E_EVAL_RESULT_NOT_COPY, a String
#                        argument E_CALL_ARG_UNSUPPORTED, Arena<String> E_ARENA_ELEM_NOT_COPY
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

# full_state TARGET: the complete state value (every code point, no pagination), as JSON.
full_state() {
    zr state "$1" --limit 100000
    assert_exit 0
    assert_field "$ZORN_OUT" result.truncated false
    json_field "$ZORN_OUT" result.value
}

# expected_text N: the text after N ticks of notes.step (odd ticks U+1F642, even ticks "ü").
expected_text() {
    python3 -c '
import json, sys
n = int(sys.argv[1])
print(json.dumps("".join("\U0001F642" if t % 2 else "ü" for t in range(1, n + 1)), ensure_ascii=False))
' "$1"
}

# ---- join_search_print -------------------------------------------------------------------------
fresh=$E2E_TMP/fresh
mkdir "$fresh"
cat >"$fresh/greet.zorn" <<'ZORN'
let mut t = string_from("Grüße, ");
let name = string_from("Zoë");
string_append(inout t, in name);
string_push_char(inout t, 0x1F642);
println(in t);
let at = string_find(in t, in name, 0);
match at {
    Some(i) => {
        let found = string_slice(in t, i, string_len(in t));
        println(in found);
    }
    None => {
        println("missing");
    }
}
println(in string_slice(in t, 0, 7));
let zero = string_from("a\0b");
println(in zero);
assert string_char_count(in t) == 11;
assert string_len(in t) == 17;
ZORN
(cd "$fresh" && timeout 60 "$ZORN" run greet.zorn >"$E2E_TMP/text.out" 2>"$E2E_TMP/text.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "zorn run greet.zorn exited $rc: $(cat "$E2E_TMP/text.err")"
python3 -c '
import sys
got = open(sys.argv[1], "rb").read()
want = "Grüße, Zoë\U0001F642\nZoë\U0001F642\nGrüße\n".encode() + b"a\x00b\n"
sys.exit(0 if got == want else "stdout is %r, expected %r" % (got, want))
' "$E2E_TMP/text.out" || e2e_fail "unexpected program output"
[ ! -s "$E2E_TMP/text.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/text.err")"
(cd "$fresh" && timeout 60 "$ZORN" --json run greet.zorn >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "zorn --json run greet.zorn exited $rc: $(cat "$E2E_TMP/json.out")"
json_eval "$(cat "$E2E_TMP/json.out")" "v['ok'] is True and v['result']['run_once'] is True"
grep -q 'Grüße, Zoë' "$E2E_TMP/json.err" || e2e_fail "the program's lines are not on stderr in JSON mode"
result join_search_print bytes=17 chars=11 found_at=9 nul_preserved=true json_envelopes=1

# ---- store_inspect -----------------------------------------------------------------------------
prog=$E2E_TMP/notes.zorn
cat >"$prog" <<'ZORN'
/// A growing note: one code point per tick.
struct Notes {
    text: String,
    count: u64,
}

cell notes {
    state: Notes;
    caps: [];
}

fn notes.init() -> Notes {
    return Notes { text: string_new(), count: 0 };
}

fn notes.step(inout s: Notes, dt: f64) -> void {
    s.count += 1;
    if s.count % 2 == 1 {
        string_push_char(inout s.text, 0x1f642);
    } else {
        string_push_str(inout s.text, "ü");
    }
}

fn notes.add(inout s: Notes, c: u32) -> usize {
    string_push_char(inout s.text, c);
    return string_char_count(in s.text);
}

fn notes.at(in s: Notes, i: usize) -> u32 {
    return string_char_at(in s.text, i);
}

fn notes.find(in s: Notes, c: u32, from: usize) -> Option<usize> {
    let mut p = string_new();
    string_push_char(inout p, c);
    return string_find(in s.text, in p, from);
}

fn notes.feed(inout s: Notes, b0: u8, b1: u8, b2: u8) -> bool {
    let mut b = bytes_new();
    bytes_push(inout b, b0);
    bytes_push(inout b, b1);
    bytes_push(inout b, b2);
    return string_push_utf8(inout s.text, in b);
}

fn notes.feed_lossy(inout s: Notes, b0: u8, b1: u8, b2: u8) -> usize {
    let mut b = bytes_new();
    bytes_push(inout b, b0);
    bytes_push(inout b, b1);
    bytes_push(inout b, b2);
    return string_push_utf8_lossy(inout s.text, in b);
}

fn notes.show(in s: Notes, in t: String) -> usize {
    return string_len(in t);
}
ZORN
store=$E2E_TMP/store
e2e_start "$prog" --paused --store "$store" --snapshots 4
zr tick notes 100
assert_exit 0
assert_field "$ZORN_OUT" result.tick 100
want=$(expected_text 100)
value=$(full_state notes)
json_eval "$value" "v == {'text': {'chars': 100, 'text': $want}, 'count': 100}"
zr state notes --path text --offset 1 --limit 2
assert_exit 0
json_eval "$ZORN_OUT" "v['result']['type'] == 'String' and v['result']['value'] == {'chars': 100, 'text': 'ü\U0001F642'} and v['result']['total'] == 100 and v['result']['truncated'] is True"
zr state notes
assert_exit 0
json_eval "$ZORN_OUT" "v['result']['total'] == 100 and v['result']['truncated'] is True and len(v['result']['value']['text']['text']) == 64"
zr eval notes 'string_len(in state.text)'
assert_exit 0
assert_field "$ZORN_OUT" result.value 300
zr eval notes 'string_char_count(in state.text)'
assert_exit 0
assert_field "$ZORN_OUT" result.value 100
zr call notes at 4
assert_exit 0
assert_field "$ZORN_OUT" result.value 252
zr call notes find 252 5
assert_exit 0
json_eval "$ZORN_OUT" "v['result']['value'] == {'some': 10}"
zr call notes at 1
[ "$ZORN_RC" -ne 0 ] || e2e_fail "decoding inside a code point succeeded: $ZORN_OUT"
assert_field "$ZORN_OUT" error.code E_EVAL_TRAP
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INDEX_OOB
assert_field "$ZORN_OUT" error.details.fault.expr 'string_char_at(in s.text, i)'
[ "$(full_state notes)" = "$value" ] || e2e_fail "a failed read changed the state"
result store_inspect chars=100 bytes=300 page='"ü🙂"' trap='"TRAP_INDEX_OOB"'

# ---- utf8_input --------------------------------------------------------------------------------
zr call notes feed 195 40 65
assert_exit 0
assert_field "$ZORN_OUT" result.value false
[ "$(full_state notes)" = "$value" ] || e2e_fail "refused input changed the text"
zr call notes feed_lossy 195 40 65
assert_exit 0
assert_field "$ZORN_OUT" result.value 1
zr call notes add 0
assert_exit 0
assert_field "$ZORN_OUT" result.value 104
value=$(full_state notes)
json_eval "$value" "v['text'] == {'chars': 104, 'text': $want + '�(A\u0000'}"
zr state notes --path text --offset 103 --limit 1
assert_exit 0
printf '%s' "$ZORN_OUT" | grep -q '"text":"\\u0000"' || e2e_fail "U+0000 is not inspected as \\u0000: $ZORN_OUT"
result utf8_input refused=true replaced=1 nul='"\\u0000"' chars=104

# ---- checkpoint_reopen -------------------------------------------------------------------------
zr checkpoint notes
assert_exit 0
checkpoint=$(json_field "$ZORN_OUT" result.path)
python3 -c '
import struct, sys
data = open(sys.argv[1], "rb").read()
assert data[:8] == b"ZRSTATE1", "magic"
n = struct.unpack_from("<H", data, 8)[0]
pos = 10 + n + 24 + 128
m = struct.unpack_from("<Q", data, pos)[0]
payload = data[pos + 8:pos + 8 + m]
assert len(data) == pos + 8 + m + 4, "trailer"
length = struct.unpack_from("<I", payload, 0)[0]
text = "".join("\U0001F642" if t % 2 else "ü" for t in range(1, 101)) + "�(A\x00"
assert length == len(text.encode()) and payload[4:4 + length] == text.encode(), "text bytes"
assert struct.unpack_from("<Q", payload, 4 + length)[0] == 100 and m == 4 + length + 8, "count"
' "$checkpoint" || e2e_fail "the checkpoint does not hold the text as u32 len + UTF-8 bytes"
zr inspect notes --brief
assert_exit 0
gen=$(json_field "$ZORN_OUT" result.generation)
e2e_stop notes
e2e_start notes --store "$store" --restore --paused --snapshots 4
zr inspect notes --brief
assert_exit 0
assert_field "$ZORN_OUT" result.generation "$gen"
[ "$(full_state notes)" = "$value" ] || e2e_fail "the reopened text differs: $(full_state notes)"
result checkpoint_reopen payload='"u32 len + UTF-8 bytes"' restored_bytes=306 identical=true

# ---- migrate_rollback --------------------------------------------------------------------------
cat >"$E2E_TMP/smiles.tmpl.zorn" <<'ZORN'
patch notes base #{{ir_hash}} {
    struct Notes {
        text: String,
        count: u64,
        smiles: u64,
    }

    fn notes.init() -> Notes {
        return Notes { text: string_new(), count: 0, smiles: 0 };
    }

    migrate Notes#{{type_hash:Notes}} -> Notes (old) {
        let mut n: u64 = 0;
        let mut i: usize = 0;
        while i < string_len(in old.text) {
            if string_char_at(in old.text, i) == 0x1F642 {
                n += 1;
            }
            i = string_next(in old.text, i);
        }
        return Notes { smiles: n, ..old };
    }
}
ZORN
e2e_template "$E2E_TMP/smiles.tmpl.zorn" "$E2E_TMP/smiles.zorn" notes
zr patch notes "$E2E_TMP/smiles.zorn" --probation-ticks 0
assert_exit 0
migrated=$(full_state notes)
json_eval "$migrated" "v['text'] == {'chars': 104, 'text': $want + '�(A\u0000'} and v['count'] == 100 and v['smiles'] == 50"
cat >"$E2E_TMP/broken.tmpl.zorn" <<'ZORN'
patch notes base #{{ir_hash}} {
    migrate Notes#{{type_hash:Notes}} -> Notes (old) {
        let mut copy = string_new();
        string_append(inout copy, in old.text);
        string_push_str(inout copy, " – edited");
        let head = string_slice(in old.text, 1, 4);
        return Notes { text: move copy, count: old.count + cast<u64>(string_len(in head)), smiles: old.smiles };
    }
}
ZORN
e2e_template "$E2E_TMP/broken.tmpl.zorn" "$E2E_TMP/broken.zorn" notes
zr inspect notes --brief
assert_exit 0
gen=$(json_field "$ZORN_OUT" result.generation)
zr patch notes "$E2E_TMP/broken.zorn" --probation-ticks 0
[ "$ZORN_RC" -ne 0 ] || e2e_fail "the trapping migration was applied: $ZORN_OUT"
assert_field "$ZORN_OUT" error.code E_MIGRATION_TRAP
assert_field "$ZORN_OUT" error.details.rolled_back false
assert_field "$ZORN_OUT" error.details.fault.trap TRAP_INDEX_OOB
zr inspect notes --brief
assert_exit 0
assert_field "$ZORN_OUT" result.generation "$gen"
[ "$(full_state notes)" = "$migrated" ] || e2e_fail "a failed migration changed the text: $(full_state notes)"
zr tick notes 1
assert_exit 0
zr rollback notes --mode snapshot --probation-ticks 0
assert_exit 0
[ "$(full_state notes)" = "$value" ] || e2e_fail "rollback did not restore the text: $(full_state notes)"
result migrate_rollback smiles=50 failed='"E_MIGRATION_TRAP"' text_kept=true rollback_identical=true

# ---- types -------------------------------------------------------------------------------------
zr eval notes 'state.text'
assert_exit 1
assert_field "$ZORN_OUT" error.code E_EVAL_RESULT_NOT_COPY
zr call notes show '"x"'
[ "$ZORN_RC" -ne 0 ] || e2e_fail "a String argument was accepted: $ZORN_OUT"
assert_field "$ZORN_OUT" error.code E_CALL_ARG_UNSUPPORTED
e2e_stop notes
cat >"$E2E_TMP/pool.zorn" <<'ZORN'
struct Pool {
    names: Arena<String>,
}

cell pool {
    state: Pool;
    caps: [];
}

fn pool.init() -> Pool {
    return Pool { names: arena_new() };
}

fn pool.step(inout s: Pool, dt: f64) -> void {
}
ZORN
zr check "$E2E_TMP/pool.zorn"
assert_exit 1
json_eval "$ZORN_OUT" "[(d['code'], d['span']['line'], d['span']['col']) for d in v['diagnostics'] if d['severity'] == 'error'][0] == ('E_ARENA_ELEM_NOT_COPY', 2, 18)"
result types eval='"E_EVAL_RESULT_NOT_COPY"' call='"E_CALL_ARG_UNSUPPORTED"' arena='"E_ARENA_ELEM_NOT_COPY"'

# ---- canonical ---------------------------------------------------------------------------------
for spelling in 'é' '\u{E9}' '\xC3\xA9'; do
    printf 'let t = string_from("%s");\nprintln(in t);\n' "$spelling" >"$E2E_TMP/lit.zorn"
    zr ir "$E2E_TMP/lit.zorn"
    assert_exit 0
    json_field "$ZORN_OUT" result.ir_hash >>"$E2E_TMP/hashes"
done
[ "$(sort -u "$E2E_TMP/hashes" | wc -l)" -eq 1 ] || e2e_fail "the literal spellings differ: $(cat "$E2E_TMP/hashes")"
zr fmt "$prog" --check
assert_exit 0
"$ZORN" ir "$prog" >"$E2E_TMP/ir.json" 2>"$E2E_TMP/ir.err" || e2e_fail "ir: $(cat "$E2E_TMP/ir.err")"
grep -q '"type_kind":"string"' "$E2E_TMP/ir.json" || e2e_fail "no string type node in the IR"
zr build "$prog" -o "$E2E_TMP/notes.zornbundle"
assert_exit 0
# string_type MANIFEST: the String entries of a manifest's type table, each with its hash key.
string_type() {
    python3 -c '
import json, sys
types = json.load(open(sys.argv[1]))["types"]
print(json.dumps([dict(t, type_hash=h) for h, t in types.items() if t["name"] == "String"], sort_keys=True))
' "$1"
}
cat >"$E2E_TMP/other.zorn" <<'ZORN'
let greeting = string_from("hi");
println(in greeting);
ZORN
zr build "$E2E_TMP/other.zorn" -o "$E2E_TMP/other.zornbundle"
assert_exit 0
a=$(string_type "$E2E_TMP/notes.zornbundle/manifest.json")
b=$(string_type "$E2E_TMP/other.zornbundle/manifest.json")
[ "$a" = "$b" ] || e2e_fail "String differs between programs: $a vs $b"
json_eval "$a" "len(v) == 1 and {k: x for k, x in v[0].items() if k != 'type_hash'} == {'name': 'String', 'kind': 'string', 'copy': False, 'size': 16, 'align': 8}"
hash=$(json_field "$a" 0.type_hash)
want_hash=$(python3 -c '
import hashlib
print(hashlib.sha256(b"{\"kind\":\"string\",\"zorn\":\"type/v1\"}").hexdigest())
')
[ "$hash" = "$want_hash" ] || e2e_fail "String type_hash is $hash, expected sha256 of the canonical preimage $want_hash"
result canonical literal_spellings=3 ir_hashes=1 type_hash="\"$hash\"" layout='{"kind": "string", "size": 16, "align": 8}'
e2e_assert_clean
