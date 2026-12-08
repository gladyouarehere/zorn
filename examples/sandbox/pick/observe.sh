#!/bin/sh
# Run from any directory; requests and replies are JSON lines on stdin/stdout.
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd -P)
make -C "$root" build-compiler >&2
make -C "$root/providers/window" >&2
cargo build --quiet --manifest-path "$root/examples/sandbox/pick/frontend/Cargo.toml" \
    --target-dir "$root/compiler/target" --bin sandbox-observe
zorn=$root/compiler/target/debug/zorn
work=$(mktemp -d /tmp/zorn-observe.XXXXXX)
ZORN_RUNTIME_DIR=$work/rt
ZORN_WINDOW_SOCKET=$work/window.sock
export ZORN_RUNTIME_DIR ZORN_WINDOW_SOCKET
mkdir -m 700 "$ZORN_RUNTIME_DIR"
provider_pid=
cleanup() {
    "$zorn" stop sandbox >/dev/null 2>&1 || :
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
"$root/compiler/target/debug/sandbox-observe" "$zorn" "$root/examples/sandbox/sandbox.zornproj"
