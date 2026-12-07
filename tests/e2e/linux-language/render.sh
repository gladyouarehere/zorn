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
xvfb_start "$E2E_TMP" -screen 0 9600x4600x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
AGENTLANG_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY AGENTLANG_WINDOW_SOCKET
"$root/providers/window/build/agentlang-window" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
wait_for "$provider_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"

cat "$root/examples/render.al" >"$E2E_TMP/render.al"
cat >>"$E2E_TMP/render.al" <<'AL'

fn pattern_red(x: usize) -> u8 {
    return cast<u8>(x % 2) * 255;
}

fn queue_pattern(window: Handle<Window>, width: u32, height: u32) caps [window] -> i64 {
    let mut pixels = bytes_new();
    for y in 0..cast<usize>(height) {
        let green = cast<u8>(y % 2) * 255;
        for x in 0..cast<usize>(width) {
            bytes_push(inout pixels, pattern_red(x));
            bytes_push(inout pixels, green);
            let mut blue = 0u8;
            if (x + y) % 3 == 0 { blue = 255; }
            bytes_push(inout pixels, blue);
            bytes_push(inout pixels, 0);
        }
    }
    return al_window_present(window, in pixels, width, height);
}
AL
e2e_start "$E2E_TMP/render.al" --paused --grant window
al tick "$E2E_ID" 1
assert_exit 0
xid=$(timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" find) || e2e_fail 'window did not appear'
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 0 320 240 || e2e_fail 'initial framebuffer pixels'

timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" resize "$xid" 400 320 || e2e_fail 'resize window'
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

al exec "$E2E_ID" 'assert al_window_present(state.window, in state.pixels, 0, 2) == -22; assert al_window_present(state.window, in state.pixels, 2, 0) == -22; assert al_window_present(state.window, in state.pixels, 4294967295, 4294967295) == -75; assert al_window_present(state.window, in state.pixels, 1073741824, 1) == -90; assert al_window_present(state.window, in state.pixels, 1, 1) == -22;'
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

# Small frames and a 129-pixel axis both go through the public import.
al exec "$E2E_ID" 'let mut pixels = bytes_new(); for _i in 0..4usize { bytes_push(inout pixels, 0); } assert al_window_present(state.window, in pixels, 1, 1) == 0;'
assert_exit 0
al exec "$E2E_ID" 'assert queue_pattern(state.window, 129, 3) == 0;'
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" pattern "$xid" 0 400 320 129 3 ||
    e2e_fail '129-pixel frame'
al tick "$E2E_ID" 1
assert_exit 0
timeout 8s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" check "$xid" 1 400 320 || e2e_fail 'small frame after 129-pixel submission'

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
oracle() {
    timeout 10s "$E2E_TMP/render-x11" "$DISPLAY" "$xvfb_pid" "$@"
}

open_native() {
    al exec "$E2E_ID" "state.window = al_window_open($1, $2); state.closed = false;"
    assert_exit 0
    xid=$(oracle find "$1" "$2") || e2e_fail "window did not open at ${1}x${2}: $(cat "$E2E_TMP/provider.log")"
}

queue_native() {
    al exec "$E2E_ID" "assert queue_pattern(state.window, $1, $2) == 0;" --deadline-ms 120000
    assert_exit 0
}

check_pattern() {
    oracle pattern "$xid" "$@" || e2e_fail "native pixel readback (phase, drawable, source) $*: $(cat "$E2E_TMP/provider.log")"
}

close_native() {
    al exec "$E2E_ID" 'assert al_window_close(state.window); state.closed = true;'
    assert_exit 0
}

open_native 3840 2160
queue_native 3840 2160
check_pattern 0 3840 2160 3840 2160
close_native

open_native 7680 4320
queue_native 7680 4320
check_pattern 0 7680 4320 7680 4320
native_pid=$(pgrep -P "$provider_pid" | sort -n | tail -1)
[ -n "$native_pid" ] || e2e_fail '8K window process missing'
oracle resize "$xid" 5003 2811 || e2e_fail 'resize 8K window'
check_pattern 0 5003 2811 7680 4320
oracle resize "$xid" 7680 4320 || e2e_fail 'restore 8K window dimensions'
check_pattern 0 7680 4320 7680 4320

cat >"$E2E_TMP/template.al" <<'AL'
patch render base #{{ir_hash}} {
    fn pattern_red(x: usize) -> u8 {
        return cast<u8>((x + 1) % 2) * 255;
    }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --probation-ticks 0
assert_exit 0
queue_native 7680 4320
check_pattern 1 7680 4320 7680 4320
kill -0 "$E2E_PID" && kill -0 "$native_pid" || e2e_fail 'host or display process changed during the live edit'
close_native

open_native 9001 257
queue_native 9001 257
check_pattern 1 9001 257 9001 257
# The source may exceed common GPU texture sizes even when the drawable is smaller.
queue_native 20001 257
check_pattern 1 9001 257 20001 257
close_native

# The request fits the cell's event fields but exceeds the X11 CreateWindow wire geometry.
al exec "$E2E_ID" 'state.window = al_window_open(65537, 32);'
assert_exit 0
for n in $(seq 100); do
    al exec "$E2E_ID" 'return al_window_next(state.window);' --returns i64
    assert_exit 0
    event=$(json_field "$AL_OUT" result.value) || e2e_fail 'missing backend event'
    [ "$event" != -11 ] && break
    sleep .05
done
[ "$event" = "$(((5 << 48) | (95 << 24)))" ] || e2e_fail "expected terminal ENOTSUP from X11, got $event"
al exec "$E2E_ID" 'assert al_window_next(state.window) == -32; assert al_window_close(state.window);'
assert_exit 0
e2e_stop "$E2E_ID"

# The provider validates packets independently of the trusted host bridge. These are the
# single-packet frames of protocol 1, which the provider refuses at the open with a terminal
# EPROTO event (protocol 2 frame checks: frame-transport.sh). The provider may close before the
# frame packet is sent (EPIPE) or with it unread (the next recv reports ECONNRESET once); the
# queued event is still read after either. Unread bytes in our send queue (SIOCOUTQ) tell a
# provider that never got to the packet (timeout) from one that consumed it and stayed silent.
python3 - "$AGENTLANG_WINDOW_SOCKET" 30 2>"$E2E_TMP/malformed.log" <<'PY' ||
import errno, fcntl, socket, struct, sys, termios, time
path, limit = sys.argv[1], float(sys.argv[2])
EPROTO_EVENT = (5, errno.EPROTO, 0)

def unread(sock):
    return struct.unpack('i', fcntl.ioctl(sock.fileno(), termios.TIOCOUTQ, bytes(4)))[0]

def check(packet):
    """Returns None, or (category, detail) with category timeout, provider or accepted."""
    deadline = time.monotonic() + limit
    events, errors, ended = [], [], False
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    try:
        sock.settimeout(limit)
        try:
            sock.connect(path)
            sock.sendall(struct.pack('=III', 0, 32, 32))
        except TimeoutError:
            return 'timeout', f'connect and open not accepted within {limit:g} s'
        except OSError as e:
            return 'provider', f'open failed: {e!r}'
        try:
            sock.sendall(packet)
        except (BrokenPipeError, ConnectionResetError) as e:
            errors.append(type(e).__name__)
        while len(errors) <= 3:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            sock.settimeout(remaining)
            try:
                data = sock.recv(256)
            except (BrokenPipeError, ConnectionResetError) as e:
                errors.append(type(e).__name__)
                continue
            except TimeoutError:
                break
            except OSError as e:
                return 'provider', f'recv failed: {e!r}, events {events}'
            if not data:
                ended = True
                break
            if len(data) != 12:
                return 'provider', f'malformed event {data[:16]!r}, events {events}'
            events.append(struct.unpack('=III', data))
        left = None if ended else unread(sock)
    finally:
        sock.close()
    state = f'events {events}, socket errors {errors}'
    if any(kind != 5 for kind, _, _ in events):
        return 'accepted', f'provider answered with window events: {state}'
    if ended:
        if events == [EPROTO_EVENT]:
            return None
        return 'provider', f'provider closed without a lone terminal EPROTO: {state}'
    if events:
        return 'provider', f'provider kept the connection open after its terminal event: {state}'
    if len(errors) > 3:
        return 'provider', f'repeated socket errors without end of stream: {state}'
    if left == 0:
        return 'accepted', f'provider consumed the packet and kept the connection open for {limit:g} s: {state}'
    return 'timeout', f'no response within {limit:g} s, {left} bytes still unread by the provider: {state}'

for packet in (b'\x06', struct.pack('=III', 6, 0, 2),
               struct.pack('=III', 6, 129, 1) + bytes(516),
               struct.pack('=III', 6, 2, 2) + bytes(15),
               struct.pack('=III', 6, 1, 1) + bytes(5)):
    failure = check(packet)
    if failure:
        category, detail = failure
        print(f'{category}: {packet[:16]!r}: {detail}', file=sys.stderr)
        sys.exit(1)
PY
{
    detail=$(cat "$E2E_TMP/malformed.log")
    case $detail in
        accepted:*) e2e_fail "malformed frame packet accepted${detail#accepted}";;
        timeout:*) e2e_fail "timed out waiting for the malformed-packet rejection${detail#timeout}";;
        provider:*) e2e_fail "window provider failed the malformed-packet check${detail#provider}";;
        *) e2e_fail "malformed-packet check failed: $detail";;
    esac
}

e2e_assert_clean
echo 'PASS render: native 4K, 8K and wide RGBA pixels, resize redraw, live edit, backend refusal, validation and backpressure'
