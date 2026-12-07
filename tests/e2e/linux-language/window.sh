#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/window.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'window provider requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'window acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst || e2e_skip 'SDL2, X11 and XTest development files required'
e2e_init

xvfb_pid= provider_pid=
window_cleanup() {
    saved=$?
    trap - EXIT
    for pid in "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap window_cleanup EXIT

wait_for() {
    pid=$1; shift
    attempts=0
    while [ "$attempts" -lt 100 ] && kill -0 "$pid" 2>/dev/null; do
        "$@" && return 0
        attempts=$((attempts + 1))
        sleep .05
    done
    return 1
}

root=$(cd "$E2E_LIB/../../.." && pwd)
make -C "$root/providers/window" || e2e_fail 'build window provider'
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags x11 xtst) "$root/tests/e2e/linux-language/window-x11.c" \
    -o "$E2E_TMP/window-x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build X11 event injector'

# Use only the private display of this Xvfb, never an inherited desktop display.
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
AGENTLANG_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY AGENTLANG_WINDOW_SOCKET
"$root/providers/window/build/agentlang-window" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
wait_for "$provider_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"

cat >"$E2E_TMP/window.al" <<'AL'
struct Window { unused: u8 }
extern "C" fn al_window_open(width: u32, height: u32) caps [window] -> Handle<Window>;
extern "C" fn al_window_next(h: Handle<Window>) caps [window] -> i64;
extern "C" fn al_window_watch(h: Handle<Window>, id: u64) caps [window] -> i64;
extern "C" fn al_window_close(h: Handle<Window>) caps [window] -> bool;
extern "C" fn al_poll_next() caps [poll] -> i64;
extern "C" fn al_poll_wait(ms: u32) caps [poll] -> void;
struct WindowState { live: Handle<Window>, alias: Handle<Window>, seen: i64 }
cell window { state: WindowState; caps: [window, poll]; }
fn window.init() caps [window, poll] -> WindowState {
    let h = al_window_open(320, 240);
    al_poll_wait(60000);
    return WindowState { live: h, alias: h, seen: 0 };
}
fn window.try_open(in s: WindowState, width: u32, height: u32) caps [window] -> Handle<Window> {
    return al_window_open(width, height);
}
fn packed(kind: i64, a: i64, b: i64) -> i64 {
    return (kind << 48u32) | (a << 24u32) | b;
}
fn window.step(inout s: WindowState, dt: f64) caps [window, poll] -> void {
    assert al_poll_next() == 617;
    assert al_poll_next() == 0;
    let mut event = al_window_next(s.live);
    assert event > 0;
    while event > 0 {
        if s.seen == 0 { assert event == packed(1, 4, 0); }
        else if s.seen == 1 { assert event == packed(2, 4, 0); }
        else if s.seen == 2 { assert event == packed(3, 420, 300); }
        else { assert s.seen == 3 && event == packed(4, 0, 0); }
        s.seen += 1;
        if s.seen == 4 { break; }
        event = al_window_next(s.live);
    }
    if s.seen < 4 {
        assert event == -11;
        assert al_window_watch(s.live, 617) == 0;
    }
    al_poll_wait(60000);
}
AL

cat >"$E2E_TMP/undeclared.al" <<'AL'
struct Window { unused: u8 }
extern "C" fn al_window_open(width: u32, height: u32) -> Handle<Window>;
cell missing { state: Window; }
fn missing.init() -> Window { return Window { unused: 0 }; }
fn missing.step(inout s: Window, dt: f64) -> void {}
AL
al check "$E2E_TMP/undeclared.al"
assert_exit 1
assert_field "$AL_OUT" diagnostics.0.code E_EXTERN_CAP_MISMATCH
assert_field "$AL_OUT" diagnostics.0.details.expected.0 window

e2e_start "$E2E_TMP/window.al" --paused --grant window,poll
al run "$E2E_TMP/window.al" --paused --grant poll --detach
assert_exit 4
assert_field "$AL_OUT" error.code E_CAP_NOT_GRANTED
assert_field "$AL_OUT" error.details.cap window
invalid_open() {
    al call "$E2E_ID" try_open "$1" "$2"
    assert_exit 0
    assert_field "$AL_OUT" result.value.index 0
    assert_field "$AL_OUT" result.value.gen 0
}
for dimension in 0 16777216; do
    invalid_open "$dimension" 240
    invalid_open 320 "$dimension"
