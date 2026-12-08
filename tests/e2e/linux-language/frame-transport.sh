#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/frame-transport.sh
#
# Full-size frames across the window provider boundary (DESIGN §10.6.17, A89):
#   1. against the window provider build's frame-peer, which applies the provider's open and frame
#      checks and verifies every byte: native 4K and 8K payloads, budget refusal, backpressure
#      with a paused consumer and recovery, an interrupted copy, small frames, descriptor and
#      memory stability, rollback of a trial open, sender death, provider death and frames queued
#      before the consumer takes the open;
#   2. against the SDL provider on a private Xvfb display: 4K and 8K frames without a terminal
#      event, backpressure, stability, frames queued before the provider takes the open, and
#      protocol checks the provider makes on its own.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'the frame transport requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'frame transport acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 || e2e_skip 'SDL2 development files required'
e2e_init

xvfb_pid= provider_pid= peer_pid= stopped_pid=
frames_cleanup() {
    saved=$?
    trap - EXIT
    if [ -n "$stopped_pid" ]; then kill -CONT "$stopped_pid" 2>/dev/null || :; fi
    for pid in "$peer_pid" "$provider_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap frames_cleanup EXIT

nap() { python3 -c 'import time, sys; time.sleep(float(sys.argv[1]))' "$1"; }

# wait_until SECONDS COMMAND...: retries COMMAND every 50 ms.
wait_until() {
    limit=$(($1 * 20)); shift
    tries=0
    until "$@"; do
        tries=$((tries + 1))
        [ "$tries" -lt "$limit" ] || return 1
        nap .05
    done
}

root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_toolchain
# The provider build also produces the transport peer and unit checks, sanitized under make asan.
e2e_build_provider window
window_provider=$E2E_PROVIDER
provider_dir=$(dirname "$window_provider")
"$provider_dir/frame-test" || e2e_fail 'window frame unit checks'
peer=$provider_dir/frame-peer

fd_count() { ls "/proc/$1/fd" | wc -l; }
arena_maps() { grep -c zorn-window-frames "/proc/$1/maps" || :; }
rss_kib() { awk '$1 == "VmRSS:" { print $2 }' "/proc/$1/status"; }

# arena PID: "seq done allocated_bytes capacity" of each window arena the process holds.
cat >"$E2E_TMP/arena.py" <<'ARENA'
import mmap, os, struct, sys
pid = sys.argv[1]
for name in sorted(os.listdir(f"/proc/{pid}/fd"), key=int):
    path = f"/proc/{pid}/fd/{name}"
    try:
        if "zorn-window-frames" not in os.readlink(path):
            continue
        fd = os.open(path, os.O_RDONLY)
    except OSError:
        continue
    try:
        st = os.fstat(fd)
        with mmap.mmap(fd, 65536, prot=mmap.PROT_READ) as m:
            seq, = struct.unpack_from("<Q", m, 16)
            done, = struct.unpack_from("<Q", m, 576)
        print(seq, done, st.st_blocks * 512, st.st_size - 65536)
    finally:
        os.close(fd)
ARENA
arena() { python3 -IB "$E2E_TMP/arena.py" "$1"; }
# drained PID: every queued frame of the process's only window was consumed.
drained() { arena "$1" | awk 'NR == 1 && $1 == $2 { ok = 1 } END { exit !ok }'; }

cat >"$E2E_TMP/frames.zorn" <<'PROGRAM'
struct Window { unused: u8 }
extern "C" fn zorn_window_open(width: u32, height: u32) caps [window] -> Handle<Window>;
extern "C" fn zorn_window_next(h: Handle<Window>) caps [window] -> i64;
extern "C" fn zorn_window_present(h: Handle<Window>, in pixels: Bytes, width: u32, height: u32) caps [window] -> i64;
extern "C" fn zorn_window_close(h: Handle<Window>) caps [window] -> bool;

struct Frames { window: Handle<Window>, pixels: Bytes, width: u32, height: u32, sent: u64, last: i64 }
cell frames { state: Frames; caps: [window]; }

// The first and last four bytes hold the cell's frame number; byte i of the rest is i % 251.
fn stamp(inout p: Bytes, number: u64) -> void {
    let n = bytes_len(in p);
    for i in 0..4usize {
        let b = truncate<u8>(number >> cast<u32>(8 * i));
        bytes_set(inout p, i, b);
        bytes_set(inout p, n - 4 + i, b);
    }
}

fn fill(inout s: Frames, width: u32, height: u32) -> void {
    bytes_clear(inout s.pixels);
    let n = cast<usize>(width) * cast<usize>(height) * 4;
    for i in 0..n { bytes_push(inout s.pixels, truncate<u8>(i % 251)); }
    s.width = width;
    s.height = height;
    stamp(inout s.pixels, s.sent + 1);
}

fn present(inout s: Frames) caps [window] -> i64 {
    let r = zorn_window_present(s.window, in s.pixels, s.width, s.height);
    s.last = r;
    if r == 0 {
        s.sent = s.sent + 1;
        stamp(inout s.pixels, s.sent + 1);
    }
    return r;
}

// Queues count frames, retrying while the transport is full.
fn send(inout s: Frames, count: u64) caps [window] -> void {
    let mut ok = 0u64;
    let mut tries = 0u64;
    while ok < count {
        assert tries < 50000000;
        let r = present(inout s);
        if r == 0 { ok = ok + 1; } else { assert r == -11; }
        tries = tries + 1;
    }
}

// Queues frames until the transport refuses one; returns how many it took.
fn until_full(inout s: Frames) caps [window] -> u64 {
    let mut ok = 0u64;
    while present(inout s) == 0 {
        ok = ok + 1;
        assert ok <= 64;
    }
    assert s.last == -11;
    return ok;
}

// The first queued terminal event (kind 5), -32 after a disconnection without one, else 0.
fn terminal(inout s: Frames) caps [window] -> i64 {
    let mut e = zorn_window_next(s.window);
    while e != -11 {
        if e == -32 { return e; }
        if e / 281474976710656 == 5 { return e; }
        assert e > 0;
        e = zorn_window_next(s.window);
    }
    return 0;
}

fn frames.init() caps [window] -> Frames {
    return Frames { window: zorn_window_open(320, 200), pixels: bytes_new(), width: 0, height: 0, sent: 0, last: 0 };
}

fn frames.step(inout s: Frames, dt: f64) caps [window] -> void {
    if dt < 0.0 { present(inout s); }
}

fn frames.destroy(inout s: Frames) caps [window] -> void {
    zorn_window_close(s.window);
}
PROGRAM

# do ID STATEMENTS [DEADLINE_MS]: an exec that must succeed.
do_exec() {
    zr exec "$1" "$2" --deadline-ms "${3:-240000}"
    [ "$ZORN_RC" -eq 0 ] || e2e_fail "exec $2: $ZORN_OUT $ZORN_ERR"
}

# ---- 1. Against the transport peer ---------------------------------------------------------------
peer_log=$E2E_TMP/peer.log
start_peer() {
    rm -f "$E2E_TMP/peer.sock"
    "$peer" "$E2E_TMP/peer.sock" >>"$peer_log" 2>&1 &
    peer_pid=$!
    wait_until 10 test -S "$E2E_TMP/peer.sock" || e2e_fail "transport peer did not start: $(cat "$peer_log")"
}
: >"$peer_log"
start_peer
ZORN_WINDOW_SOCKET=$E2E_TMP/peer.sock
export ZORN_WINDOW_SOCKET

# The expected peer log: lines "open W H CAPACITY", "frame W H STAMP" (in order, ok, with
# consecutive transport sequence numbers per connection), "closed" and "refused ERRNO".
expected=$E2E_TMP/expected.log
: >"$expected"
expect() { printf '%s\n' "$@" >>"$expected"; }
expect_frames() { # W H FIRST LAST
    n=$3
    while [ "$n" -le "$4" ]; do expect "frame $1 $2 $n"; n=$((n + 1)); done
}
peer_matches() {
    python3 -IB - "$peer_log" "$expected" <<'CHECK'
import sys
actual = [line.split() for line in open(sys.argv[1]) if line.strip()]
want = [line.split() for line in open(sys.argv[2]) if line.strip()]
if len(actual) != len(want):
    sys.exit(1)
seq = 0
for got, exp in zip(actual, want):
    if got[0] == "frame":
        seq += 1
        # frame SEQ W H STAMP HASH ok
        if exp[0] != "frame" or got[6] != "ok" or int(got[1]) != seq or got[2:5] != exp[1:4]:
            sys.exit(f"peer line {' '.join(got)}, expected {' '.join(exp)} as frame {seq}")
    else:
        if got != exp:
            sys.exit(f"peer line {' '.join(got)}, expected {' '.join(exp)}")
        seq = 0
CHECK
}
wait_peer() {
    wait_until 120 peer_matches 2>/dev/null ||
        { peer_matches; e2e_fail "peer log differs: $(tail -5 "$peer_log") (expected $(tail -3 "$expected"))"; }
}

# A per-window budget a little above one 8K frame: four 4K frames fit, the fifth waits.
ZORN_WINDOW_FRAME_BUDGET=140000000 e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
main_id=$E2E_ID main_pid=$E2E_PID
expect "open 320 200 140050432"
wait_peer

do_exec "$main_id" 'fill(inout state, 3840, 2160); send(inout state, 3);'
expect_frames 3840 2160 1 3
do_exec "$main_id" 'fill(inout state, 7680, 4320); send(inout state, 2);'
expect_frames 7680 4320 4 5
wait_peer
[ "$(arena_maps "$main_pid")" -eq 0 ] || e2e_fail 'the host kept an arena mapping after present returned'

# A cooperative interruption during the copy publishes nothing and releases the reservation.
wait_until 60 drained "$main_pid" || e2e_fail 'peer did not consume the 8K frames'
zr exec "$main_id" 'present(inout state);' --deadline-ms 1
assert_exit 4
assert_field "$ZORN_OUT" error.code E_EXEC_TIMEOUT
assert_field "$ZORN_OUT" error.details.restored true
do_exec "$main_id" 'send(inout state, 1);'
expect_frames 7680 4320 6 6
wait_peer

# A paused consumer: exactly as many whole 4K frames queue as the budget holds, then -EAGAIN
# without a partial frame; frames continue in order once it resumes.
do_exec "$main_id" 'fill(inout state, 3840, 2160);'
wait_until 60 drained "$main_pid" || e2e_fail 'peer did not drain before the pause'
kill -STOP "$peer_pid" && stopped_pid=$peer_pid
do_exec "$main_id" 'assert until_full(inout state) == 4; assert present(inout state) == -11; assert present(inout state) == -11;'
arena "$main_pid" | awk '$1 - $2 == 4 { ok = 1 } END { exit !ok }' || e2e_fail "queued frames: $(arena "$main_pid")"
kill -CONT "$peer_pid" && stopped_pid=
do_exec "$main_id" 'send(inout state, 1);'
expect_frames 3840 2160 7 11
wait_peer

# Small frames keep working, and repeated frames leave descriptors, mappings and memory stable.
host_fds=$(fd_count "$main_pid") peer_fds=$(fd_count "$peer_pid")
do_exec "$main_id" 'fill(inout state, 2, 2); send(inout state, 64); fill(inout state, 3840, 2160); send(inout state, 8);'
expect_frames 2 2 12 75
expect_frames 3840 2160 76 83
wait_peer
rss=$(rss_kib "$main_pid")
do_exec "$main_id" 'send(inout state, 24);'
expect_frames 3840 2160 84 107
wait_peer
[ "$(fd_count "$main_pid")" -eq "$host_fds" ] || e2e_fail "host descriptors changed: $host_fds -> $(fd_count "$main_pid")"
[ "$(fd_count "$peer_pid")" -eq "$peer_fds" ] || e2e_fail "peer descriptors changed: $peer_fds -> $(fd_count "$peer_pid")"
[ "$(arena_maps "$main_pid")" -eq 0 ] || e2e_fail 'the host kept an arena mapping'
[ "$(rss_kib "$main_pid")" -le $((rss + 16384)) ] || e2e_fail "host memory grew from $rss KiB to $(rss_kib "$main_pid") KiB"
arena "$main_pid" | awk '$3 <= $4 { ok = 1 } END { exit !ok }' || e2e_fail "arena exceeded its budget: $(arena "$main_pid")"

# Rollback of a trial open releases both of its descriptors; the peer sees the queued open later.
host_fds=$(fd_count "$main_pid")
zr exec "$main_id" 'let w = zorn_window_open(320, 200); assert false;'
assert_exit 4
assert_field "$ZORN_OUT" error.details.restored true
[ "$(fd_count "$main_pid")" -eq "$host_fds" ] || e2e_fail 'rollback of a trial open kept descriptors'

# Sender death with frames queued: the peer still consumes what was queued, then the
# connection's resources go away with it.
wait_until 60 drained "$main_pid" || e2e_fail 'peer did not drain before the sender died'
peer_fds=$(fd_count "$peer_pid")
kill -STOP "$peer_pid" && stopped_pid=$peer_pid
do_exec "$main_id" 'send(inout state, 2);'
kill -9 "$main_pid" || e2e_fail 'kill host'
wait_until 10 sh -c "! kill -0 $main_pid 2>/dev/null" || e2e_fail 'host survived SIGKILL'
zr list
kill -CONT "$peer_pid" && stopped_pid=
expect_frames 3840 2160 108 109
expect closed "open 320 200 140050432" closed
wait_peer
[ "$(fd_count "$peer_pid")" -eq "$((peer_fds - 1))" ] || e2e_fail "peer kept descriptors: $(ls -l "/proc/$peer_pid/fd")"
[ "$(arena_maps "$peer_pid")" -eq 0 ] || e2e_fail 'peer kept an arena mapping after the sender died'

# Provider death: presents report -EPIPE, close releases the handle, and a new window works.
ZORN_WINDOW_FRAME_BUDGET=140000000 e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
second_id=$E2E_ID second_pid=$E2E_PID
expect "open 320 200 140050432"
do_exec "$second_id" 'fill(inout state, 3840, 2160); send(inout state, 1);'
expect_frames 3840 2160 1 1
wait_peer
kill -9 "$peer_pid"
wait "$peer_pid" 2>/dev/null
peer_pid=
do_exec "$second_id" 'assert present(inout state) == -32; assert terminal(inout state) == -32; assert zorn_window_close(state.window); assert zorn_window_present(state.window, in state.pixels, 3840, 2160) == -9;'
closed_fds=$(fd_count "$second_pid")
: >"$peer_log"
: >"$expected"
start_peer
do_exec "$second_id" 'state.window = zorn_window_open(640, 360); send(inout state, 2);'
expect "open 640 360 140050432"
expect_frames 3840 2160 2 3
wait_peer
[ "$(fd_count "$second_pid")" -eq "$((closed_fds + 2))" ] || e2e_fail 'a window holds other than its socket and arena'
do_exec "$second_id" 'assert zorn_window_close(state.window);'
[ "$(fd_count "$second_pid")" -eq "$closed_fds" ] || e2e_fail 'close did not release the window descriptors'
expect closed
wait_peer
e2e_stop "$second_id"

# Opening is asynchronous (§10.6.16): the host presents without waiting for the provider to take
# the open. With the consumer stopped until after three frames are queued, it accepts the open and
# consumes the queued frames in order from the first.
kill -STOP "$peer_pid" && stopped_pid=$peer_pid
ZORN_WINDOW_FRAME_BUDGET=67108864 e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
do_exec "$E2E_ID" 'fill(inout state, 64, 48); send(inout state, 3);'
arena "$E2E_PID" | awk 'NR == 1 && $1 == 3 && $2 == 0 { ok = 1 } END { exit !ok }' ||
    e2e_fail "frames were not queued before the open was taken: $(arena "$E2E_PID")"
kill -CONT "$peer_pid" && stopped_pid=
expect "open 320 200 67108864"
expect_frames 64 48 1 3
wait_peer
e2e_stop "$E2E_ID"
expect closed
wait_peer

# A frame larger than the whole configured budget is refused before anything is queued.
ZORN_WINDOW_FRAME_BUDGET=67108864 e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
expect "open 320 200 67108864"
do_exec "$E2E_ID" 'fill(inout state, 7680, 4320); assert present(inout state) == -28; fill(inout state, 3840, 2160); send(inout state, 1);'
expect_frames 3840 2160 1 1
wait_peer
e2e_stop "$E2E_ID"
expect closed
wait_peer
kill "$peer_pid"
wait "$peer_pid" 2>/dev/null
peer_pid=

# ---- 2. Against the SDL provider on a private display --------------------------------------------
. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
ZORN_WINDOW_SOCKET=$E2E_TMP/window.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY ZORN_WINDOW_SOCKET
"$window_provider" >"$E2E_TMP/provider.log" 2>&1 &
provider_pid=$!
wait_until 10 test -S "$ZORN_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/provider.log")"

