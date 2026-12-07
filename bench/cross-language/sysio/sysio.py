"""Python reference for the sysio benchmark; protocol in README.md.

CPython 3 standard library only. Run as `python3 -IB sysio.py MODE ...`.
"""
import itertools
import json
import os
import select
import socket
import subprocess
import sys
import time

CHUNK = 65536
PERIOD = 251
LINE_LIMIT = 1 << 20
# type_hash of u8, identical in every agentlang program (DESIGN.md §8.7).
U8_TYPE_HASH = "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe"


def die(message):
    sys.stderr.write(f"sysio-py: {message}\n")
    sys.stderr.flush()
    sys.exit(1)


def parse_u64(text):
    if not text.isdigit() or not text.isascii():
        die(f"invalid number: {text}")
    value = int(text)
    if value >= 1 << 64:
        die(f"invalid number: {text}")
    return value


# ---- control channel ------------------------------------------------------

def say(line):
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


def await_go():
    say("READY")
    line = sys.stdin.readline()
    if line.rstrip("\n") != "go":
        die("expected go")


def await_exit():
    for line in sys.stdin:
        if line.rstrip("\n") == "exit":
            return


class Control:
    """Line-splits stdin read with os.read so it can share a poll loop."""

    def __init__(self):
        self.buf = b""

    def read(self):
        """Returns (lines, open); open is False on EOF."""
        if len(self.buf) >= 256:
            die("control line too long")
        try:
            data = os.read(0, 256 - len(self.buf))
        except (BlockingIOError, InterruptedError):
            return [], True
        self.buf += data
        *lines, self.buf = self.buf.split(b"\n")
        return [line.decode("utf-8", "replace") for line in lines], bool(data)


# ---- children -------------------------------------------------------------

def start_child(path, *args):
    return subprocess.Popen([path, *args], executable=path, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, env={}, close_fds=True, bufsize=0)


def reap(p):
    code = p.wait()
    for stream in (p.stdin, p.stdout, p.stderr):
        if stream is not None and not stream.closed:
            stream.close()
    if code < 0:
        die("child terminated by a signal")
    return code


def spawn_mode(path, count, inflight, rounds):
    if not 1 <= inflight <= 64:
        die("INFLIGHT must be 1..64")
    results = []
    await_go()
    for _ in range(rounds):
        queue = []  # FIFO of (Popen, expected)
        head = 0
        exit_sum = 0
        i = 0
        start = time.monotonic_ns()
        while i < count or head < len(queue):
            if i < count and len(queue) - head < inflight:
                expected = i % 251
                p = start_child(path, "exit", str(expected))
                p.stdin.close()
                queue.append((p, expected))
                i += 1
                continue
            p, expected = queue[head]
            queue[head] = None
            head += 1
            code = reap(p)
            if code != expected:
                die(f"child exited {code}, expected {expected}")
            exit_sum += code
        elapsed = time.monotonic_ns() - start
        results.append({"count": count, "exit_sum": exit_sum, "elapsed_ns": elapsed})
    say(json.dumps({"rounds": results}, separators=(",", ":")))
    await_exit()


def pipe_mode(path, write_side, size, rounds):
    pattern = bytes((i * 167 + 13) % PERIOD for i in range(CHUNK + PERIOD))
    pattern_view = memoryview(pattern)
    buf = bytearray(CHUNK)
    buf_view = memoryview(buf)
    accumulate = itertools.accumulate
    results = []
    await_go()
    for _ in range(rounds):
        count = s1 = s2 = 0
        start = time.monotonic_ns()
        if not write_side:
            p = start_child(path, "source", str(size))
            p.stdin.close()
            out = p.stdout
            while True:
                r = out.readinto(buf)
                if not r:
                    break
                chunk = buf_view[:r] if r < CHUNK else buf
                # Per byte: s1 += b; s2 += s1. Over a chunk of n bytes this adds
                # n copies of the incoming s1 plus every prefix sum of the chunk.
                s2 += r * s1 + sum(accumulate(chunk))
                s1 += sum(chunk)
                count += r
            if reap(p) != 0:
                die("source failed")
        else:
            p = start_child(path, "sink")
            fd = p.stdin.fileno()
            sent = 0
            while sent < size:
                n = min(size - sent, CHUNK)
                off = sent % PERIOD
                try:
                    w = os.write(fd, pattern_view[off:off + n])
                except InterruptedError:
                    continue
                if w <= 0:
                    die("write: no progress")
                sent += w
            p.stdin.close()
            reply = b""
            while True:
                data = p.stdout.read(128)
                if not data:
                    break
                reply += data
                if len(reply) > 127:
                    die("sink reply too long")
            fields = reply.split(b" ")
            if not reply.endswith(b"\n") or len(fields) != 3 or \
                    not all(f.strip().isdigit() for f in fields) or reply.count(b"\n") != 1:
                die(f"bad sink reply {reply!r}")
            count, s1, s2 = (int(f) for f in fields)
            if reap(p) != 0:
                die("sink failed")
        elapsed = time.monotonic_ns() - start
        results.append({"bytes": count, "s1": s1, "s2": s2, "elapsed_ns": elapsed})
    say(json.dumps({"rounds": results}, separators=(",", ":")))
    await_exit()


