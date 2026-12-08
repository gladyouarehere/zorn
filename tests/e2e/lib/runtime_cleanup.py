"""Clean up detached test hosts without signalling a reused or unrelated PID."""

import os
import select
import signal
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def owned_host(pid, runtime):
    fd = None
    if 1 < pid < 2**31:
        try:
            fd = os.pidfd_open(pid)
        except ProcessLookupError:
            pass
    try:
        owned = False
        if fd is not None:
            proc = Path(f'/proc/{pid}')
            try:
                args = (proc / 'cmdline').read_bytes().split(b'\0')
                # The CLI appends this exact pair to the host's argv. A sidecar is only a hint.
                owned = (args[-3:] == [b'--socket-dir', os.fsencode(runtime), b'']
                         and proc.stat().st_uid == os.geteuid())
            except (ProcessLookupError, FileNotFoundError, PermissionError):
                pass
        yield fd if owned else None
    finally:
        if fd is not None:
            os.close(fd)


def clean(zorn, runtime):
    candidates = {}
    interrupted_launch = False
    for path in runtime.iterdir():
        if path.suffix == '.tmplog':
            interrupted_launch = True
        if path.suffix not in ('.json', '.sock', '.log'):
            continue
        _, sep, pid = path.stem.rpartition('-')
        if sep and pid.isascii() and pid.isdigit():
            candidates[int(pid)] = runtime / (path.stem + '.sock')
    if interrupted_launch:
        # A detached host can exist before its CLI receives the ready line and names its log.
        for proc in Path('/proc').iterdir():
            if proc.name.isascii() and proc.name.isdigit():
                candidates.setdefault(int(proc.name), None)
    for pid, socket in candidates.items():
        with owned_host(pid, runtime) as fd:
            if fd is None:
                continue
            if socket is not None and not socket.is_symlink() and socket.is_socket():
                try:
                    subprocess.run([zorn, 'stop', str(socket)], stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, timeout=12)
                except subprocess.TimeoutExpired:
                    pass
            if not select.select([fd], [], [], 0)[0]:
                try:
                    signal.pidfd_send_signal(fd, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                if not select.select([fd], [], [], 5)[0]:
                    raise RuntimeError(f'test host pid {pid} did not exit')


if __name__ == '__main__':
    clean(sys.argv[1], Path(sys.argv[2]))