e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
host_pid=$E2E_PID
wait_until 10 sh -c "pgrep -P $provider_pid >/dev/null" || e2e_fail 'no window process'
child=$(pgrep -P "$provider_pid")
do_exec "$E2E_ID" 'fill(inout state, 3840, 2160); send(inout state, 3); assert terminal(inout state) == 0;'
do_exec "$E2E_ID" 'fill(inout state, 7680, 4320); send(inout state, 2);'
wait_until 60 drained "$host_pid" || e2e_fail "provider did not consume the 8K frames: $(arena "$host_pid")"
do_exec "$E2E_ID" 'assert terminal(inout state) == 0;'
kill -0 "$child" || e2e_fail 'window process ended'

# Backpressure from a stopped display process, then recovery.
do_exec "$E2E_ID" 'fill(inout state, 3840, 2160);'
wait_until 60 drained "$host_pid" || e2e_fail 'provider did not drain before the pause'
kill -STOP "$child" && stopped_pid=$child
do_exec "$E2E_ID" 'assert until_full(inout state) == 8; assert present(inout state) == -11;'
kill -CONT "$child" && stopped_pid=
do_exec "$E2E_ID" 'send(inout state, 1);'
wait_until 60 drained "$host_pid" || e2e_fail 'provider did not recover after the pause'

