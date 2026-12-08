#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/http.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'HTTP server requires Linux'
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
zr run "$root/tests/conformance/http/parser.zornproj"
assert_exit 0
e2e_start "$root/examples/http-server.zornproj" --grant poll,tcp
timeout 90 python3 - "$ZORN" "$E2E_ID" <<'PY' || e2e_fail 'HTTP server workload'
import json
import select
import socket
import subprocess
import sys
import time

cli, target = sys.argv[1:]


def state():
    p = subprocess.run([cli, '--json', 'state', target, '--depth', '8'],
                       capture_output=True, text=True, timeout=5)
    assert p.returncode == 0, (p.stdout, p.stderr)
    return json.loads(p.stdout)['result']['value']


def wait_state(predicate):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        value = state()
        if predicate(value):
            return value
    raise AssertionError(('state did not reach expected condition', value))


def response(code, reason, body):
    allow = 'Allow: GET\r\n' if code == 405 else ''
    return (f'HTTP/1.1 {code} {reason}\r\nContent-Length: {len(body)}\r\n'
            f'{allow}Connection: close\r\n\r\n').encode('ascii') + body


OK = response(200, 'OK', b'ok\n')
NOT_FOUND = response(404, 'Not Found', b'not found\n')
METHOD = response(405, 'Method Not Allowed', b'method not allowed\n')
BAD = response(400, 'Bad Request', b'bad request\n')
LARGE = response(431, 'Request Header Fields Too Large', b'headers too large\n')


def connect():
    return socket.create_connection(addr, timeout=5)


def expect(sock, expected):
    received = bytearray()
    while True:
        chunk = sock.recv(16384)
        if not chunk:
            break
        received.extend(chunk)
        assert len(received) <= len(expected), (bytes(received), expected)
    assert received == expected, (bytes(received), expected)


def exchange(request, expected):
    with connect() as sock:
        sock.sendall(request)
        expect(sock, expected)


initial = state()
assert 0 < initial['port'] <= 65535 and initial['active'] == 0, initial
addr = ('127.0.0.1', initial['port'])

# Hold one request open while the other completes; inspect both partial buffers
# so TCP coalescing cannot turn the fragments into an untested single read.
with connect() as slow:
    slow.sendall(b'GE')
    wait_state(lambda s: s['active'] == 1 and
               any(p['request']['used'] == 2 for p in s['peers']))
    with connect() as fast:
        fast.sendall(b'GET /miss HTTP/1.')
        wait_state(lambda s: s['active'] == 2 and
                   sorted(p['request']['used'] for p in s['peers']) == [2, 17])
        fast.sendall(b'1\r')
        wait_state(lambda s: sorted(p['request']['used'] for p in s['peers']) == [2, 19])
        fast.sendall(b'\nHo')
        wait_state(lambda s: sorted(p['request']['used'] for p in s['peers']) == [2, 22])
        fast.sendall(b'st: example\r')
        wait_state(lambda s: sorted(p['request']['used'] for p in s['peers']) == [2, 34])
        assert not select.select([fast, slow], [], [], 0)[0]
        fast.sendall(b'\n\r\n')
        expect(fast, NOT_FOUND)
    wait_state(lambda s: s['active'] == 1 and
               any(p['request']['used'] == 2 for p in s['peers']))
    # The released slot must accept a fresh request while the slow one remains.
    exchange(b'GET / HTTP/1.1\r\nHost: reuse\r\n\r\n', OK)
    wait_state(lambda s: s['active'] == 1 and
               any(p['request']['used'] == 2 for p in s['peers']))
    slow.sendall(b'T / HTTP/1.1\r')
    wait_state(lambda s: s['active'] == 1 and
               any(p['request']['used'] == 15 for p in s['peers']))
    slow.sendall(b'\nHost: example\r')
    wait_state(lambda s: s['active'] == 1 and
               any(p['request']['used'] == 30 for p in s['peers']))
    assert not select.select([slow], [], [], 0)[0]
    slow.sendall(b'\n\r\n')
    expect(slow, OK)

wait_state(lambda s: s['active'] == 0)

cases = [
    (b'GET / HTTP/1.1\r\nHost: example\r\n\r\n', OK),
    (b'GET /other?x=1 HTTP/1.1\r\nhOsT: example\r\n\r\n', NOT_FOUND),
    (b'GET / HTTP/1.0\r\n\r\n', OK),
    (b'GET / HTTP/1.0\r\nHost: example\r\n\r\n', OK),
    (b'POST / HTTP/1.1\r\nHost: example\r\n\r\n', METHOD),
    (b"!#$%&'*+-.^_`|~ / HTTP/1.1\r\nHost: example\r\n\r\n", METHOD),
    (b'GET / HTTP/1.1\r\nHost: example\r\nX-Test: \tvisible ~\t\r\n\r\n', OK),
    (b'GET / HTTP/1.1\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: \t\r\n\r\n', BAD),
    (b'GET / HTTP/1.0\r\nHost:\r\n\r\n', BAD),
    (b'GET / HTTP/1.0\r\nHost: \t\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nhOsT: b\r\n\r\n', BAD),
    (b'GET / HTTP/1.0\r\nHost: a\r\nHOST: b\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\ncOnTeNt-LeNgTh: 1\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\ntRaNsFeR-eNcOdInG: identity\r\n\r\n', BAD),
    (b'GET  / HTTP/1.1\r\nHost: a\r\n\r\n', BAD),
    (b'G(ET / HTTP/1.1\r\nHost: a\r\n\r\n', BAD),
    (b'GET http://example/ HTTP/1.1\r\nHost: a\r\n\r\n', BAD),
    (b'GET /\x7f HTTP/1.1\r\nHost: a\r\n\r\n', BAD),
    (b'GET /\x80 HTTP/1.1\r\nHost: a\r\n\r\n', BAD),
    (b'GET / HTTP/2.0\r\nHost: a\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\nHost: a\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost : a\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nBad(Name: x\r\nHost: a\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\n folded\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nX: \x00\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nX: \x7f\r\n\r\n', BAD),
    (b'GET / HTTP/1.1\r\nHost: a\r\nX: \x80\r\n\r\n', BAD),
]
for request, expected in cases:
    exchange(request, expected)

prefix = b'GET / HTTP/1.1\r\nHost: a\r\nX: '
suffix = b'\r\n\r\n'
exact = prefix + b'a' * (8192 - len(prefix) - len(suffix)) + suffix
assert len(exact) == 8192
exchange(exact, OK)
# A valid but incomplete header at capacity is already too large.
exchange(prefix + b'a' * (8192 - len(prefix)), LARGE)

with connect() as sock:
    sock.sendall(b'GET / HTTP/1.1\r\nHost: incomplete\r')
    sock.shutdown(socket.SHUT_WR)
    expect(sock, b'')
wait_state(lambda s: s['active'] == 0)
exchange(b'GET / HTTP/1.1\r\nHost: after-eof\r\n\r\n', OK)
final = wait_state(lambda s: s['active'] == 0)
assert final['requests'] == 12, final
PY

e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS http: incremental concurrent requests, validation, limits, EOF and slot reuse'
