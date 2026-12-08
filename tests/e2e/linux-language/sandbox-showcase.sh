#!/bin/sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox showcase requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox showcase requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst || e2e_skip 'SDL2, X11 and XTest development files required'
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
e2e_build_toolchain
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/examples/sandbox/tests/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 oracle'
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset || e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$E2E_PROVIDER" --trace "$E2E_TMP/window-trace.jsonl" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
tries=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"
    sleep .05
done

e2e_start "$root/examples/sandbox/sandbox.zornproj" --tick-ms 16 --dt measured --grant window
python3 -B "$root/bench/sandbox/showcase.py" \
    --zorn "$ZORN" --target "$E2E_ID" --endpoint "$E2E_SOCKET" \
    --oracle "$E2E_TMP/x11" --xvfb-pid "$xvfb_pid" \
    --trace "$E2E_TMP/window-trace.jsonl" --pid "$E2E_PID" --tmp "$E2E_TMP" \
    --output "${SANDBOX_SHOWCASE_REPORT:-$E2E_TMP/report.json}" || e2e_fail "sandbox showcase failed: $(cat "$E2E_TMP/provider.log")"
e2e_stop "$E2E_ID"
e2e_assert_clean
