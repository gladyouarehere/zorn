#!/bin/sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sandbox requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'sandbox acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst || e2e_skip 'SDL2, X11 and XTest development files required'
e2e_init
provider_pid= xvfb_pid= launcher_pid=
cleanup() {
    saved=$?
    if [ -n "$launcher_pid" ]; then kill "$launcher_pid" 2>/dev/null || :; wait "$launcher_pid" 2>/dev/null || :; fi
    trap - EXIT
    for pid in "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap cleanup EXIT
root=$(cd "$E2E_LIB/../../.." && pwd)
fixture=$root/examples/sandbox/tests
e2e_build_toolchain
e2e_build_provider window
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$fixture/x11.c" -o "$E2E_TMP/x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 oracle'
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
e2e_start "$root/examples/sandbox/sandbox.zornproj" --paused --tick-ms 100 --grant window
python3 "$fixture/accept.py" "$ZORN" "$E2E_ID" "$E2E_SOCKET" "$E2E_TMP/x11" "$xvfb_pid" "$E2E_TMP" || e2e_fail "sandbox acceptance failed: $(cat "$E2E_TMP/provider.log")"
e2e_stop "$E2E_ID"
: >"$E2E_TMP/window-trace.jsonl"
e2e_start "$root/examples/sandbox/sandbox.zornproj" --tick-ms 16 --dt measured --grant window
python3 "$fixture/throughput.py" "$E2E_TMP/window-trace.jsonl" "$E2E_PID" || e2e_fail 'default-view presentation throughput'
e2e_stop "$E2E_ID"
e2e_assert_clean


# Exercise the actual launcher as well: WM close must stop its host and provider.
"$root/examples/sandbox/run.sh" >"$E2E_TMP/launcher.log" 2>&1 &
launcher_pid=$!
tries=0
while ! grep -q 'Live inspection: export ZORN_RUNTIME_DIR=' "$E2E_TMP/launcher.log"; do
    tries=$((tries + 1))
    [ "$tries" -lt 1200 ] && kill -0 "$launcher_pid" 2>/dev/null ||
        e2e_fail "sandbox launcher did not start: $(cat "$E2E_TMP/launcher.log")"
    sleep .05
done
launcher_rt=$(sed -n 's/^Live inspection: export ZORN_RUNTIME_DIR=//p' "$E2E_TMP/launcher.log")
launcher_provider=$(pgrep -P "$launcher_pid" -f zorn-window) || e2e_fail 'launcher provider missing'
launcher_xid=$(timeout 8s "$E2E_TMP/x11" "$xvfb_pid" find) || e2e_fail 'launcher window missing'
timeout 8s "$E2E_TMP/x11" "$xvfb_pid" close "$launcher_xid" || e2e_fail 'launcher WM close failed'
tries=0
while kill -0 "$launcher_pid" 2>/dev/null; do
    tries=$((tries + 1))
    [ "$tries" -lt 200 ] || e2e_fail "launcher did not exit after WM close: $(cat "$E2E_TMP/launcher.log")"
    sleep .05
done
wait "$launcher_pid" || e2e_fail "launcher failed after close: $(cat "$E2E_TMP/launcher.log")"
launcher_pid=
timeout 8s "$E2E_TMP/x11" "$xvfb_pid" gone "$launcher_xid" || e2e_fail 'launcher window survived close'
[ ! -e "$launcher_rt" ] || e2e_fail 'launcher runtime directory survived close'
! kill -0 "$launcher_provider" 2>/dev/null || e2e_fail 'launcher provider survived close'
echo 'PASS sandbox launcher: WM close stops host, provider, and removes runtime directory'