# Repeated frames leave both processes' descriptors and mappings stable.
host_fds=$(fd_count "$host_pid") child_fds=$(fd_count "$child") child_maps=$(wc -l <"/proc/$child/maps")
do_exec "$E2E_ID" 'send(inout state, 24); fill(inout state, 2, 2); send(inout state, 64); assert terminal(inout state) == 0;'
wait_until 60 drained "$host_pid" || e2e_fail 'provider did not drain the repeated frames'
[ "$(fd_count "$host_pid")" -eq "$host_fds" ] || e2e_fail 'host descriptors changed with the provider'
[ "$(fd_count "$child")" -eq "$child_fds" ] || e2e_fail 'window process descriptors changed'
[ "$(wc -l <"/proc/$child/maps")" -le $((child_maps + 8)) ] || e2e_fail 'window process mappings grew'
e2e_stop "$E2E_ID"
wait_until 10 sh -c "! kill -0 $child 2>/dev/null" || e2e_fail 'window process outlived its connection'

# The display process, too, accepts an open whose arena already holds frames the host queued
# before the open was taken, and shows them.
kill -STOP "$provider_pid" && stopped_pid=$provider_pid
e2e_start "$E2E_TMP/frames.zorn" --paused --grant window
host_pid=$E2E_PID
do_exec "$E2E_ID" 'fill(inout state, 64, 48); send(inout state, 3);'
arena "$host_pid" | awk 'NR == 1 && $1 == 3 && $2 == 0 { ok = 1 } END { exit !ok }' ||
    e2e_fail "frames were not queued before the provider took the open: $(arena "$host_pid")"
