#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/sandbox-pick.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox picking requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox picking requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst || e2e_skip 'SDL2, X11 and XTest development files required'
e2e_init
provider_pid= xvfb_pid=
cleanup() {
    saved=$?
    trap - EXIT
    if [ -n "$provider_pid" ]; then
        for child in $(pgrep -P "$provider_pid" || :); do kill -CONT "$child" 2>/dev/null || :; done
        kill "$provider_pid" 2>/dev/null || :
        wait "$provider_pid" 2>/dev/null || :
    fi
    if [ -n "$xvfb_pid" ]; then kill "$xvfb_pid" 2>/dev/null || :; wait "$xvfb_pid" 2>/dev/null || :; fi
    (exit "$saved")
    e2e_cleanup
}
trap cleanup EXIT
root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_toolchain
cargo build --quiet --manifest-path "$root/examples/sandbox/pick/frontend/Cargo.toml" \
    --target-dir "$root/compiler/target" || e2e_fail 'build sandbox pick frontend'
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/examples/sandbox/tests/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 oracle'
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 1280x720x24 -nolisten tcp -noreset || e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$E2E_PROVIDER" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"
    sleep .05
done
e2e_start "$root/examples/sandbox/sandbox.zornproj" --paused --tick-ms 100 --grant window
python3 "$root/examples/sandbox/pick/test.py" "$ZORN" "$E2E_ID" "$E2E_SOCKET" "$E2E_TMP/x11" "$xvfb_pid" "$provider_pid" "$E2E_TMP" "$root/compiler/target/debug/sandbox-pick" || e2e_fail "accepted-frame picking failed: $(cat "$E2E_TMP/provider.log")"
e2e_stop "$E2E_ID"
python3 "$root/examples/sandbox/pick/observe_test.py" "$ZORN" "$root/compiler/target/debug/sandbox-observe" "$root/examples/sandbox/sandbox.zornproj" || e2e_fail "confirmed-frame picking failed: $(cat "$E2E_TMP/provider.log")"
e2e_assert_clean
