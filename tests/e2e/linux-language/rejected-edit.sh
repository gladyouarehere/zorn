#!/bin/sh
# An ill-typed live edit leaves the running application unchanged (DESIGN.md §10.6, "Live server":
# "A rejected edit leaves the prior service answering"). Run from the repository root:
#
#   sh tests/e2e/linux-language/rejected-edit.sh
#
# The HTTP server example serves loopback traffic while one client holds a partial request. A
# handler patch whose body returns an integer where `Bytes` is required is refused by the checker
# (exit 1, E_TYPE_MISMATCH, located in the patch file) before anything is sent to the process.
# Generation, IR hash, PID, listener, held connection and request counter stay as they were, and
# every response is still the original `ok`. The author then corrects the edit and applies it in
# the same process. The release qualification (release.sh) runs this case with the installed
# toolchain by setting ZORN and ZORN_HOST.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'live server requires Linux'
[ "$(id -u)" -ne 0 ] || e2e_skip 'live server requires an ordinary local account'
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
case $ZORN in /*) ;; *) ZORN=$root/$ZORN ;; esac
[ -x "$ZORN" ] || make -C "$root" build-compiler || e2e_fail 'build compiler and runtime'
e2e_start "$root/examples/http-server.zornproj" --grant poll,tcp
timeout 120 python3 - "$ZORN" "$E2E_ID" "$E2E_PID" "$root/examples/http-server" "$E2E_TMP" <<'PY' || e2e_fail 'rejected live edit'
import json
import os
import pathlib
import socket
import subprocess
import sys
import threading
import time

cli, target, pid, examples, temporary = sys.argv[1:]
pid = int(pid)
examples, temporary = pathlib.Path(examples), pathlib.Path(temporary)
request = b'GET / HTTP/1.1\r\nHost: traffic\r\n\r\n'
held_prefix = b'GET / HTTP/1.1\r\nHost: held'
ILL_TYPED = '''patch http_server base #{{ir_hash}} {
    fn ok_response() -> Bytes {
        return 42;
    }
}
'''


def response(body):
    return (f'HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\n'
            'Connection: close\r\n\r\n').encode('ascii') + body


old_response, live_response = response(b'ok\n'), response(b'live\n')


def command(*args, expected=0):
    result = subprocess.run([cli, '--json', *args], capture_output=True, text=True, timeout=60)
    assert result.returncode == expected, (args, result.returncode, result.stdout, result.stderr)
    reply = json.loads(result.stdout)
    assert result.stdout.count('\n') == 1 and reply['ok'] == (expected == 0), result.stdout
    return reply


def state():
    return command('state', target, '--depth', '8')['result']['value']


def brief():
    value = command('inspect', target, '--brief')['result']
    return value['generation'], value['ir_hash']


def wait_for(predicate, description):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.01)
    raise AssertionError(f'timed out waiting for {description}')


def receive(sock):
    result = bytearray()
    while True:
        data = sock.recv(16384)
        if not data:
            return bytes(result)
        result.extend(data)
        assert len(result) <= 1024, result


def exchange():
    with socket.create_connection(address, timeout=5) as sock:
        sock.sendall(request)
        return receive(sock)


def patch_file(name, text):
    path = temporary / name
    path.write_text(text.replace('{{ir_hash}}', brief()[1]))
    return path


def process_start():
    os.kill(pid, 0)
    return pathlib.Path(f'/proc/{pid}/stat').read_text().split(') ', 1)[1].split()[19]


initial = state()
address = ('127.0.0.1', initial['port'])
start, listener = process_start(), initial['listener']
replies, errors = [], []
stop = threading.Event()


def traffic():
    try:
        while not stop.is_set():
            replies.append(exchange())
            stop.wait(0.02)
    except BaseException as error:
        errors.append(error)


def progress():
    assert not errors, errors
    return len(replies)


with socket.create_connection(address, timeout=5) as held:
    held.sendall(held_prefix)

    def held_peer():
        for peer in state()['peers']:
            if peer['stream'] is not None and peer['request']['used'] == len(held_prefix):
                return peer
        return None

    stream = wait_for(held_peer, 'the partial request')['stream']
    worker = threading.Thread(target=traffic, daemon=True)
    worker.start()
    try:
        wait_for(lambda: progress() >= 3, 'initial traffic')
        before_edit = brief()
        before_count = progress()

        # The ill-typed edit is a compile diagnostic: exit 1, nothing reaches the process.
        bad = patch_file('ill-typed.zorn', ILL_TYPED)
        reply = command('patch', target, str(bad), '--probation-ticks', '0', expected=1)
        assert reply['error']['code'] == 'E_TYPE_MISMATCH', reply
        located = [(d['code'], pathlib.Path(d['span']['file']).name, d['span']['line'])
                   for d in reply['diagnostics'] if d['severity'] == 'error']
        assert located == [('E_TYPE_MISMATCH', 'ill-typed.zorn', 3)], reply
        assert brief() == before_edit, 'a rejected edit changed the running program'
        wait_for(lambda: progress() >= before_count + 3, 'traffic after the rejected edit')
        assert all(reply == old_response for reply in replies), 'response changed without an edit'
        value = state()
        assert process_start() == start and value['listener'] == listener, value
        assert held_peer()['stream'] == stream, 'held connection was lost'

        # Diagnose and continue: the corrected handler applies in the same process.
        good = patch_file('handler.zorn', (examples / 'handler.zorn').read_text())
        result = command('patch', target, str(good), '--probation-ticks', '0')['result']
        assert not result['migrated'], result
        after_edit = brief()
        assert after_edit[0] == before_edit[0] + 1 and after_edit[1] != before_edit[1], after_edit
        corrected = progress()
        wait_for(lambda: live_response in replies[corrected:] and progress(), 'the corrected response')
    finally:
        stop.set()
        worker.join(timeout=8)
    assert not worker.is_alive() and not errors, errors
    assert all(reply in (old_response, live_response) for reply in replies)
    wait_for(lambda: state()['active'] == 1, 'traffic to drain')
    held.sendall(b'\r\n\r\n')
    assert receive(held) == live_response

final = wait_for(lambda: v if (v := state())['active'] == 0 else None, 'the held request to finish')
assert final['requests'] == 1 + len(replies), (final, len(replies))
assert final['accepted'] == final['completed'] == final['requests'], final
assert process_start() == start and final['listener'] == listener, final
print(f"requests={final['requests']} pid={pid} rejected=E_TYPE_MISMATCH")
PY

e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS rejected-edit: ill-typed handler refused, prior service kept answering, corrected edit applied'
