#!/bin/sh
# Named libraries across local projects (DESIGN.md §10.6, §10.6.6): a command-line program built
# from two library projects that both declare a private `helper`, as does the program itself.
# Run from the repository root:
#
#   sh tests/e2e/linux-language/modules.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   cli               `zorn run app/app.zornproj` composes `text` and `stats` (which imports
#                     `text`) and prints the expected lines; the three helpers do not collide
#   pack              `pack` emits qualified canonical source; checking that single file gives the
#                     project's ir_hash, and `fmt` leaves it unchanged
#   checkout_identity the libraries moved to another directory and the tree copied elsewhere:
#                     identical packed bytes and ir_hash; no path reaches the packed source
#   visibility        a private library function used by the program, and a program function used
#                     by a library: E_PRIVATE_ITEM at the authored member location
#   missing_import    an unlisted library, a module used without `import`, and `import` in a
#                     single file: E_IMPORT_MISSING
#   cyclic_import     two libraries importing each other: E_IMPORT_CYCLE with the cycle
#   module_items      a cell in a library: E_MODULE_ITEM
#   manifests         a library selected as the program, two manifests with one name, and v1 with
#                     `libraries`: E_USAGE (exit 2); a v1 manifest still builds the same program
#   live_diff         a running cell built from a project with a library: `diff` derives
#                     `fn text::helper`, `apply --base` changes it in the same process and keeps state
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

# text_of JSON FILE: writes result.text of a reply to FILE byte for byte.
text_of() {
    printf '%s' "$1" | python3 -c '
import json, sys
open(sys.argv[1], "w", encoding="utf-8", newline="").write(json.load(sys.stdin)["result"]["text"])
' "$2" || e2e_fail "no result.text in: $1"
}

# diagnosed CODE FILE LINE: the last `zorn` failed with exit 1 and its first error is CODE at LINE of
# the member FILE (a path suffix).
diagnosed() {
    assert_exit 1
    json_eval "$ZORN_OUT" "[(d['code'], d['span']['file'].endswith('$2'), d['span']['line']) for d in v['diagnostics'] if d['severity'] == 'error'][0] == ('$1', True, $3)"
}

# ---- fixtures ----------------------------------------------------------------------------------
work=$E2E_TMP/work
mkdir -p "$work/libs/text" "$work/libs/stats" "$work/app"
cat >"$work/libs/text/text.zornproj" <<'JSON'
{"format":"zorn.project/v2","name":"text","sources":["words.zorn"]}
JSON
cat >"$work/libs/text/words.zorn" <<'ZORN'
/// Words in a line with `spaces` separators; blank lines have none.
pub fn words(spaces: u64, blank: bool) -> u64 {
    if blank {
        return 0;
    }
    return helper(spaces);
}

fn helper(spaces: u64) -> u64 {
    return spaces + 1;
}
ZORN
cat >"$work/libs/stats/stats.zornproj" <<'JSON'
{"format":"zorn.project/v2","name":"stats","sources":["verdict.zorn"],"libraries":["../text/text.zornproj"]}
JSON
cat >"$work/libs/stats/verdict.zorn" <<'ZORN'
import text;

pub enum Verdict {
    Empty,
    Short(u64),
    Long(u64),
}

pub fn judge(spaces: u64, blank: bool) -> Verdict {
    let n = text::words(spaces, blank);
    if n == 0 {
        return Verdict::Empty;
    }
    if helper(n) {
        return Verdict::Long(n);
    }
    return Verdict::Short(n);
}

fn helper(n: u64) -> bool {
    return n > 3;
}
ZORN
cat >"$work/app/app.zornproj" <<'JSON'
{"format":"zorn.project/v2","sources":["main.zorn"],"libraries":["../libs/stats/stats.zornproj","../libs/text/text.zornproj"]}
JSON
cat >"$work/app/main.zorn" <<'ZORN'
import stats;
import text;

fn helper(v: stats::Verdict) caps [stdout] -> void {
    match v {
        stats::Verdict::Empty => {
            println("empty");
        }
        stats::Verdict::Short(n) => {
            if n == text::words(n - 1, false) {
                println("short");
            }
        }
        stats::Verdict::Long(_) => {
            println("long");
        }
    }
}

helper(stats::judge(0, true));
helper(stats::judge(2, false));
helper(stats::judge(9, false));
ZORN
expected='empty\nshort\nlong\n'
cp -R "$work" "$E2E_TMP/pristine"