kill -CONT "$provider_pid" && stopped_pid=
wait_until 60 drained "$host_pid" || e2e_fail "provider did not consume frames queued before the open: $(arena "$host_pid")"
do_exec "$E2E_ID" 'assert terminal(inout state) == 0;'
wait_until 10 sh -c "pgrep -P $provider_pid >/dev/null" || e2e_fail 'no window process after a delayed open'
child=$(pgrep -P "$provider_pid")
e2e_stop "$E2E_ID"
wait_until 10 sh -c "! kill -0 $child 2>/dev/null" || e2e_fail 'window process outlived its connection'

# The provider checks the protocol itself: a foreign or malformed open or frame ends the
# connection with a terminal EPROTO event, an oversized arena with ENOSPC; a valid frame is
# consumed and its space returned.
python3 -IB - "$ZORN_WINDOW_SOCKET" <<'PROTOCOL' || e2e_fail 'provider protocol checks'
import errno, fcntl, mmap, os, socket, struct, sys, time

HEADER, ALIGN, MAGIC, PROTOCOL = 65536, 65536, 0x4657525A, 3

def arena(capacity, seal=True, magic=MAGIC, seq=0, done=0):
    fd = os.memfd_create("test-arena", os.MFD_CLOEXEC | os.MFD_ALLOW_SEALING)
    os.ftruncate(fd, HEADER + capacity)
    os.pwrite(fd, struct.pack("<IIQQ", magic, PROTOCOL, capacity, seq), 0)
    os.pwrite(fd, struct.pack("<Q", done), 576)
    if seal:
        fcntl.fcntl(fd, fcntl.F_ADD_SEALS, fcntl.F_SEAL_SEAL | fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW)
    return fd

