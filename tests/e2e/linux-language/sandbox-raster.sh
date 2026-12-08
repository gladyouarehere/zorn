#!/bin/sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
case ${1-} in
    ''|--bench) ;;
    *) echo "usage: $0 [--bench]" >&2; exit 2 ;;
esac
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox raster requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox raster requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 || e2e_skip 'SDL2 and X11 development files required'
e2e_init
provider_pid= xvfb_pid=
cleanup() {
    saved=$?
    trap - EXIT
    for pid in "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap cleanup EXIT
root=$(cd "$E2E_LIB/../../.." && pwd)
fixture=$root/examples/sandbox/tests/raster
e2e_build_toolchain
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11) \
    "$fixture/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11) || e2e_fail 'build X11 oracle'
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset || e2e_fail 'Xvfb did not start'
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$E2E_PROVIDER" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail 'window provider did not start'
    sleep .05
done
for cell_cc in gcc clang; do
    CC=$cell_cc e2e_start "$fixture/fixture.zornproj" --paused --grant window
    case $(json_field "$ZORN_OUT" result.cc) in
        "$cell_cc "*) ;;
        *) e2e_fail "expected $cell_cc build: $ZORN_OUT" ;;
    esac
    for scene in 0 1 2 3 4 5 6; do
        zr exec "$E2E_ID" "state.scene = ${scene}u32;"
        assert_exit 0
        zr tick "$E2E_ID" 1
        assert_exit 0
        zr state "$E2E_ID" --path image.rgba --limit 16384
        assert_exit 0
        printf '%s' "$ZORN_OUT" >"$E2E_TMP/rgba.json"
        zr state "$E2E_ID" --path image.ids --limit 4096
        assert_exit 0
        printf '%s' "$ZORN_OUT" >"$E2E_TMP/ids.json"
        python3 "$fixture/oracle.py" "$scene" "$E2E_TMP/rgba.json" "$E2E_TMP/ids.json" "$E2E_TMP/frame.rgba" || e2e_fail "$cell_cc scene $scene fixture proof"
        timeout 8s "$E2E_TMP/x11" "$xvfb_pid" "$E2E_TMP/frame.rgba" || e2e_fail "$cell_cc scene $scene X11 pixel proof"
    done
    e2e_stop "$E2E_ID"
done
e2e_assert_clean
if [ "${1-}" = --bench ]; then
    python3 "$fixture/bench.py" || e2e_fail 'sandbox raster benchmark'
fi
echo 'PASS sandbox raster: deterministic color and ids, X11 pixels'
