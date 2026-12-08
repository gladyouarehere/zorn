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
