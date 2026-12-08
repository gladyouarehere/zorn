#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/tcp.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'TCP provider requires Linux'
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_start "$root/examples/tcp-echo.zorn" --grant poll,tcp
timeout 30 python3 - "$ZORN" "$E2E_ID" <<'PY' || e2e_fail 'TCP echo workload'
import hashlib
import json
import select
import socket
import subprocess
import sys
import time

cli, target = sys.argv[1:]


def request(*args):
    p = subprocess.run([cli, '--json', args[0], target, *args[1:]],
                       capture_output=True, text=True, timeout=5)
    assert p.returncode == 0, (args, p.stdout, p.stderr)
    return json.loads(p.stdout)['result']


def state():
    return request('state', '--depth', '8')['value']


def expect_echo(sock, expected):
    while expected:
        data = sock.recv(min(len(expected), 65536))
        assert data, f'EOF with {len(expected)} echo bytes still expected'
        assert data == expected[:len(data)], 'echo changed binary input'
        expected = expected[len(data):]


def backed_up(value, sent):
    peer = value['peers'][0]
    return (peer['stream'] is not None and 0 < peer['pending'] <= 4096
            and peer['written'] + peer['pending'] < sent)


initial = state()
assert 0 < initial['port'] <= 65535 and initial['active'] == 0, initial
assert [p['data']['len'] for p in initial['peers']] == [4096, 4096], initial
addr = ('127.0.0.1', initial['port'])
block = memoryview(hashlib.shake_128(b'slow peer').digest(65536))
with socket.socket() as slow:
    slow.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 32768)
    slow.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 32768)
    slow.settimeout(5)
    slow.connect(addr)
    slow.setblocking(False)

    # Never read from this peer until the other connections have finished.
    # Require both a blocked sender and a stable, bounded queue in the cell.
    sent, previous, value = 0, None, initial
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and sent < 32 * 1024 * 1024:
        if select.select([], [slow], [], 0.05)[1]:
            previous = None
            try:
                count = slow.send(block[sent % len(block):])
            except BlockingIOError:
                continue
            assert count > 0, 'slow stream closed while filling'
            sent += count
        else:
            value = state()
            peer = value['peers'][0]
            progress = (sent, peer['written'], peer['pending'])
            if backed_up(value, sent) and progress == previous:
                break
            previous = progress
    else:
        raise AssertionError(('slow sender did not see bounded backpressure', sent, value))

    assert request('inspect', '--brief')['status'] == 'running'
    for i, seed in enumerate((b'fast peer', b'reused peer slot')):
        payload = memoryview(hashlib.shake_128(seed).digest(32768))
        with socket.create_connection(addr, timeout=5) as fast:
            fast.sendall(payload[:17])
            expect_echo(fast, payload[:17])
            for offset in range(17, len(payload), 997):
                fast.sendall(payload[offset:offset + 997])
            fast.shutdown(socket.SHUT_WR)
            expect_echo(fast, payload[17:])
            assert fast.recv(1) == b'', 'fast peer was not closed on EOF'
        value = state()
        assert (value['accepted'], value['active'], value['eof'], value['errors']) == (2 + i, 1, 1 + i, 0), value
        assert value['peers'][1]['stream'] is None and backed_up(value, sent), value

    slow.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024 * 1024)
    slow.settimeout(5)
    slow.shutdown(socket.SHUT_WR)
    for offset in range(0, sent, len(block)):
        expect_echo(slow, block[:min(len(block), sent - offset)])
    assert slow.recv(1) == b'', 'slow peer was not closed after draining its echo'

final = state()
assert (final['accepted'], final['active'], final['eof'], final['errors']) == (3, 0, 3, 0), final
assert all(p['stream'] is None and p['pending'] == 0 for p in final['peers']), final
assert final['peers'][0]['written'] == sent, final
PY

e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS tcp: binary echo, bounded slow peer, live inspection, slot reuse and EOF cleanup'
