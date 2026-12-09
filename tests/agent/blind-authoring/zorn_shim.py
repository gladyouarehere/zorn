#!/usr/bin/python3 -IBS
"""Logging `zorn` wrapper placed first on PATH inside the blind-authoring sandbox.

It runs the installed `zorn` with the same arguments, standard input and exit status, and
writes two JSON lines per invocation to a FIFO that the harness reads from outside the sandbox:
a "start" event before the command runs and an "end" event with the exit status and duration
after it. For short, non-detaching subcommands it copies stdout and stderr through unchanged and
records the first diagnostic codes it saw (only the codes, never the output). The harness
replaces the two @...@ placeholders when it installs this file.
"""
import json
import os
import re
import signal
import subprocess
import sys
import threading
import time

REAL_ZORN = "@REAL_ZORN@"
LOG_FIFO = "@LOG_FIFO@"

# Subcommands that never detach a process holding the output pipes open.
TEE_COMMANDS = {"check", "fmt", "pack", "ir", "build", "package", "explain", "help", "doc", "verify", "diff"}
CODE_RE = re.compile(rb"\b(E_[A-Z0-9_]{2,})\b")
SCAN_LIMIT = 1 << 20


def emit(event):
    try:
        fd = os.open(LOG_FIFO, os.O_WRONLY | os.O_NONBLOCK)
    except OSError:
        return
    try:
        os.set_blocking(fd, True)
        os.write(fd, (json.dumps(event, sort_keys=True) + "\n").encode())
    except OSError:
        pass
    finally:
        os.close(fd)


def subcommand(args):
    for arg in args:
        if not arg.startswith("-"):
            return arg
    return None


def pump(src, dst, codes):
    seen = 0
    while True:
        try:
            chunk = os.read(src, 65536)
        except OSError:
            break
        if not chunk:
            break
        if seen < SCAN_LIMIT:
            for match in CODE_RE.finditer(chunk):
                code = match.group(1).decode()
                if code not in codes and len(codes) < 8:
                    codes.append(code)
            seen += len(chunk)
        view = memoryview(chunk)
        while view:
            try:
                n = os.write(dst, view)
            except OSError:
                return
            view = view[n:]
    os.close(src)


def main():
    args = sys.argv[1:]
    sub = subcommand(args)
    invocation = "%d-%d" % (os.getpid(), time.monotonic_ns())
    start_mono, start_wall = time.monotonic(), time.time()
    emit({"event": "start", "id": invocation, "argv": ["zorn"] + args, "cwd": os.getcwd(),
          "subcommand": sub, "mono": start_mono, "wall": start_wall, "pid": os.getpid()})
    tee = sub in TEE_COMMANDS
    codes = []
    kwargs = {}
    if tee:
        kwargs = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE}
    try:
        child = subprocess.Popen([REAL_ZORN] + args, **kwargs)
    except OSError as exc:
        sys.stderr.write("zorn: %s\n" % exc)
        emit({"event": "end", "id": invocation, "exit": 127, "mono": time.monotonic(),
              "wall": time.time(), "duration_s": time.monotonic() - start_mono, "codes": []})
        return 127

    def forward(signum, _frame):
        try:
            child.send_signal(signum)
        except OSError:
            pass

    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT):
        signal.signal(signum, forward)
    pumps = []
    if tee:
        for src, dst in ((child.stdout, 1), (child.stderr, 2)):
            fd = os.dup(src.fileno())
            src.close()
            thread = threading.Thread(target=pump, args=(fd, dst, codes), daemon=True)
            thread.start()
            pumps.append(thread)
    status = child.wait()
    for thread in pumps:
        thread.join(5)
    code = status if status >= 0 else 128 - status
    end_mono = time.monotonic()
    emit({"event": "end", "id": invocation, "exit": code, "mono": end_mono, "wall": time.time(),
          "duration_s": end_mono - start_mono, "codes": codes})
    return code


if __name__ == "__main__":
    sys.exit(main())