# ---- cli ---------------------------------------------------------------------------------------
(cd "$work" && timeout 60 "$ZORN" run app/app.zornproj >"$E2E_TMP/cli.out" 2>"$E2E_TMP/cli.err")
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "run app/app.zornproj exited $rc: $(cat "$E2E_TMP/cli.err")"
printf "$expected" >"$E2E_TMP/expected"
cmp -s "$E2E_TMP/cli.out" "$E2E_TMP/expected" || e2e_fail "stdout is $(od -c "$E2E_TMP/cli.out" | head -5)"
zr check "$work/app/app.zornproj"
assert_exit 0
hash=$(json_field "$ZORN_OUT" result.ir_hash)
e2e_assert_clean
result cli stdout='"empty\nshort\nlong\n"' exit=0

# ---- pack --------------------------------------------------------------------------------------
zr pack "$work/app/app.zornproj"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$hash"
text_of "$ZORN_OUT" "$E2E_TMP/packed.zorn"
for spelling in 'pub fn text::words(' 'fn text::helper(' 'fn stats::helper(' 'pub enum stats::Verdict {' \
    'fn helper(v: stats::Verdict)' 'return stats::Verdict::Long(n);' 'let n = text::words(spaces, blank);'; do
    grep -qF "$spelling" "$E2E_TMP/packed.zorn" || e2e_fail "packed source lacks $spelling: $(cat "$E2E_TMP/packed.zorn")"
done
! grep -q 'import ' "$E2E_TMP/packed.zorn" || e2e_fail "imports remain in the packed source"
# `text` is imported by `stats`, so it precedes it; the program's own items come last.
python3 -c '
import sys
t = open(sys.argv[1]).read()
order = [t.index(s) for s in ("fn text::helper", "pub enum stats::Verdict", "fn helper(v")]
sys.exit(0 if order == sorted(order) else 1)
' "$E2E_TMP/packed.zorn" || e2e_fail "modules are not in import post-order"
zr check "$E2E_TMP/packed.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$hash"
"$ZORN" fmt "$E2E_TMP/packed.zorn" >"$E2E_TMP/refmt.zorn" 2>/dev/null || e2e_fail "fmt of the packed source failed"
cmp -s "$E2E_TMP/packed.zorn" "$E2E_TMP/refmt.zorn" || e2e_fail "the packed source is not canonical"
(cd "$E2E_TMP" && timeout 60 "$ZORN" run packed.zorn >"$E2E_TMP/packed.out" 2>/dev/null) || e2e_fail "run packed.zorn failed"
cmp -s "$E2E_TMP/packed.out" "$E2E_TMP/expected" || e2e_fail "the packed program prints $(cat "$E2E_TMP/packed.out")"
result pack ir_hash="\"$hash\"" single_file_hash="\"$hash\"" canonical=true

# ---- checkout_identity -------------------------------------------------------------------------
moved=$E2E_TMP/elsewhere/deeper/checkout
mkdir -p "$moved/vendor"
cp -R "$work/app" "$moved/app"
cp -R "$work/libs/text" "$moved/vendor/text-lib"
cp -R "$work/libs/stats" "$moved/stats"
# Only the listing paths change; library names and sources do not.
sed 's#"../text/text.zornproj"#"../vendor/text-lib/text.zornproj"#' "$work/libs/stats/stats.zornproj" >"$moved/stats/stats.zornproj"
printf '{"format":"zorn.project/v2","sources":["main.zorn"],"libraries":["../stats/stats.zornproj","../vendor/text-lib/text.zornproj"]}\n' \
    >"$moved/app/app.zornproj"
zr pack "$moved/app/app.zornproj"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$hash"
text_of "$ZORN_OUT" "$E2E_TMP/moved.zorn"
cmp -s "$E2E_TMP/packed.zorn" "$E2E_TMP/moved.zorn" || e2e_fail "moving the libraries changed the packed source"
! grep -qE 'vendor|elsewhere|zornproj|libs/' "$E2E_TMP/packed.zorn" || e2e_fail "a path reached the packed source"
result checkout_identity ir_hash="\"$hash\"" identical_text=true

# ---- visibility --------------------------------------------------------------------------------
vis=$E2E_TMP/vis
cp -R "$E2E_TMP/pristine" "$vis"
sed -i 's/if n == text::words(n - 1, false) {/if n == text::helper(n - 1) {/' "$vis/app/main.zorn"
zr check "$vis/app/app.zornproj"
diagnosed E_PRIVATE_ITEM app/main.zorn 10
assert_field "$ZORN_OUT" diagnostics.0.details.name text::helper
assert_field "$ZORN_OUT" diagnostics.0.details.module text
cp "$E2E_TMP/pristine/app/main.zorn" "$vis/app/main.zorn"
# A library cannot reach into the program that imports it.
sed -i 's/return n > 3;/return n > root_limit();/' "$vis/libs/stats/verdict.zorn"
printf 'fn root_limit() -> u64 {\n    return 3;\n}\n' >>"$vis/app/main.zorn"
zr check "$vis/app/app.zornproj"
diagnosed E_PRIVATE_ITEM libs/stats/verdict.zorn 21
assert_field "$ZORN_OUT" diagnostics.0.details.from stats
result visibility private='"E_PRIVATE_ITEM"' root_from_library='"E_PRIVATE_ITEM"' exit=1