def connect():
    s = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    s.settimeout(20)
    s.connect(sys.argv[1])
    return s

def opened(fd=None, request=None):
    s = connect()
    request = request or struct.pack("=IIII", 0, 64, 64, PROTOCOL)
    if fd is None:
        s.sendall(request)
    else:
        socket.send_fds(s, [request], [fd])
    return s

def terminal(s):
    while True:
        data = s.recv(64)
        if not data:
            return None
        kind, a, b = struct.unpack("=III", data)
        if kind == 5:
            assert not s.recv(64), "connection continued after a terminal event"
            return a

def frame(seq=1, offset=0, w=2, h=2, stride=None, length=None, type_=6):
    stride = w * 4 if stride is None else stride
    length = h * stride if length is None else length
    return struct.pack("=IIIIQQQ", type_, w, h, stride, seq, offset, length)

def refused(s, want, label):
    got = terminal(s)
    s.close()
    if got != want:
        sys.exit(f"{label}: terminal errno {got}, expected {want}")

refused(opened(request=struct.pack("=III", 0, 64, 64)), errno.EPROTO, "protocol 1 open")
refused(opened(), errno.EPROTO, "open without arena")
refused(opened(arena(ALIGN, seal=False)), errno.EPROTO, "unsealed arena")
refused(opened(arena(ALIGN, magic=0)), errno.EPROTO, "foreign arena header")
refused(opened(arena(ALIGN), struct.pack("=IIII", 0, 64, 64, 2)), errno.EPROTO, "protocol 2 open")
refused(opened(arena(5 << 30)), errno.ENOSPC, "arena over the provider budget")
refused(opened(arena(ALIGN, seq=1, done=1)), errno.EPROTO, "arena with a frame already consumed")
refused(opened(arena(ALIGN, seq=33)), errno.EPROTO, "arena with more queued frames than slots")
for label, message in (("skipped sequence", frame(seq=2)),
                       ("offset past the ring", frame(offset=ALIGN)),
                       ("unaligned offset", frame(offset=4096)),
                       ("stride mismatch", frame(stride=12)),
                       ("length mismatch", frame(length=12)),
                       ("zero width", frame(w=0)),
                       ("open as frame", frame(type_=0)),
                       ("oversized message", frame() + b"\0"),
                       ("relative mode outside bool", struct.pack("=II", 7, 2)),
                       ("short relative command", struct.pack("=I", 7)),
                       ("short message", frame()[:39])):
    s = opened(arena(ALIGN))
    s.sendall(message)
    refused(s, errno.EPROTO, label)