done
al exec "$E2E_ID" 'assert al_window_next(state.live) == -11; assert al_window_watch(state.live, 617) == 0;'
assert_exit 0

# Closing in probation revokes the candidate alias, but rollback must keep the original watch and window.
cat >"$E2E_TMP/template.al" <<'AL'
patch window base #{{ir_hash}} {
    fn window.step(inout s: WindowState, dt: f64) caps [window] -> void {
        assert al_window_close(s.live);
        assert al_window_next(s.alias) == -9;
        assert s.seen != 0;
    }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --snapshot full --probation-ticks 1
assert_exit 4
assert_field "$AL_OUT" error.code E_PROBATION_TRAP
assert_field "$AL_OUT" error.details.rolled_back true
assert_field "$AL_OUT" error.details.fault.expr 'assert s.seen != 0'

al resume "$E2E_ID"
assert_exit 0
xid=$(timeout 8s "$E2E_TMP/window-x11" "$DISPLAY" "$xvfb_pid") || e2e_fail "inject window events: $(cat "$E2E_TMP/provider.log")"
for n in $(seq 100); do
    al state "$E2E_ID"
    assert_exit 0
    seen=$(json_field "$AL_OUT" result.value.seen) || e2e_fail 'missing event count'
    [ "$seen" = 4 ] && break
    sleep .05
done
if [ "$seen" != 4 ]; then
    al inspect "$E2E_ID" --brief
    e2e_fail "window readiness delivered $seen of 4 events: $AL_OUT $AL_ERR"
fi

al exec "$E2E_ID" 'assert al_window_close(state.live);'
assert_exit 0
al exec "$E2E_ID" 'assert al_window_next(state.alias) == -9; assert al_window_watch(state.alias, 617) == -9; assert !al_window_close(state.alias);'
assert_exit 0
timeout 8s "$E2E_TMP/window-x11" "$DISPLAY" "$xvfb_pid" "$xid" || e2e_fail 'closed window did not disappear'

# Wait for the provider to read the next request before losing the connection.
al exec "$E2E_ID" 'state.live = al_window_open(320, 240); assert al_window_next(state.live) == -11;'
assert_exit 0
timeout 8s "$E2E_TMP/window-x11" "$DISPLAY" "$xvfb_pid" find >/dev/null || e2e_fail 'replacement window did not appear'
kill "$provider_pid" || e2e_fail 'stop window provider'
wait "$provider_pid" || :
provider_pid=
al exec "$E2E_ID" 'assert al_window_next(state.live) == -32; assert al_window_close(state.live);'
assert_exit 0
e2e_stop "$E2E_ID"

# A connected client must get a startup error packet when SDL cannot open X11.
export AGENTLANG_WINDOW_SOCKET=$E2E_TMP/bad-display.sock
DISPLAY=invalid-agentlang-display "$root/providers/window/build/agentlang-window" >"$E2E_TMP/bad-display.log" 2>&1 &
provider_pid=$!
wait_for "$provider_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "start provider with bad DISPLAY: $(cat "$E2E_TMP/bad-display.log")"
e2e_start "$E2E_TMP/window.al" --paused --grant window,poll
for n in $(seq 100); do
    al exec "$E2E_ID" 'return al_window_next(state.live);' --returns i64
    assert_exit 0
    event=$(json_field "$AL_OUT" result.value) || e2e_fail 'missing startup event'
    [ "$event" != -11 ] && break
    sleep .05
done
[ "$((event >> 48))" -eq 5 ] && [ "$(((event >> 24) & 16777215))" -gt 0 ] && [ "$((event & 16777215))" -eq 0 ] ||
    e2e_fail "expected window startup error event, got $event: $(cat "$E2E_TMP/bad-display.log")"
e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS window: press, release, resize, close request, readiness, grants, invalid dimensions, probation rollback, stale alias, provider EOF, display startup error'
