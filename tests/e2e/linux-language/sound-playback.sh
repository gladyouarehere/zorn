#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/sound-playback.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'sound playback requires Linux'
for tool in dbus-run-session pipewire pipewire-pulse wireplumber pactl parec python3 pkg-config; do
    command -v "$tool" >/dev/null || e2e_skip "sound playback requires $tool"
done
pkg-config --exists libpulse-simple || e2e_skip 'libpulse-simple development files required'
if [ "${ZORN_SOUND_PRIVATE_SESSION:-}" != 1 ]; then
    export ZORN_SOUND_PRIVATE_SESSION=1
    exec dbus-run-session -- sh "$0"
fi

e2e_init
pipewire_pid= wireplumber_pid= pulse_pid= sound_pid=
sound_playback_cleanup() {
    saved=$?
    trap - EXIT
    for pid in "$sound_pid" "$pulse_pid" "$wireplumber_pid" "$pipewire_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap sound_playback_cleanup EXIT

wait_for() {
    pid=$1
    shift
    for n in $(seq 100); do
        "$@" && return 0
        kill -0 "$pid" 2>/dev/null || return 1
        sleep .05
    done
    return 1
}

audio_setup_fail() {
    e2e_fail "$1
pactl: $(tail -n 5 "$E2E_TMP/pactl.log")
pipewire: $(cat "$E2E_TMP/pipewire.log")
wireplumber: $(cat "$E2E_TMP/wireplumber.log")
pipewire-pulse: $(cat "$E2E_TMP/pulse.log")"
}

root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_provider sound
sound_provider=$E2E_PROVIDER
XDG_RUNTIME_DIR=$E2E_TMP/pw
XDG_CONFIG_HOME=$E2E_TMP/config
XDG_STATE_HOME=$E2E_TMP/state
XDG_CACHE_HOME=$E2E_TMP/cache
PIPEWIRE_RUNTIME_DIR=$XDG_RUNTIME_DIR
PIPEWIRE_REMOTE=pipewire-0
PULSE_SERVER=unix:$XDG_RUNTIME_DIR/pulse/native
ZORN_SOUND_SOCKET=$E2E_TMP/sound.sock
export XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_STATE_HOME XDG_CACHE_HOME
export PIPEWIRE_RUNTIME_DIR PIPEWIRE_REMOTE PULSE_SERVER ZORN_SOUND_SOCKET
mkdir -m 700 "$XDG_RUNTIME_DIR" || e2e_fail 'create private audio runtime'

pipewire >"$E2E_TMP/pipewire.log" 2>&1 &
pipewire_pid=$!
wait_for "$pipewire_pid" test -S "$XDG_RUNTIME_DIR/pipewire-0" || e2e_fail "PipeWire did not start: $(cat "$E2E_TMP/pipewire.log")"
# The policy-only profile links streams but does not open the machine's audio devices.
wireplumber -p policy >"$E2E_TMP/wireplumber.log" 2>&1 &
wireplumber_pid=$!
pipewire-pulse >"$E2E_TMP/pulse.log" 2>&1 &
pulse_pid=$!
wait_for "$pulse_pid" test -S "$XDG_RUNTIME_DIR/pulse/native" || e2e_fail "Pulse server did not start: $(cat "$E2E_TMP/pulse.log")"
pactl load-module module-null-sink sink_name=zorn_test >"$E2E_TMP/sink.id" 2>"$E2E_TMP/pactl.log" || audio_setup_fail 'create private audio sink'
wait_for "$wireplumber_pid" pactl set-default-sink zorn_test >>"$E2E_TMP/pactl.log" 2>&1 || audio_setup_fail 'select private audio sink'
"$sound_provider" >"$E2E_TMP/sound.log" 2>&1 &
sound_pid=$!
wait_for "$sound_pid" test -S "$ZORN_SOUND_SOCKET" || e2e_fail "sound provider did not start: $(cat "$E2E_TMP/sound.log")"

python3 - "$ZORN_SOUND_SOCKET" <<'PY' || e2e_fail 'sound was not played after an idle period'
import array
import os
import select
import socket
import subprocess
import sys
import time

monitor = subprocess.Popen(
    ['parec', '--device=zorn_test.monitor', '--raw', '--format=s16le',
     '--rate=48000', '--channels=2', '--latency-msec=30'],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
)

def wait_for_tone(threshold):
    end = time.monotonic() + 8
    remainder = b''
    while time.monotonic() < end:
        ready, _, _ = select.select([monitor.stdout], [], [], max(0, min(.2, end - time.monotonic())))
        if not ready:
            if monitor.poll() is not None:
                raise RuntimeError('sink monitor exited')
            continue
        data = remainder + os.read(monitor.stdout.fileno(), 65536)
        if not data:
            raise RuntimeError('sink monitor closed')
        remainder = data[len(data) & ~1:]
        samples = array.array('h')
        samples.frombytes(data[:len(data) & ~1])
        if any(abs(value) >= threshold for value in samples):
            return
    raise RuntimeError(f'no samples reached threshold {threshold}')

try:
    with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as stream:
        stream.connect(sys.argv[1])
        for _ in range(100):
            if subprocess.check_output(['pactl', 'list', 'short', 'sink-inputs']).strip():
                break
            time.sleep(.05)
        else:
            raise RuntimeError('provider did not open its Pulse stream')
        for high, threshold in ((8, 512), (32, 4096)):
            time.sleep(2)
            chunk = b''.join(bytes((0, high if i % 109 < 54 else 256 - high,
                                   0, high if i % 109 < 54 else 256 - high))
                             for i in range(1024))
            for _ in range(4):
                if stream.send(chunk) != len(chunk):
                    raise RuntimeError('short sound packet')
            wait_for_tone(threshold)
finally:
    monitor.terminate()
    monitor.wait(timeout=5)
PY

e2e_assert_clean
echo 'PASS sound playback: two distinct effects after idle on an isolated Pulse sink'
