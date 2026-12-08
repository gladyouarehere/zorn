#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/window-mouse.sh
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

root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_provider window
window_provider=$E2E_PROVIDER
cat >"$E2E_TMP/inject.c" <<'C'
#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include "xvfb-window.h"

int main(int argc, char **argv)
{
    if (argc != 4) return EXIT_FAILURE;
    unsigned long server = strtoul(argv[2], NULL, 10);
    Display *d = XOpenDisplay(argv[1]);
    if (!d) return EXIT_FAILURE;
    struct ucred peer;
    socklen_t len = sizeof(peer);
    if (!server || getsockopt(ConnectionNumber(d), SOL_SOCKET, SO_PEERCRED, &peer, &len) != 0 ||
        peer.pid <= 0 || (unsigned long)peer.pid != server) {
        fputs("X11 server is not the test Xvfb process\n", stderr);
        XCloseDisplay(d);
        return EXIT_FAILURE;
    }
    xvfb_install_error_handler();
    Window w = None;
    for (unsigned int i = 0; i < 100 && w == None; ++i) {
        w = find_xvfb_window(d, None, 320, 240);
        if (w == None) nanosleep(&(const struct timespec){ .tv_nsec = 50000000 }, NULL);
    }
    int ok = w != None;
    if (ok && (!strcmp(argv[3], "start") || !strcmp(argv[3], "move"))) {
        int x, y;
        Window child;
        int wx = !strcmp(argv[3], "start") ? 100 : 80;
        int wy = !strcmp(argv[3], "start") ? 100 : 110;
        XSetInputFocus(d, w, RevertToPointerRoot, CurrentTime);
        ok = XTranslateCoordinates(d, w, DefaultRootWindow(d), wx, wy, &x, &y, &child) &&
             XTestFakeMotionEvent(d, DefaultScreen(d), x, y, 0);
    } else if (ok && !strcmp(argv[3], "down")) {
        ok = XTestFakeButtonEvent(d, 1, True, 0);
    } else if (ok && !strcmp(argv[3], "up")) {
        ok = XTestFakeButtonEvent(d, 1, False, 0);
    } else if (ok && !strcmp(argv[3], "wheel")) {
        ok = XTestFakeButtonEvent(d, 4, True, 0) && XTestFakeButtonEvent(d, 4, False, 0);
    } else if (ok && !strcmp(argv[3], "key")) {
        KeyCode key = XKeysymToKeycode(d, XK_a);
        ok = key && XTestFakeKeyEvent(d, key, True, 0) && XTestFakeKeyEvent(d, key, False, 0);
    } else if (ok && (!strcmp(argv[3], "grabbed") || !strcmp(argv[3], "released"))) {
        int grab = XGrabPointer(d, w, False, 0, GrabModeAsync, GrabModeAsync, None, None, CurrentTime);
        if (grab == GrabSuccess) XUngrabPointer(d, CurrentTime);
        ok = grab == (!strcmp(argv[3], "grabbed") ? AlreadyGrabbed : GrabSuccess);
    } else if (ok) {
        ok = 0;
    }
    XSync(d, False);
    ok = ok && !xvfb_x_error;
    XCloseDisplay(d);
    if (!ok) fputs("cannot find window or inject XTest event\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
C
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags x11 xtst) -I"$root/tests/e2e/linux-language" "$E2E_TMP/inject.c" \
    -o "$E2E_TMP/inject" $(pkg-config --libs x11 xtst) || e2e_fail 'build XTest injector'

. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$window_provider" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
attempts=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ] && [ "$attempts" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null; do
    attempts=$((attempts + 1)); sleep .05
done
[ -S "$ZORN_WINDOW_SOCKET" ] || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"

cat >"$E2E_TMP/mouse.zorn" <<'ZORN'
struct Window { unused: u8 }
extern "C" fn zorn_window_open(width: u32, height: u32) caps [window] -> Handle<Window>;
extern "C" fn zorn_window_next(h: Handle<Window>) caps [window] -> i64;
extern "C" fn zorn_window_relative(h: Handle<Window>, enabled: bool) caps [window] -> i64;
extern "C" fn zorn_window_close(h: Handle<Window>) caps [window] -> bool;
struct MouseState { live: Handle<Window>, alias: Handle<Window>, event: i64 }
cell mouse { state: MouseState; caps: [window]; }
fn mouse.init() caps [window] -> MouseState {
    let h = zorn_window_open(320, 240);
    return MouseState { live: h, alias: h, event: 0 };
}
fn mouse.step(inout s: MouseState, dt: f64) -> void { }
ZORN
e2e_start "$E2E_TMP/mouse.zorn" --paused --grant window
inject() {
    timeout 8s "$E2E_TMP/inject" "$DISPLAY" "$xvfb_pid" "$1" || e2e_fail "inject $1: $(cat "$E2E_TMP/provider.log")"
}
next_event() {
    zr exec "$E2E_ID" 'state.event = zorn_window_next(state.live);'
    assert_exit 0
    zr state "$E2E_ID"
    assert_exit 0
    event=$(json_field "$ZORN_OUT" result.value.event) || e2e_fail 'missing event value'
}
# Discard setup and mode-transition motion only, never events under assertion.
drain() {
    for n in $(seq 100); do
        next_event
        [ "$event" -eq -11 ] && return
        [ "$event" -gt 0 ] || e2e_fail "unexpected window error $event"
        kind=$((event >> 48))
        [ "$kind" -eq 3 ] || [ "$kind" -eq 6 ] || [ "$kind" -eq 7 ] ||
            e2e_fail "unexpected event while draining $event"
    done
    e2e_fail 'window event queue did not drain'
}
# Wait for exactly the next event; only synthetic mouse motion may precede a sequence.
expect() {
    expected=$1; allow_motion=$2
    for n in $(seq 100); do
        next_event
        if [ "$event" -eq "$expected" ]; then return; fi
        if [ "$event" -eq -11 ]; then sleep .05; continue; fi
        if [ "$event" -gt 0 ] && [ "$allow_motion" = yes ]; then
            kind=$((event >> 48))
            if [ "$kind" -eq 6 ] || [ "$kind" -eq 7 ]; then continue; fi
        fi
        e2e_fail "expected event $expected, got $event"
    done
    e2e_fail "timed out waiting for event $expected"
}
packed() { echo $((($1 << 48) | (($2 & 16777215) << 24) | ($3 & 16777215))); }

inject start
sleep .2
drain
inject move
expect "$(packed 6 80 110)" yes
expect "$(packed 7 -20 10)" no
inject down
expect "$(packed 6 80 110)" yes
expect "$(packed 8 1 0)" no
inject up
expect "$(packed 6 80 110)" yes
expect "$(packed 9 1 0)" no
inject wheel
expect "$(packed 10 0 1)" yes
inject key
expect "$(packed 1 4 0)" yes
expect "$(packed 2 4 0)" no

zr exec "$E2E_ID" 'assert zorn_window_relative(state.live, true) == 0;'
assert_exit 0
expect "$(packed 11 1 0)" yes
inject grabbed
sleep .2
drain
zr exec "$E2E_ID" 'assert zorn_window_relative(state.live, false) == 0;'
assert_exit 0
expect "$(packed 11 0 0)" yes
inject released
sleep .2
drain
zr exec "$E2E_ID" 'assert zorn_window_close(state.live); assert zorn_window_relative(state.alias, true) == -9; assert zorn_window_relative(state.alias, false) == -9;'
assert_exit 0
e2e_stop "$E2E_ID"
kill "$provider_pid" || e2e_fail 'stop window provider'
wait "$provider_pid" || :
provider_pid=

# Force the SDL backend to refuse relative mode and check the nonterminal result.
cat >"$E2E_TMP/unsupported.c" <<'C'
#include <SDL.h>
extern int __real_SDL_SetRelativeMouseMode(SDL_bool);
int __wrap_SDL_SetRelativeMouseMode(SDL_bool enabled) {
    return enabled ? SDL_SetError("relative mode unavailable") : __real_SDL_SetRelativeMouseMode(enabled);
}
C
san_flags=
[ "${ZORN_E2E_SANITIZE:-0}" = 0 ] || san_flags='-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1'
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror $san_flags \
    -I"$root/runtime/include" $(pkg-config --cflags sdl2) \
    "$root/providers/window/window.c" "$root/runtime/src/sha256.c" "$E2E_TMP/unsupported.c" \
    -Wl,--wrap=SDL_SetRelativeMouseMode -o "$E2E_TMP/window-unsupported" \
    $(pkg-config --libs sdl2) || e2e_fail 'build unsupported-mode provider'
ZORN_WINDOW_SOCKET=$E2E_TMP/unsupported.sock
export ZORN_WINDOW_SOCKET
"$E2E_TMP/window-unsupported" >"$E2E_TMP/unsupported.log" 2>&1 &
provider_pid=$!
attempts=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ] && [ "$attempts" -lt 100 ] && kill -0 "$provider_pid" 2>/dev/null; do
    attempts=$((attempts + 1)); sleep .05
done
[ -S "$ZORN_WINDOW_SOCKET" ] || e2e_fail "unsupported-mode provider did not start: $(cat "$E2E_TMP/unsupported.log")"
e2e_start "$E2E_TMP/mouse.zorn" --paused --grant window
inject start
sleep .2
drain
zr exec "$E2E_ID" 'assert zorn_window_relative(state.live, true) == 0;'
assert_exit 0
expect "$(packed 11 1 95)" yes
inject released
zr exec "$E2E_ID" 'assert zorn_window_relative(state.live, false) == 0;'
assert_exit 0
expect "$(packed 11 0 0)" yes
e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS window mouse: motion, buttons, wheel, keys, relative mode, unsupported mode and stale handle'