# ---- servers --------------------------------------------------------------

POLLIN = select.POLLIN
POLLOUT = select.POLLOUT


class Conn:
    __slots__ = ("sock", "inbuf", "out")

    def __init__(self, sock):
        self.sock = sock
        self.inbuf = b""
        self.out = None  # memoryview of unsent bytes, or None


def accept_all(listener, poller, conns):
    accepted = 0
    while True:
        try:
            sock, _ = listener.accept()
        except InterruptedError:
            continue
        except ConnectionAbortedError:
            continue
        except BlockingIOError:
            return accepted
        sock.setblocking(False)
        conns[sock.fileno()] = Conn(sock)
        poller.register(sock.fileno(), POLLIN)
        accepted += 1


def drop(conn, poller, conns):
    fd = conn.sock.fileno()
    poller.unregister(fd)
    del conns[fd]
    conn.sock.close()


def flush_out(conn, poller):
    """Sends pending output (POLLOUT is armed). Returns False when the connection must be dropped."""
    out = conn.out
    while out:
        try:
            w = conn.sock.send(out)
        except InterruptedError:
            continue
        except BlockingIOError:
            conn.out = out
            return True
        except OSError:
            return False
        out = out[w:]
    conn.out = None
    poller.modify(conn.sock.fileno(), POLLIN)
    return True


def send_fresh(conn, out, poller):
    """Sends a fresh reply on a POLLIN-registered connection with nothing pending.

    Arms POLLOUT on a short write; returns False when the connection must be dropped.
    """
    while out:
        try:
            w = conn.sock.send(out)
        except InterruptedError:
            continue
        except BlockingIOError:
            conn.out = out
            poller.modify(conn.sock.fileno(), POLLOUT)
            return True
        except OSError:
            return False
        out = out[w:]
    return True


def serve(listener, on_readable, on_command):
    """Poll loop shared by fanin and rpc. Returns when stdin says exit or ends."""
    poller = select.poll()
    poller.register(0, POLLIN)
    poller.register(listener.fileno(), POLLIN)
    listen_fd = listener.fileno()
    conns = {}
    control = Control()
    accepted = 0
    running = True
    while running:
        try:
            events = poller.poll()
        except InterruptedError:
            continue
        stdin_ready = listener_ready = False
        for fd, _ in events:
            if fd == 0:
                stdin_ready = True
                continue
            if fd == listen_fd:
                listener_ready = True
                continue
            conn = conns.get(fd)
            if conn is None:
                continue
            keep = flush_out(conn, poller) if conn.out is not None else on_readable(conn, poller)
            if not keep:
                drop(conn, poller, conns)
        if listener_ready:
            accepted += accept_all(listener, poller, conns)
        if stdin_ready:
            lines, still_open = control.read()
            for line in lines:
                if line == "exit":
                    still_open = False
                else:
                    on_command(line, accepted)
            running = still_open
    for conn in list(conns.values()):
        drop(conn, poller, conns)
    poller.unregister(0)
    poller.unregister(listen_fd)
    listener.close()


