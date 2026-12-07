#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/server.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'live server requires Linux'
[ "$(id -u)" -ne 0 ] || e2e_skip 'live server requires an ordinary local account'
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd)
case $AGENTLANG in /*) ;; *) AGENTLANG=$root/$AGENTLANG ;; esac
e2e_build_toolchain
e2e_start "$root/examples/http-server.alproj" --grant poll,tcp
timeout 180 python3 - "$AGENTLANG" "$E2E_ID" "$E2E_PID" "$root/examples/http-server" "$E2E_TMP" <<'PY' || e2e_fail 'live HTTP server workload'
import json
import os
import pathlib
import re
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


def response(body):
    return (f'HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\n'
            'Connection: close\r\n\r\n').encode('ascii') + body


old_response, live_response = response(b'ok\n'), response(b'live\n')


def command(*args, expected=0):
    result = subprocess.run([cli, '--json', *args], capture_output=True, text=True, timeout=60)
    assert result.returncode == expected, (args, result.returncode, result.stdout, result.stderr)
    return json.loads(result.stdout)


def state():
    return command('state', target, '--depth', '8')['result']['value']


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


def patch(name, expected=0):
    inspection = command('inspect', target)['result']
    hashes = {item['name']: key for key, item in inspection['manifest']['types'].items()}
    text = (examples / name).read_text().replace('{{ir_hash}}', inspection['ir_hash'])
    text = re.sub(r'\{\{type_hash:([^{}]+)\}\}', lambda m: hashes[m.group(1)], text)
    path = temporary / name
    path.write_text(text)
    return command('patch', target, str(path), '--probation-ticks', '0', expected=expected)


def process_start():
    os.kill(pid, 0)
    return pathlib.Path(f'/proc/{pid}/stat').read_text().split(') ', 1)[1].split()[19]


initial = state()
assert initial['requests'] == 0 and initial['active'] == 0, initial
assert 0 < initial['port'] <= 65535, initial
address = ('127.0.0.1', initial['port'])
start = process_start()
listener = initial['listener']
replies, errors = [], []
stop = threading.Event()


def traffic():
    try:
        while not stop.is_set():
            reply = exchange()
            assert reply in (old_response, live_response), reply
            replies.append(reply)
            stop.wait(0.03)
    except BaseException as error:
        errors.append(error)


def progress():
    assert not errors, errors
    return len(replies)


with socket.create_connection(address, timeout=5) as held:
    held.sendall(held_prefix)

    def held_peer():
        value = state()
        for peer in value['peers']:
            if peer['stream'] is not None and peer['request']['used'] == len(held_prefix):
                assert peer['request']['data']['hex'].startswith(held_prefix.hex()), peer
                return peer
        return None

    stream = wait_for(held_peer, 'the partial request')['stream']
    assert exchange() == old_response
    assert state()['requests'] == 1
    worker = threading.Thread(target=traffic, daemon=True)
    worker.start()
    try:
        wait_for(lambda: progress() >= 3, 'initial traffic')

        def same_service():
            value = state()
            assert process_start() == start
            assert value['port'] == initial['port'] and value['listener'] == listener, value
            peer = held_peer()
            assert peer is not None and peer['stream'] == stream, peer
            return value

        before = progress()
        result = patch('handler.al')['result']
        assert not result['migrated'], result
        assert progress() > before, 'no request completed during the handler update'
        wait_for(lambda: live_response in replies[before:] and progress(), 'the new response')
        same_service()

        before_count = progress()
        before_state = same_service()
        result = patch('migrate.al')['result']
        assert result['migrated'], result
        after_count = progress()
        assert after_count > before_count, 'no request completed during migration'
        migrated = same_service()
        at_upgrade = migrated['requests_at_upgrade']
        assert before_state['requests'] <= at_upgrade <= migrated['requests'], migrated
        assert 1 + before_count <= at_upgrade <= 2 + after_count, (at_upgrade, before_count, after_count)
        assert all(reply == live_response for reply in replies[before_count:]), replies[before_count:]

        before = progress()
        generation = command('inspect', target, '--brief')['result']
        rejected = patch('bad-migration.al', expected=4)['error']
        assert rejected['code'] == 'E_MIGRATION_TRAP', rejected
        assert rejected['details']['rolled_back'] is False, rejected
        assert rejected['details']['fault']['trap'] == 'TRAP_ASSERT', rejected
        assert progress() > before, 'no request completed during the rejected migration'
        after = command('inspect', target, '--brief')['result']
        assert (after['generation'], after['ir_hash']) == (generation['generation'], generation['ir_hash'])
        value = same_service()
        assert value['requests_at_upgrade'] == at_upgrade, value
        after_rejection = progress()
        wait_for(lambda: live_response in replies[after_rejection:] and progress(),
                 'traffic after the rejected migration')
    finally:
        stop.set()
        worker.join(timeout=8)
    assert not worker.is_alive() and not errors, errors

    value = wait_for(lambda: v if (v := state())['active'] == 1 else None, 'traffic to drain')
    assert value['requests'] == 1 + len(replies), (value, len(replies))
    assert value['requests_at_upgrade'] == at_upgrade, value
    assert process_start() == start and value['listener'] == listener
    held.sendall(b'\r\n\r\n')
    assert receive(held) == live_response

final = wait_for(lambda: v if (v := state())['active'] == 0 else None, 'the held request to finish')
assert final['requests'] == 2 + len(replies), (final, len(replies))
assert final['requests_at_upgrade'] == at_upgrade and final['listener'] == listener, final
assert final['accepted'] == final['completed'] == final['requests'], final
assert process_start() == start
print(f"requests={final['requests']} migrated_at={at_upgrade} pid={pid} port={initial['port']}")
PY

e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS server: live handler and counter migration under traffic, preserved connection, rejected migration'
