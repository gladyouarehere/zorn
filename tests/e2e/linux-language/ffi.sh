#!/bin/sh
# Run from the repository root after make build-compiler.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'eventfd requires Linux'
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
make -s -C "$root/providers/event" BUILD="$E2E_TMP/provider" || e2e_fail 'separate provider build failed'
[ -s "$E2E_TMP/provider/libzorn-event.a" ] || e2e_fail 'provider archive missing'

zr run "$root/providers/event/count.zornproj" --grant event,stdout
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
[ "$ZORN_ERR" = 'event count: 7' ] || e2e_fail "unexpected first project output: $ZORN_ERR"

zr run "$root/providers/event/alias.zornproj" --grant event,stdout
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
[ "$ZORN_ERR" = 'closed aliases rejected' ] || e2e_fail "unexpected second project output: $ZORN_ERR"

zr run "$root/providers/event/count.zornproj" --grant stdout
assert_exit 4
assert_field "$ZORN_OUT" error.code E_CAP_NOT_GRANTED
case "$ZORN_ERR" in *'event count: 7'*) e2e_fail 'program ran without the event grant';; esac

cat >"$E2E_TMP/mismatch.zorn" <<'ZORN'
struct EventCounter { unused: u8 }
extern "C" fn zorn_event_add(h: Handle<EventCounter>, value: i64) caps [event] -> i64;
println("must not run");
ZORN
zr run "$E2E_TMP/mismatch.zorn" --grant event,stdout
assert_exit 1
printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
v = json.load(sys.stdin)
assert any(d["code"] == "E_EXTERN_SIG_MISMATCH" for d in v["diagnostics"]), v
' || e2e_fail "signature mismatch was not diagnosed: $ZORN_OUT"
case "$ZORN_ERR" in *'must not run'*) e2e_fail 'program with mismatched import ran';; esac

e2e_assert_clean
echo 'PASS ffi: separate provider, two projects, signature and grant gates'