def fanin_mode():
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setblocking(False)
    listener.bind(("127.0.0.1", 0))
    listener.listen(1024)
    say(f"READY {listener.getsockname()[1]}")
    echoed = 0

    def on_readable(conn, poller):
        nonlocal echoed
        try:
            data = conn.sock.recv(CHUNK)
        except (BlockingIOError, InterruptedError):
            return True
        except OSError:
            return False
        if not data:
            return False
        echoed += len(data)
        return send_fresh(conn, memoryview(data), poller)

    def on_command(line, accepted):
        if line == "stats":
            say(json.dumps({"connections": accepted, "bytes": echoed}, separators=(",", ":")))
        else:
            die(f"unknown command: {line}")

    serve(listener, on_readable, on_command)


def rpc_reply(line, pid):
    try:
        req = json.loads(line)
        if not isinstance(req, dict):
            raise ValueError
        v, rid, method, params = req["v"], req["id"], req["method"], req["params"]
        if type(v) is not int or v != 1 or not isinstance(rid, str) or not isinstance(method, str) or \
                not isinstance(params, dict):
            raise ValueError
        path = params.get("path")
        if path is not None and not isinstance(path, str):
            raise ValueError
    except (ValueError, KeyError, UnicodeDecodeError, RecursionError):
        reply = {"v": 1, "id": None, "ok": False,
                 "error": {"code": "E_BAD_REQUEST", "message": "invalid request"}}
    else:
        if method == "ping":
            reply = {"v": 1, "id": rid, "ok": True,
                     "result": {"pid": pid, "cell_name": "sysio", "status": "running",
                                "step_running_ms": 0, "queued": 0}}
        elif method == "state":
            if path == "mode":
                reply = {"v": 1, "id": rid, "ok": True,
                         "result": {"type": "u8", "type_hash": U8_TYPE_HASH, "value": 4, "truncated": False}}
            else:
                reply = {"v": 1, "id": rid, "ok": False,
                         "error": {"code": "E_PATH_INVALID", "message": "unknown path"}}
        else:
            reply = {"v": 1, "id": rid, "ok": False,
                     "error": {"code": "E_UNKNOWN_METHOD", "message": "unknown method"}}
    return json.dumps(reply, separators=(",", ":")).encode() + b"\n"


def rpc_mode(path):
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.setblocking(False)
    listener.bind(path)
    listener.listen(1024)
    say("READY")
    pid = os.getpid()
    requests = 0

    def on_readable(conn, poller):
        nonlocal requests
        try:
            data = conn.sock.recv(CHUNK)
        except (BlockingIOError, InterruptedError):
            return True
        except OSError:
            return False
        if not data:
            return False
        buf = conn.inbuf + data if conn.inbuf else data
        if b"\n" in data:
            *lines, rest = buf.split(b"\n")
            replies = []
            for line in lines:
                if len(line) > LINE_LIMIT:
                    return False
                replies.append(rpc_reply(line, pid))
            requests += len(replies)
            conn.inbuf = rest
            if not send_fresh(conn, memoryview(b"".join(replies)), poller):
                return False
        else:
            conn.inbuf = buf
        return len(conn.inbuf) <= LINE_LIMIT

    def on_command(line, _accepted):
        if line == "stats":
            say(json.dumps({"requests": requests}, separators=(",", ":")))
        else:
            die(f"unknown command: {line}")

    serve(listener, on_readable, on_command)
    os.unlink(path)


def main(argv):
    if len(argv) == 6 and argv[1] == "spawn":
        spawn_mode(argv[2], parse_u64(argv[3]), parse_u64(argv[4]), parse_u64(argv[5]))
    elif len(argv) == 5 and argv[1] == "pipe-read":
        pipe_mode(argv[2], False, parse_u64(argv[3]), parse_u64(argv[4]))
    elif len(argv) == 5 and argv[1] == "pipe-write":
        pipe_mode(argv[2], True, parse_u64(argv[3]), parse_u64(argv[4]))
    elif len(argv) == 2 and argv[1] == "fanin":
        fanin_mode()
    elif len(argv) == 3 and argv[1] == "rpc":
        rpc_mode(argv[2])
    else:
        sys.stderr.write("usage: sysio spawn CHILD COUNT INFLIGHT ROUNDS | pipe-read CHILD BYTES ROUNDS |"
                         " pipe-write CHILD BYTES ROUNDS | fanin | rpc SOCKET\n")
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
