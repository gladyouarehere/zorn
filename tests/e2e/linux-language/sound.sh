#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/sound.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sound provider requires Linux'
command -v pkg-config >/dev/null && pkg-config --exists libpulse-simple || e2e_skip 'libpulse-simple development files required'
e2e_init
sound_pid=
sound_cleanup() {
    saved=$?
    trap - EXIT
    if [ -n "$sound_pid" ]; then kill "$sound_pid" 2>/dev/null || :; wait "$sound_pid" 2>/dev/null || :; fi
    (exit "$saved")
    e2e_cleanup
}
trap sound_cleanup EXIT
root=$(cd "$E2E_LIB/../../.." && pwd)
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags libpulse-simple) "$root/providers/sound/sound.c" \
    -o "$E2E_TMP/agentlang-sound" $(pkg-config --libs libpulse-simple) || e2e_fail 'build sound provider'
AGENTLANG_SOUND_SOCKET=$E2E_TMP/sound.sock
export AGENTLANG_SOUND_SOCKET
start_sound() {
    "$E2E_TMP/agentlang-sound" --capture "$1" >"$E2E_TMP/sound.log" 2>&1 &
    sound_pid=$!
    for n in 1 2 3 4 5 6 7 8 9 10; do
        [ -S "$AGENTLANG_SOUND_SOCKET" ] && break
        sleep .1
    done
    [ -S "$AGENTLANG_SOUND_SOCKET" ] || e2e_fail "provider did not start: $(cat "$E2E_TMP/sound.log")"
}
start_sound "$E2E_TMP/capture.pcm"

cat >"$E2E_TMP/sound.al" <<'AL'
struct SoundStream { unused: u8 }
extern "C" fn al_sound_open() caps [sound] -> Handle<SoundStream>;
extern "C" fn al_sound_write(h: Handle<SoundStream>, in pcm: Bytes, start: usize, count: usize) caps [sound] -> i64;
extern "C" fn al_sound_close(h: Handle<SoundStream>) caps [sound] -> bool;
struct SoundState { stream: Handle<SoundStream>, alias: Handle<SoundStream>, pcm: Bytes }
cell sound { state: SoundState; caps: [sound]; }
fn sound.init() caps [sound] -> SoundState {
    let mut pcm = bytes_new();
    for i in 0usize..8192usize { bytes_push(inout pcm, truncate<u8>(i)); }
    let h = al_sound_open();
    return SoundState { stream: h, alias: h, pcm: move pcm };
}
fn sound.step(inout s: SoundState, dt: f64) -> void {}
fn sound.send(in s: SoundState, start: usize, count: usize) caps [sound] -> i64 {
    return al_sound_write(s.stream, in s.pcm, start, count);
}
fn sound.close(in s: SoundState) caps [sound] -> bool { return al_sound_close(s.stream); }
fn sound.alias_closed(in s: SoundState) caps [sound] -> bool { return !al_sound_close(s.alias); }
fn sound.reopen(inout s: SoundState) caps [sound] -> i64 {
    al_sound_close(s.stream);
    s.stream = al_sound_open();
    return al_sound_write(s.stream, in s.pcm, 0usize, 0usize);
}
fn sound.fill(in s: SoundState) caps [sound] -> i64 {
    let mut result: i64 = 0;
    for i in 0usize..1000usize {
        result = al_sound_write(s.stream, in s.pcm, 0usize, 4096usize);
        if result < 0 { return result; }
    }
    return result;
}
AL

call_expect() {
    expected=$1; shift
    al call "$E2E_ID" "$@"
    assert_exit 0
    assert_field "$AL_OUT" result.value "$expected"
}

e2e_start "$E2E_TMP/sound.al" --paused --grant sound
call_expect 16 send 0 16
call_expect 0 send 8192 0
call_expect -22 send 8193 0
call_expect -22 send 0 3
call_expect -22 send 0 4097