# ---- missing_import ----------------------------------------------------------------------------
miss=$E2E_TMP/miss
cp -R "$E2E_TMP/pristine" "$miss"
printf '{"format":"zorn.project/v2","sources":["main.zorn"],"libraries":["../libs/stats/stats.zornproj"]}\n' >"$miss/app/app.zornproj"
zr check "$miss/app/app.zornproj"
diagnosed E_IMPORT_MISSING app/main.zorn 2
assert_field "$ZORN_OUT" diagnostics.0.details.available '["stats"]'
cp "$E2E_TMP/pristine/app/app.zornproj" "$miss/app/app.zornproj"
sed -i '/^import text;$/d' "$miss/app/main.zorn"
zr check "$miss/app/app.zornproj"
diagnosed E_IMPORT_MISSING app/main.zorn 9
assert_field "$ZORN_OUT" diagnostics.0.details.module text
printf 'import text;\nprintln("x");\n' >"$E2E_TMP/single.zorn"
zr check "$E2E_TMP/single.zorn"
diagnosed E_IMPORT_MISSING single.zorn 1
result missing_import unlisted='"E_IMPORT_MISSING"' unimported='"E_IMPORT_MISSING"' single_file='"E_IMPORT_MISSING"'

# ---- cyclic_import -----------------------------------------------------------------------------
cyc=$E2E_TMP/cyc
cp -R "$E2E_TMP/pristine" "$cyc"
printf '{"format":"zorn.project/v2","name":"text","sources":["words.zorn"],"libraries":["../stats/stats.zornproj"]}\n' \
    >"$cyc/libs/text/text.zornproj"
printf 'import stats;\n' >>"$cyc/libs/text/words.zorn"
zr check "$cyc/app/app.zornproj"
diagnosed E_IMPORT_CYCLE libs/text/words.zorn 12
assert_field "$ZORN_OUT" diagnostics.0.details.cycle '["stats", "text", "stats"]'
result cyclic_import code='"E_IMPORT_CYCLE"' cycle='["stats", "text", "stats"]'

# ---- module_items ------------------------------------------------------------------------------
items=$E2E_TMP/items
cp -R "$E2E_TMP/pristine" "$items"
printf 'struct S {\n    n: u64,\n}\n\ncell c {\n    state: S;\n}\n' >>"$items/libs/text/words.zorn"
zr check "$items/app/app.zornproj"
diagnosed E_MODULE_ITEM libs/text/words.zorn 16
assert_field "$ZORN_OUT" diagnostics.0.details.item cell
result module_items code='"E_MODULE_ITEM"' item='"cell"'

# ---- manifests ---------------------------------------------------------------------------------
zr check "$work/libs/text/text.zornproj"
assert_exit 2
assert_field "$ZORN_OUT" error.code E_USAGE
assert_field "$ZORN_OUT" error.details.reason library
man=$E2E_TMP/man
cp -R "$E2E_TMP/pristine" "$man"
mkdir "$man/libs/text2"
cp "$man/libs/text/words.zorn" "$man/libs/text2/words.zorn"
cp "$man/libs/text/text.zornproj" "$man/libs/text2/text.zornproj"
printf '{"format":"zorn.project/v2","sources":["main.zorn"],"libraries":["../libs/stats/stats.zornproj","../libs/text2/text.zornproj"]}\n' \
    >"$man/app/app.zornproj"
