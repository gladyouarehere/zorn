#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/sandbox-frame-association.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox frame association requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox frame association requires Xvfb'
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
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11) \
    "$root/examples/frame-pick/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11) || e2e_fail 'build X11 oracle'
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/examples/sandbox/tests/x11.c" -o "$E2E_TMP/x11-control" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 control'
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 1600x1000x24 -nolisten tcp -noreset || e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
FRAME_PICK_ZORN=$ZORN FRAME_PICK_XVFB=$xvfb_pid FRAME_PICK_ORACLE=$E2E_TMP/x11 FRAME_PICK_CONTROL=$E2E_TMP/x11-control
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET FRAME_PICK_ZORN FRAME_PICK_XVFB FRAME_PICK_ORACLE FRAME_PICK_CONTROL
"$E2E_PROVIDER" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
FRAME_PICK_PROVIDER=$provider_pid
export FRAME_PICK_PROVIDER
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"
    sleep .05
done
cargo test --manifest-path "$root/examples/sandbox/pick/frontend/Cargo.toml" --lib \
    native_tests::sandbox_confirmed_frames_and_occlusion -- --ignored --nocapture --test-threads=1 ||
    e2e_fail "sandbox association failed: $(cat "$E2E_TMP/provider.log")"
e2e_assert_clean
echo 'PASS sandbox confirmed-frame association'