s = opened(arena(ALIGN))
socket.send_fds(s, [frame()], [os.memfd_create("extra")])
refused(s, errno.EPROTO, "frame with a descriptor")
s = opened(arena(ALIGN))
socket.send_fds(s, [struct.pack("=II", 7, 1)], [os.memfd_create("extra")])
refused(s, errno.EPROTO, "relative command with a descriptor")

# Frames queued with the open, before the provider takes it, are consumed in order.
fd = arena(2 * ALIGN, seq=2)
s = opened(fd)
s.sendall(frame())
s.sendall(frame(seq=2, offset=ALIGN))
m = mmap.mmap(fd, HEADER)
deadline = time.monotonic() + 20
while struct.unpack_from("<Q", m, 576)[0] != 2:
    if time.monotonic() > deadline:
        sys.exit("frames queued with the open were not consumed")
    time.sleep(0.02)
m.close()
s.close()

fd = arena(ALIGN)
s = opened(fd)
os.pwrite(fd, bytes([255, 0, 0, 255] * 4), HEADER)
s.sendall(frame())
m = mmap.mmap(fd, HEADER)
deadline = time.monotonic() + 20
while struct.unpack_from("<Q", m, 576)[0] != 1:
    if time.monotonic() > deadline:
        sys.exit("valid frame was not consumed")
    time.sleep(0.02)
s.sendall(frame(seq=2))
deadline = time.monotonic() + 20
while struct.unpack_from("<Q", m, 576)[0] != 2:
    if time.monotonic() > deadline:
        sys.exit("reused ring space was not consumed")
    time.sleep(0.02)
s.close()
PROTOCOL
kill -0 "$provider_pid" || e2e_fail 'provider exited after protocol checks'

e2e_assert_clean
echo 'PASS frame-transport: 4K/8K payloads verified byte for byte, budget refusal, backpressure and recovery, interrupted copy, small frames, descriptor and memory stability, rollback, sender and provider death, frames queued before the open is taken, provider protocol checks'