zr check "$man/app/app.zornproj"
assert_exit 2
assert_field "$ZORN_OUT" error.details.reason conflict
assert_field "$ZORN_OUT" error.details.name text
printf '{"format":"zorn.project/v1","sources":["main.zorn"],"libraries":[]}\n' >"$man/app/app.zornproj"
zr check "$man/app/app.zornproj"
assert_exit 2
assert_field "$ZORN_OUT" error.details.reason schema
# v1 is unchanged, and v2 without name or libraries composes exactly like it.
mkdir "$man/plain"
printf 'fn helper() -> u64 {\n    return 2;\n}\n' >"$man/plain/a.zorn"
printf 'if helper() == 2 {\n    println("two");\n}\n' >"$man/plain/b.zorn"
printf '{"format":"zorn.project/v1","sources":["a.zorn","b.zorn"]}\n' >"$man/plain/v1.zornproj"
printf '{"format":"zorn.project/v2","sources":["a.zorn","b.zorn"]}\n' >"$man/plain/v2.zornproj"
zr pack "$man/plain/v1.zornproj"
assert_exit 0
v1=$ZORN_OUT
zr pack "$man/plain/v2.zornproj"
assert_exit 0
[ "$v1" = "$ZORN_OUT" ] || e2e_fail "v1 and v2 manifests pack differently: $v1 / $ZORN_OUT"
result manifests library='"library"' conflict='"conflict"' v1_libraries='"schema"' v1_equals_v2=true

# ---- live_diff ---------------------------------------------------------------------------------
live=$E2E_TMP/live
mkdir -p "$live/base/text" "$live/base/app"
printf '{"format":"zorn.project/v2","name":"text","sources":["text.zorn"]}\n' >"$live/base/text/text.zornproj"
cat >"$live/base/text/text.zorn" <<'ZORN'
enum Internal { Hidden }

pub struct Tally {
    words: u64,
}

pub fn add(inout t: Tally, spaces: u64) -> void {
    t.words = t.words + helper(spaces);
}

pub fn words_on_line(spaces: u64) -> u64 {
    return helper(spaces);
}

fn helper(spaces: u64) -> u64 {
    return spaces + 1;
}
ZORN
printf '{"format":"zorn.project/v2","sources":["wc.zorn"],"libraries":["../text/text.zornproj"]}\n' >"$live/base/app/app.zornproj"
cat >"$live/base/app/wc.zorn" <<'ZORN'
import text;

struct Counter {
    tally: text::Tally,
    lines: u64,
}

cell wc {
    state: Counter;
}

fn wc.init() -> Counter {
    return Counter { tally: text::Tally { words: 0 }, lines: 0 };
}

fn wc.step(inout s: Counter, dt: f64) -> void {
    s.lines = s.lines + helper(dt);
}

fn wc.line(inout s: Counter, spaces: u64) -> u64 {
    text::add(inout s.tally, spaces);
    return s.tally.words;
}

fn helper(dt: f64) -> u64 {
    if dt > 1000.0 {
        return 0;
    }
    return 0;
}
ZORN
cp -R "$live/base" "$live/edit"
e2e_start "$live/base/app/app.zornproj" --paused
pid=$E2E_PID
zr eval "$E2E_ID" 'text::words_on_line(2u64)'
assert_exit 0
assert_field "$ZORN_OUT" result.value 3
zr exec "$E2E_ID" 'return text::words_on_line(4u64);' --returns u64
assert_exit 0
assert_field "$ZORN_OUT" result.value 5
zr eval "$E2E_ID" 'text::helper(1u64)'
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PRIVATE_ITEM
zr exec "$E2E_ID" 'return 0;' --returns text::Internal
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PRIVATE_ITEM
zr call "$E2E_ID" line 2
assert_exit 0
assert_field "$ZORN_OUT" result.value 3
zr inspect "$E2E_ID"
base=$(json_field "$ZORN_OUT" result.ir_hash)
sed -i 's/return spaces + 1;/return spaces * 2 + 1;/' "$live/edit/text/text.zorn"
zr diff "$live/base/app/app.zornproj" "$live/edit/app/app.zornproj"
assert_exit 0
assert_field "$ZORN_OUT" result.base_ir_hash "$base"
assert_field "$ZORN_OUT" result.changed '["text::helper"]'
json_field "$ZORN_OUT" result.text | grep -qF 'fn text::helper(spaces: u64) -> u64 {' || e2e_fail "the derived patch lacks fn text::helper: $ZORN_OUT"
edited=$(json_field "$ZORN_OUT" result.ir_hash)
zr apply "$E2E_ID" "$live/edit/app/app.zornproj" --base "$base" --probation-ticks 0
assert_exit 0
zr inspect "$E2E_ID"
assert_field "$ZORN_OUT" result.ir_hash "$edited"
assert_field "$ZORN_OUT" result.generation 2
kill -0 "$pid" 2>/dev/null || e2e_fail "host $pid is gone after the edit"
zr call "$E2E_ID" line 2
assert_exit 0
assert_field "$ZORN_OUT" result.value 8
zr state "$E2E_ID"
assert_field "$ZORN_OUT" result.value.tally.words 8
e2e_stop "$E2E_ID"
e2e_assert_clean
result live_diff changed='["text::helper"]' same_pid=true words_before=3 words_after=8

echo "PASS modules: 9 cases"
