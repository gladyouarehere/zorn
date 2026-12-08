#!/bin/sh
# One authored comparison, two concrete live collections, one checked patch.
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
work=$E2E_TMP/generic
cp -R "$E2E_LIB/../../conformance/generic" "$work" || e2e_fail copy
app=$work/counts.zornproj
zr pack "$app"
assert_exit 0
base=$(json_field "$ZORN_OUT" result.ir_hash)
json_field "$ZORN_OUT" result.text >"$E2E_TMP/packed.zorn" || e2e_fail pack
zr check "$E2E_TMP/packed.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$base"
zr package "$app" -o "$E2E_TMP/counts.zornpkg"
assert_exit 0
zr build "$E2E_TMP/counts.zornpkg" -o "$E2E_TMP/rebuilt.zornbundle"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$base"
e2e_start "$app" --paused
counts() {
    for entry in signed_count byte_count; do
        zr call "$E2E_ID" "$entry"
        assert_exit 0
        assert_field "$ZORN_OUT" result.value "$1"
    done
}
counts 1
sed 's/] > threshold/] >= threshold/' "$work/bag.zorn" >"$work/edit" && mv "$work/edit" "$work/bag.zorn" || e2e_fail edit
zr apply "$E2E_ID" "$app" --base "$base" --probation-ticks 0
assert_exit 0
counts 2
# Instantiating the ordered algorithm on bool fails at the comparison in the shared source.
sed 's/"u8"/"bool"/' "$work/small.zornproj" >"$work/edit" && mv "$work/edit" "$work/small.zornproj" || e2e_fail instantiate
zr check "$app"
assert_exit 1
printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
errors = json.load(sys.stdin)["diagnostics"]
assert any(d["code"] == "E_TYPE_MISMATCH" and d["span"]["file"].endswith("/bag.zorn") and d["span"]["line"] == 6 for d in errors), errors
' || e2e_fail 'missing comparison diagnostic in bag.zorn'
counts 2
e2e_stop "$E2E_ID"
e2e_assert_clean
printf '%s\n' 'PASS generic: both instances executed, packed, patched and type-checked'
