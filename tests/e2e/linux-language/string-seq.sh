#!/bin/sh
# Owned text nested in a sequence survives a checkpoint, migration and snapshot rollback.
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init

cat >"$E2E_TMP/words.zorn" <<'ZORN'
struct Words {
    names: Seq<String>,
    ticks: u64,
}

cell words {
    state: Words;
    caps: [];
}

fn words.init() -> Words {
    return Words { names: seq_new(), ticks: 0 };
}

fn words.step(inout s: Words, dt: f64) -> void {
    if s.ticks == 0 {
        seq_push(inout s.names, string_from("é\0🙂"));
        seq_push(inout s.names, string_new());
    } else {
        string_push_str(inout s.names[0], "!");
    }
    s.ticks += 1;
}
ZORN

expect_initial() {
    zr state words --limit 100
    assert_exit 0
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
value = json.load(sys.stdin)["result"]["value"]
assert value == {"names": [{"chars": 3, "text": "é\0🙂"}, {"chars": 0, "text": ""}], "ticks": 1}, value
' || e2e_fail "nested text changed: $ZORN_OUT"
}

e2e_start "$E2E_TMP/words.zorn" --paused --store "$E2E_TMP/store" --snapshots 2
zr tick words 1
assert_exit 0
expect_initial
zr checkpoint words
assert_exit 0
e2e_stop words
e2e_start words --store "$E2E_TMP/store" --restore --paused --snapshots 2
expect_initial

cat >"$E2E_TMP/patch.tmpl.zorn" <<'ZORN'
patch words base #{{ir_hash}} {
    struct Words {
        names: Seq<String>,
        ticks: u64,
        version: u64,
    }

    migrate Words#{{type_hash:Words}} -> Words (old) {
        return Words { version: 7, ..old };
    }

    fn words.init() -> Words {
        return Words { names: seq_new(), ticks: 0, version: 7 };
    }

    fn words.step(inout s: Words, dt: f64) -> void {
        string_push_str(inout s.names[0], "?");
        s.ticks += 1;
    }
}
ZORN
e2e_template "$E2E_TMP/patch.tmpl.zorn" "$E2E_TMP/patch.zorn" words
zr patch words "$E2E_TMP/patch.zorn" --probation-ticks 0
assert_exit 0
zr tick words 1
assert_exit 0
zr state words --limit 100
assert_exit 0
printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
value = json.load(sys.stdin)["result"]["value"]
assert value == {"names": [{"chars": 4, "text": "é\0🙂?"}, {"chars": 0, "text": ""}], "ticks": 2, "version": 7}, value
' || e2e_fail "nested text migration failed: $ZORN_OUT"
zr rollback words --mode snapshot --probation-ticks 0
assert_exit 0
expect_initial
e2e_stop words

generic=$E2E_TMP/generic
mkdir "$generic"
cat >"$generic/bag.zorn" <<'ZORN'
pub struct Bag { values: Seq<Element> }
ZORN
cat >"$generic/texts.zornproj" <<'JSON'
{"format":"zorn.project/v3","name":"texts","element_type":"String","sources":["bag.zorn"]}
JSON
cat >"$generic/app.zornproj" <<'JSON'
{"format":"zorn.project/v2","sources":["app.zorn"],"libraries":["texts.zornproj"]}
JSON
cat >"$generic/app.zorn" <<'ZORN'
import texts;
let mut bag = texts::Bag { values: seq_new() };
seq_push(inout bag.values, string_from("é"));
println(in bag.values[0]);
ZORN
"$ZORN" run "$generic/app.zornproj" >"$E2E_TMP/generic.out" 2>"$E2E_TMP/generic.err" ||
    e2e_fail "generic String program failed: $(cat "$E2E_TMP/generic.err")"
printf 'é\n' >"$E2E_TMP/generic.expected"
cmp "$E2E_TMP/generic.expected" "$E2E_TMP/generic.out" ||
    e2e_fail "generic String output differed"
e2e_assert_clean
printf '%s\n' 'nested UTF-8 strings: checkpoint, migration, rollback and generic specialization passed'