# A failed probation closes the candidate's alias but must restore the live descriptor.
cat >"$E2E_TMP/template.al" <<'AL'
patch sound base #{{ir_hash}} {
    fn sound.step(inout s: SoundState, dt: f64) caps [sound] -> void {
        al_sound_close(s.stream);
        assert false;
    }
}
AL
e2e_template "$E2E_TMP/template.al" "$E2E_TMP/patch.al" "$E2E_ID"
al patch "$E2E_ID" "$E2E_TMP/patch.al" --snapshot full --probation-ticks 1
assert_exit 4
assert_field "$AL_OUT" error.code E_PROBATION_TRAP
assert_field "$AL_OUT" error.details.rolled_back true
call_expect 8 send 4 8
call_expect true close
call_expect -9 send 0 4
call_expect true alias_closed

python3 - "$E2E_TMP/capture.pcm" <<'PY' || e2e_fail 'captured PCM differs from generated frames'
import pathlib, sys, time
path = pathlib.Path(sys.argv[1])
expected = bytes(range(16)) + bytes(range(4, 12))
for _ in range(100):
    if path.exists() and path.read_bytes() == expected:
        break
    time.sleep(.02)
else:
    raise SystemExit(f'expected {expected.hex()}, got {path.read_bytes().hex() if path.exists() else "no data"}')
PY

# Killing the provider simulates device loss; a stale connection fails without SIGPIPE.
call_expect 0 reopen
kill "$sound_pid" || e2e_fail 'stop provider'
wait "$sound_pid" || :
sound_pid=
call_expect -32 send 0 4
call_expect -9 reopen

# A sink that never reads forces bounded, nonblocking backpressure.
python3 - "$AGENTLANG_SOUND_SOCKET" <<'PY' &
import socket, sys, time
s = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
s.bind(sys.argv[1])
s.listen(1)
c, _ = s.accept()
time.sleep(30)
PY
sound_pid=$!
for n in 1 2 3 4 5 6 7 8 9 10; do
    [ -S "$AGENTLANG_SOUND_SOCKET" ] && break
    sleep .1
done
[ -S "$AGENTLANG_SOUND_SOCKET" ] || e2e_fail 'stall sink did not start'
call_expect 0 reopen
call_expect -11 fill
call_expect true close

e2e_stop "$E2E_ID"
kill "$sound_pid" 2>/dev/null || :
wait "$sound_pid" 2>/dev/null || :
sound_pid=

# Keep all 16 worker slots occupied while the next connection is rejected.
# Use a fresh socket path because the stalled sink does not unlink its socket.
AGENTLANG_SOUND_SOCKET=$E2E_TMP/capacity.sock
start_sound "$E2E_TMP/capacity.pcm"
python3 - "$AGENTLANG_SOUND_SOCKET" "$E2E_TMP/capacity.pcm" <<'PY' || e2e_fail 'sound provider client limit'
from contextlib import ExitStack
import pathlib, socket, sys, time

address, capture = sys.argv[1:]
path = pathlib.Path(capture)
with ExitStack() as stack:
    def connect():
        client = stack.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET))
        client.settimeout(5)
        client.connect(address)
        return client

    clients = [connect() for _ in range(16)]
    excess = connect()
    try:
        if excess.recv(1) != b'':
            raise SystemExit('excess client did not receive EOF')
    except TimeoutError:
        raise SystemExit('excess client stayed connected at capacity')

    # Each admitted client can still send a frame after the rejection.
    frame = b'\x01\x02\x03\x04'
    for client in clients:
        client.sendall(frame)
    deadline = time.monotonic() + 5
    while not path.exists() or path.read_bytes() != frame * len(clients):
        if time.monotonic() >= deadline:
            raise SystemExit('did not capture a frame from every admitted client')
        time.sleep(.02)
PY

e2e_assert_clean
echo 'PASS sound: exact PCM frames, bounds, probation rollback, close, device loss, backpressure, client limit'
