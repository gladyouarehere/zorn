#!/bin/sh
# One library serves both a run-once CLI and a live cell. Only its public handlers register.
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
work=$E2E_TMP/app
fixture=$E2E_LIB/../../conformance/meta
cp -R "$fixture" "$work" || e2e_fail copy
lib=$work/ops/handlers.zorn
manifest=$work/ops/ops.zornproj
cli=$work/cli.zornproj
live=$work/live.zornproj
printf '%s\n' '{"format":"zorn.project/v2","sources":["live.zorn"],"libraries":["ops/ops.zornproj"]}' >"$live"
cat >"$work/live.zorn" <<'ZORN'
import ops;
struct Calls { count: u64 }
cell cli { state: Calls; caps: [args, stdout]; }
fn cli.init() -> Calls { return Calls { count: 0 }; }
fn cli.step(inout s: Calls, dt: f64) -> void {}
fn cli.run(inout s: Calls) caps [args, stdout] -> u8 {
    s.count += 1;
    let word = arg(0);
    match ops::dispatch(in word) {
        Some(status) => { return status; },
        None => { return 64; },
    }
}
ZORN
status() {
    want=$1; shift
    zr run "$cli" -- "$@"
    assert_exit "$want"
    assert_field "$ZORN_OUT" result.exit_status "$want"
}
# Empty set, then one real command. A same-length private helper must stay inaccessible.
printf 'fn hide() -> u8 { return 7; }\n' >"$lib"
status 64 hide
cp "$fixture/ops/handlers.zorn" "$lib" || e2e_fail copy
status 7 ping
[ "$ZORN_ERR" = pong ] || e2e_fail "ping output: $ZORN_ERR"
status 64 hide
status 64 pin
status 64 Ping
status 64 ''
status 64 "$(printf '\377ing')"

zr run "$live" --paused --detach -- pong
assert_exit 0
E2E_ID=$(json_field "$ZORN_OUT" result.id)
zr inspect "$E2E_ID"
assert_exit 0
base=$(json_field "$ZORN_OUT" result.ir_hash)
zr call "$E2E_ID" run
assert_exit 0
assert_field "$ZORN_OUT" result.value 64

# Add just a definition. The existing CLI and the running cell now dispatch the new name.
printf 'pub fn pong() -> u8 { return 23; }\n' >>"$lib"
status 23 pong
zr check "$cli"
assert_exit 0
hash=$(json_field "$ZORN_OUT" result.ir_hash)
cp -R "$work" "$E2E_TMP/copy" || e2e_fail copy
zr check "$E2E_TMP/copy/cli.zornproj"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$hash"
zr pack "$cli"
assert_exit 0
json_field "$ZORN_OUT" result.text >"$E2E_TMP/packed.zorn" || e2e_fail pack
zr check "$E2E_TMP/packed.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$hash"
zr apply "$E2E_ID" "$live" --base "$base" --probation-ticks 0
assert_exit 0
zr inspect "$E2E_ID"
assert_exit 0
assert_field "$ZORN_OUT" result.generation 2
edited=$(json_field "$ZORN_OUT" result.ir_hash)
zr call "$E2E_ID" run
assert_exit 0
assert_field "$ZORN_OUT" result.value 23
zr state "$E2E_ID"
assert_exit 0
assert_field "$ZORN_OUT" result.value.count 2

# A rejected edit leaves the previous registration and state usable.
printf 'pub fn bad(n: u8) -> u8 { return n; }\n' >>"$lib"
zr apply "$E2E_ID" "$live" --base "$edited" --probation-ticks 0
assert_exit 1
assert_field "$ZORN_OUT" diagnostics.0.code E_MODULE_ITEM
assert_field "$ZORN_OUT" diagnostics.0.span.line 4
assert_field "$ZORN_OUT" diagnostics.0.span.col 8
case $(json_field "$ZORN_OUT" diagnostics.0.span.file) in */ops/handlers.zorn) ;; *) e2e_fail "wrong source: $ZORN_OUT" ;; esac
assert_field "$ZORN_OUT" diagnostics.0.details.name bad
zr call "$E2E_ID" run
assert_exit 0
assert_field "$ZORN_OUT" result.value 23
e2e_stop "$E2E_ID"
e2e_assert_clean

printf 'pub fn bad() -> bool { return true; }\n' >"$lib"
zr check "$cli"
assert_exit 1
assert_field "$ZORN_OUT" diagnostics.0.code E_MODULE_ITEM
printf 'fn dispatch() -> u8 { return 1; }\n' >"$lib"
zr check "$cli"
assert_exit 1
assert_field "$ZORN_OUT" diagnostics.0.details.name dispatch
printf 'pub fn noisy() -> u8 { println("no"); return 0; }\n' >"$lib"
zr check "$cli"
assert_exit 1
assert_field "$ZORN_OUT" diagnostics.0.code E_CAP_MISSING
printf 'pub fn noisy() caps [stdout] -> u8 { println("no"); return 0; }\n' >"$lib"
zr run "$cli" --grant args -- noisy
assert_exit 4
assert_field "$ZORN_OUT" error.code E_CAP_NOT_GRANTED
printf '%s\n' '{"format":"zorn.project/v2","sources":["cli.zorn"],"commands":true}' >"$cli"
zr check "$cli"
assert_exit 2
assert_field "$ZORN_OUT" error.details.reason schema
printf '%s\n' '{"format":"zorn.project/v2","name":"ops","commands":null,"sources":["handlers.zorn"]}' >"$manifest"
zr check "$live"
assert_exit 2
assert_field "$ZORN_OUT" error.details.reason schema
printf 'PASS meta: CLI, live registration, rejection, grants and reproducible IR %s\n' "$hash"
