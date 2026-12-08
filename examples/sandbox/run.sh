#!/bin/sh
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd -P)
make -C "$root" build-compiler
make -C "$root/providers/window"
zorn=$root/compiler/target/debug/zorn
work=$(mktemp -d /tmp/zorn-sandbox.XXXXXX)
ZORN_RUNTIME_DIR=$work/rt
ZORN_WINDOW_SOCKET=$work/window.sock
export ZORN_RUNTIME_DIR ZORN_WINDOW_SOCKET
mkdir -m 700 "$ZORN_RUNTIME_DIR"
provider_pid=
started=
cleanup() {
    if [ -n "$started" ]; then "$zorn" stop sandbox >/dev/null 2>&1 || :; fi
    if [ -n "$provider_pid" ]; then kill "$provider_pid" 2>/dev/null || :; wait "$provider_pid" 2>/dev/null || :; fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
"$root/providers/window/build/zorn-window" >"$work/window.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    if [ "$tries" -ge 100 ] || ! kill -0 "$provider_pid" 2>/dev/null; then
        cat "$work/window.log" >&2
        exit 1
    fi
    sleep .05
done
"$zorn" run "$root/examples/sandbox/sandbox.zornproj" --tick-ms 16 --dt measured --grant window --detach
started=1
printf 'Live inspection: export ZORN_RUNTIME_DIR=%s\n' "$ZORN_RUNTIME_DIR"
while :; do
    state=$("$zorn" state sandbox --path closed --json)
    if printf '%s\n' "$state" | grep -Eq '"value"[[:space:]]*:[[:space:]]*true'; then break; fi
    sleep .25
done
error=$("$zorn" state sandbox --path display_error --json)
"$zorn" stop sandbox >/dev/null
started=
if ! printf '%s\n' "$error" | grep -Eq '"value"[[:space:]]*:[[:space:]]*0([,}])'; then
    printf 'Window error: %s\n' "$error" >&2
    exit 1
fi
