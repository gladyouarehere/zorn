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


if __name__ == '__main__':
    unittest.main()
