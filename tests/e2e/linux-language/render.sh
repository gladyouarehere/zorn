#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/render.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'window rendering requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'render acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 || e2e_skip 'SDL2 and X11 development files required'
e2e_init

xvfb_pid= provider_pid= child_pid=
render_cleanup() {
    saved=$?
    trap - EXIT
    if [ -n "$child_pid" ]; then kill -CONT "$child_pid" 2>/dev/null || :; fi
    for pid in "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap render_cleanup EXIT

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
make -C "$root" build-compiler || e2e_fail 'build compiler and runtime'
make -C "$root/providers/window" || e2e_fail 'build window provider'
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags x11) "$root/tests/e2e/linux-language/render-x11.c" \
    -o "$E2E_TMP/render-x11" $(pkg-config --libs x11) || e2e_fail 'build X11 pixel oracle'

. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
AGENTLANG_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY AGENTLANG_WINDOW_SOCKET
"$root/providers/window/build/agentlang-window" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
wait_for "$provider_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"

e2e_start "$root/examples/render.al" --paused --grant window
al tick "$E2E_ID" 1
assert_exit 0
xid=$(timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" find) || e2e_fail 'window did not appear'
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 0 320 240 || e2e_fail 'initial framebuffer pixels'

timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" resize "$xid" || e2e_fail 'resize window'
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 0 400 320 || e2e_fail 'resize did not redraw the existing frame'
al tick "$E2E_ID" 1
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 0 400 320 || e2e_fail 'frame after resize'

cat >"$E2E_TMP/template.al" <<'AL'
patch render base #{{ir_hash}} {
    fn red(x: usize, y: usize) -> u8 {
        if x == 1 { return 255; }
        return 0;
    }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --probation-ticks 0
assert_exit 0
al tick "$E2E_ID" 1
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 1 400 320 || e2e_fail 'patched colors or retained window'
kill -0 "$E2E_PID" || e2e_fail 'host changed during patch'

al exec "$E2E_ID" 'assert al_window_present(state.window, in state.pixels, 0, 2) == -22; assert al_window_present(state.window, in state.pixels, 2, 0) == -22; assert al_window_present(state.window, in state.pixels, 129, 2) == -22; assert al_window_present(state.window, in state.pixels, 2, 129) == -22; assert al_window_present(state.window, in state.pixels, 1, 1) == -22;'
assert_exit 0
al exec "$E2E_ID" 'bytes_set(inout state.pixels, 3, 0); bytes_set(inout state.pixels, 7, 0); bytes_set(inout state.pixels, 11, 0); bytes_set(inout state.pixels, 15, 0); assert al_window_present(state.window, in state.pixels, 2, 2) == 0;'
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 1 400 320 || e2e_fail 'RGBA alpha must not change opaque colors'

# A frame sent by a failed transaction is still an external display effect.
al exec "$E2E_ID" 'bytes_set(inout state.pixels, 0, 255); bytes_set(inout state.pixels, 4, 0); bytes_set(inout state.pixels, 8, 255); bytes_set(inout state.pixels, 12, 0); assert al_window_present(state.window, in state.pixels, 2, 2) == 0; assert false;'
assert_exit 4
assert_field "$AL_OUT" error.code E_EXEC_TRAP
assert_field "$AL_OUT" error.details.restored true
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 0 400 320 || e2e_fail 'rollback incorrectly retracted a displayed frame'
al tick "$E2E_ID" 1
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 1 400 320 || e2e_fail 'state was not restored after failed exec'

# Both ends of the admitted frame-size range are usable.
al exec "$E2E_ID" 'let mut pixels = bytes_new(); for _i in 0..4usize { bytes_push(inout pixels, 0); } assert al_window_present(state.window, in pixels, 1, 1) == 0;'
assert_exit 0
al exec "$E2E_ID" 'let mut pixels = bytes_new(); for _i in 0..65536usize { bytes_push(inout pixels, 0); } assert al_window_present(state.window, in pixels, 128, 128) == 0;'
assert_exit 0
al tick "$E2E_ID" 1
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 1 400 320 || e2e_fail 'frame after maximum-size submission'

# A stopped display cannot drain its bounded socket; a frame is either queued whole or refused.
child_pid=$(pgrep -P "$provider_pid" || :)
case $child_pid in ''|*[!0-9]*) e2e_fail 'could not identify the window process';; esac
kill -STOP "$child_pid" || e2e_fail 'stop window process'
al exec "$E2E_ID" 'let mut full = false; for _i in 0..10000usize { let r = al_window_present(state.window, in state.pixels, 2, 2); if r == -11 { full = true; break; } assert r == 0; } assert full;'
assert_exit 0
kill -CONT "$child_pid" || e2e_fail 'resume window process'
child_pid=
al exec "$E2E_ID" 'assert al_window_close(state.window); assert al_window_present(state.window, in state.pixels, 2, 2) == -9; state.closed = true;'
assert_exit 0
e2e_stop "$E2E_ID"

# The provider validates packets independently of the trusted host bridge. These are the
# single-packet frames of protocol 1, which the provider refuses at the open with a terminal
# EPROTO event (protocol 2 frame checks: frame-transport.sh). Closing with the frame packet
# still unread resets the connection instead of a plain end of stream.
python3 - "$AGENTLANG_WINDOW_SOCKET" <<'PY' || e2e_fail 'malformed frame packet accepted'
import errno, socket, struct, sys
for packet in (b'\x06', struct.pack('=III', 6, 0, 2),
               struct.pack('=III', 6, 129, 1) + bytes(516),
               struct.pack('=III', 6, 2, 2) + bytes(15),
               struct.pack('=III', 6, 1, 1) + bytes(5)):
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    sock.settimeout(8)
    sock.connect(sys.argv[1])
    sock.sendall(struct.pack('=III', 0, 32, 32))
    events = []
    try:
        sock.sendall(packet)
        while data := sock.recv(256):
            events.append(struct.unpack('=III', data))
    except (BrokenPipeError, ConnectionResetError):
        pass
    sock.close()
    if (5, errno.EPROTO, 0) not in events:
        sys.exit(f'no terminal EPROTO for {packet[:16]!r}: {events}')
PY

e2e_assert_clean
echo 'PASS render: RGBA pixels, resize redraw, live patch and window identity, validation, backpressure and malformed packets'
