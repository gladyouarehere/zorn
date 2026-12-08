import base64
import hashlib
import json
import os
import socket
import subprocess
import sys
import threading
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import scale_managed


class ManagedReportTest(unittest.TestCase):
    def test_missing_isolation_is_explicit_and_requests_are_frozen(self):
        class Replay:
            def public(self):
                return {'room': 7}

        with tempfile.TemporaryDirectory() as directory, patch.object(scale_managed.os, 'getuid', return_value=0):
            report = scale_managed.run_managed(Path(directory), Path(directory), {'tier': 'small'}, (Replay(),), timeout=1)
        self.assertEqual(report['mode'], 'managed')
        self.assertEqual(report['status'], 'unsupported')
        self.assertEqual(report['wire'], 2)
        self.assertEqual({row['class'] for row in report['trials']}, set(scale_managed.CLASSES))
        self.assertTrue(all(not row['attempted'] and row['duration_ns'] is None for row in report['trials']))
        encoded = json.dumps(report['requests'], sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()
        self.assertEqual(report['requests_sha256'], hashlib.sha256(encoded).hexdigest())
        encoded_plan = json.dumps(report['plan'], sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()
        self.assertEqual(report['plan_sha256'], hashlib.sha256(encoded_plan).hexdigest())
        self.assertIn('subordinate', report['limits'][0])

    def test_wire3_budget_reserves_space_for_a_job_and_quota_control(self):
        class Replay:
            def public(self):
                return {'room': 0}

        with tempfile.TemporaryDirectory() as directory, patch.object(scale_managed.os, 'getuid', return_value=0):
            report = scale_managed.run_managed(Path(directory), Path(directory),
                                               {'tier': '100k', 'source_bytes': 5_000_000}, (Replay(),), timeout=120)
        plan = report['plan']
        self.assertGreater(plan['transfer_storage_bytes'], plan['job_scratch_bytes'] + 5_000_000)
        self.assertEqual(plan['reservation_bytes'], plan['transfer_storage_bytes'] + 1)
        self.assertEqual(plan['job_wall_ms'], 120_000)

    def test_wire3_upload_preserves_bytes_and_releases_a_failed_verification(self):
        patch_text = 'x' * 65535 + 'é' + 'z'
        expected = patch_text.encode('utf-8')
        base = {'commit_id': 3, 'ir_hash': 'a' * 64}
        received, closed = bytearray(), []
        descriptor = {'length': len(expected), 'sha256': hashlib.sha256(expected).hexdigest()}

        def call(method, params):
            if method == 'patch_open':
                self.assertEqual(params, {'base_commit': 3, 'base_ir_hash': base['ir_hash'], 'patch': descriptor})
                return {'transfer_id': 'a' * 32}, 0
            self.assertEqual(params['transfer_id'], 'a' * 32)
            if method == 'put_chunk':
                chunk = params['chunk']
                part = base64.b64decode(chunk['data'], validate=True)
                self.assertEqual(chunk['offset'], len(received))
                self.assertEqual(chunk['length'], len(part))
                self.assertLessEqual(len(part), 65536)
                self.assertEqual(chunk['sha256'], hashlib.sha256(part).hexdigest())
                received.extend(part)
                return {'next_offset': len(received)}, 0
            if method == 'put_seal':
                self.assertEqual(bytes(received), expected)
                return {'artifact': descriptor}, 0
            if method == 'verify':
                raise RuntimeError('verification refused')
            self.assertEqual(method, 'transfer_close')
            closed.append(True)
            return {}, 0

        with self.assertRaisesRegex(RuntimeError, 'verification refused'):
            with scale_managed.patch_parameters(call, 3, base, patch_text) as params:
                call('verify', params)
        self.assertEqual(closed, [True])

    def test_ready_wait_enforces_deadline_and_identifies_host(self):
        ready = subprocess.Popen([sys.executable, '-c',
                                  'import json,os; print(json.dumps({"ready":True,"cell":"game","pid":os.getpid()}),flush=True)'],
                                 stdout=subprocess.PIPE)
        try:
            self.assertEqual(scale_managed.await_ready(ready, '/unused', 'game', 2)['pid'], ready.pid)
        finally:
            ready.wait(timeout=2)
            ready.stdout.close()
        slow = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(2)'], stdout=subprocess.PIPE)
        try:
            with self.assertRaisesRegex(TimeoutError, 'bootstrap exceeded'):
                scale_managed.await_ready(slow, '/unused', 'game', 0.01)
        finally:
            slow.kill()
            slow.wait(timeout=2)
            slow.stdout.close()

    def test_wire3_negotiates_first_and_keeps_one_stream(self):
        client, server = socket.socketpair()
        observed = []

        def serve():
            with server, server.makefile('rwb', buffering=0) as stream:
                for _ in range(4):
                    request = json.loads(stream.readline())
                    observed.append((request['v'], request['method']))
                    result = ({'version': 3} if request['method'] == 'negotiate'
                              else {'commit_id': 3})
                    reply = {'v': request['v'], 'id': request['id'], 'ok': True, 'result': result}
                    stream.write(json.dumps(reply).encode() + b'\n')

        thread = threading.Thread(target=serve)
        thread.start()
        env = dict(os.environ, AGENT_FD=str(client.fileno()))
        proc = subprocess.Popen([sys.executable, '-I', '-u', '-c', scale_managed.WIRE3_BRIDGE],
                                env=env, pass_fds=(client.fileno(),), stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        client.close()
        bridge = scale_managed.Wire3(proc, 2)
        try:
            for method in ('navigation_base', 'inspect', 'patch_open'):
                reply, _, rc = bridge.call(method, {})
                self.assertEqual(rc, 0)
                self.assertTrue(reply['ok'])
        finally:
            bridge.close()
            thread.join(2)
        self.assertFalse(thread.is_alive())
        self.assertEqual(observed, [(2, 'negotiate'), (3, 'navigation_base'),
                                    (3, 'inspect'), (3, 'patch_open')])

    def test_wire3_timeout_discards_late_reply_before_cleanup_and_next_request(self):
        client, server = socket.socketpair()
        release_reply, reply_sent = threading.Event(), threading.Event()
        observed, errors = [], []

        def serve():
            try:
                with server, server.makefile('rwb', buffering=0) as stream:
                    artifact = None
                    while line := stream.readline():
                        request = json.loads(line)
                        method = request['method']
                        observed.append(method)
                        if method == 'negotiate':
                            result = {'version': 3}
                        elif method == 'patch_open':
                            artifact = request['params']['patch']
                            result = {'transfer_id': 'a' * 32}
                        elif method == 'put_chunk':
                            chunk = request['params']['chunk']
                            result = {'next_offset': chunk['offset'] + chunk['length']}
                        elif method == 'put_seal':
                            result = {'artifact': artifact}
                        else:
                            result = {'ir_hash': 'candidate'}
                        reply = {'v': request['v'], 'id': request['id'], 'ok': True, 'result': result}
                        if method == 'submit':
                            if not release_reply.wait(3):
                                raise AssertionError('late reply was not released')
                            reply = {'v': 3, 'id': request['id'], 'ok': False,
                                     'error': {'code': 'E_CC_FAILED'}}
                        stream.write(json.dumps(reply).encode() + b'\n')
                        if method == 'submit':
                            reply_sent.set()
            except ConnectionResetError as error:
                if not reply_sent.is_set():
                    errors.append(error)
            except Exception as error:
                errors.append(error)

        thread = threading.Thread(target=serve)
        thread.start()
        env = dict(os.environ, AGENT_FD=str(client.fileno()))
        proc = subprocess.Popen([sys.executable, '-I', '-u', '-c', scale_managed.WIRE3_BRIDGE],
                                env=env, pass_fds=(client.fileno(),), stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        bridge = scale_managed.Wire3(proc, 1)

        def successful(method, params):
            reply, elapsed, rc = bridge.call(method, params)
            self.assertEqual(rc, 0)
            return reply['result'], elapsed

        try:
            with self.assertRaisesRegex(TimeoutError, 'submit: wire 3 reply exceeded deadline'):
                with scale_managed.patch_parameters(successful, 3, {'commit_id': 3, 'ir_hash': 'base'}, 'patch') as params:
                    successful('verify', params)
                    successful('submit', params)
            release_reply.set()
            self.assertTrue(reply_sent.wait(3))
            with self.assertRaisesRegex(scale_managed.Wire3Unavailable, 'unavailable after submit'):
                bridge.call('inspect', {})
        finally:
            release_reply.set()
            bridge.close()
            client.close()
            thread.join(3)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        self.assertEqual(observed, ['negotiate', 'patch_open', 'put_chunk', 'put_seal', 'verify', 'submit'])

    def test_wire3_rejects_uncorrelated_bridge_replies(self):
        script = '''
import json, sys
print(json.dumps({"v": 2, "id": "negotiate", "ok": True, "result": {"version": 3}}), flush=True)
for line in sys.stdin:
    print(sys.argv[1], flush=True)
'''
        for reply in ({'v': 3, 'id': 'scale-old'}, {'v': 2, 'id': 'scale-1'}):
            with self.subTest(reply=reply):
                proc = subprocess.Popen([sys.executable, '-I', '-u', '-c', script, json.dumps(reply)],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                        text=True, bufsize=1)
                bridge = scale_managed.Wire3(proc, 2)
                try:
                    with self.assertRaisesRegex(scale_managed.Wire3Unavailable, 'uncorrelated wire 3 reply'):
                        bridge.call('inspect', {})
                    with self.assertRaisesRegex(scale_managed.Wire3Unavailable, 'stream unavailable'):
                        bridge.call('inspect', {})
                finally:
                    bridge.close()

    def test_child_marks_controls_unobserved_when_wire_is_unavailable(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory) / 'work'
            work.mkdir()

            class Process:
                pid = os.getpid()
                returncode = 0

                def __init__(self, out=''):
                    self.out = out

                def communicate(self, data=None, timeout=None):
                    return self.out, ''

            class Demo:
                def __init__(self, args):
                    self.work = str(work)
                    self.op_dir = str(work / 'operator')
                    self.bin = str(work / 'bin')
                    self.logs = str(work / 'logs')
                    self.store = str(work / 'store')
                    self.runtime = str(work / 'run')
                    self.kit = str(work / 'kit')
                    self.home = str(work / 'home')
                    for path in (self.op_dir, self.bin, self.logs, self.store, self.runtime, self.kit, self.home):
                        Path(path).mkdir()
                    (Path(self.bin) / 'zorn-host').symlink_to(os.readlink(f'/proc/{os.getpid()}/exe'))
                    self.operator, self.agent = (1, 1), (2, 2)
                    self.daemon, self.generation = None, 0

                def check_namespace(self):
                    pass

                def provision(self):
                    pass

                def probe_sandbox(self):
                    pass

                def operator_env(self):
                    return {}

                def agent_env(self):
                    return {}

                def spawn(self, role, argv, **kwargs):
                    if argv[0] == '/bin/sh':
                        (Path(self.op_dir) / 'game.zorn').write_text('seed')
                    if argv[0] == '/usr/bin/python3' and '-u' not in argv:
                        return Process(json.dumps([2, False, False, False, False, False, False]))
                    return Process()

                def cleanup(self):
                    self.daemon['agent_end'].close()

            class TimedOutWire:
                def __init__(self, process, timeout):
                    self.negotiation = {'result': {'version': 3}}
                    self.unavailable = None

                def call(self, method, params):
                    if self.unavailable:
                        raise scale_managed.Wire3Unavailable(self.unavailable)
                    self.unavailable = 'wire 3 stream unavailable after navigation_base: wire 3 reply exceeded deadline'
                    raise scale_managed.Wire3Timeout('navigation_base: wire 3 reply exceeded deadline')

                def close(self):
                    pass

            plan = {'store_tmpfs_bytes': 1024, 'transfer_storage_bytes': 1024,
                    'operator_seed_limit_bytes': 1024, 'job_address_space_bytes': 1024,
                    'job_scratch_bytes': 1024, 'job_wall_ms': 1000, 'reservation_bytes': 1025}
            config = {'timeout': 1, 'requests': {}, 'plan': plan, 'plan_sha256': 'plan',
                      'wire': 3, 'requests_sha256': 'requests', 'work': str(work), 'bin_dir': str(work),
                      'host': 'host', 'operator': '1:1', 'agent': '2:2', 'operator_home': str(work),
                      'project': str(work), 'manifest': {'project': 'game.zornproj'}, 'room': 0}
            launcher = SimpleNamespace(Demo=Demo, descendants=lambda _: {os.getpid(): ('zorn-host', None)})
            with patch.dict(sys.modules, {'launcher': launcher}), patch.object(sys, 'path', list(sys.path)), \
                 patch.object(scale_managed, 'Wire3', TimedOutWire), patch.object(scale_managed, 'await_ready'):
                report = scale_managed.child(config)
            self.assertEqual(report['status'], 'limited')
            trials = {trial['class']: trial for trial in report['trials']}
            for name in ('stale_base', 'resource_pressure'):
                self.assertEqual(trials[name]['status'], 'unobserved')
                self.assertFalse(trials[name]['attempted'])
                self.assertIsNone(trials[name]['correct'])
                self.assertIn('wire 3 stream unavailable', trials[name]['reason'])


if __name__ == '__main__':
    unittest.main()
