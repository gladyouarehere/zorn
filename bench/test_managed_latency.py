"""Checks for the managed-boundary report and its persistent wire timer."""
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import unittest

SPEC = importlib.util.spec_from_file_location('managed_latency', Path(__file__).with_name('managed_latency.py'))
bench = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bench)


class ReportTest(unittest.TestCase):
    def test_percentiles_keep_raw_values_and_use_nearest_rank(self):
        samples = list(reversed(range(1, 101)))
        result = bench.stats(samples)
        self.assertEqual((result['p50'], result['p95'], result['p99']), (50, 95, 99))
        self.assertEqual(result['samples'], samples)
        self.assertEqual(result['count'], 100)
        with self.assertRaises(bench.DemoError):
            bench.stats([])

    def test_report_compares_each_metric_and_never_fabricates_managed_tick(self):
        def row(n):
            return {'rpc': {'standalone': {'state': [n], 'inspect': [n * 2], 'tick': [n * 3]},
                            'managed': {'state': [n * 4], 'inspect': [n * 5]}},
                    'rss_bytes': {'standalone_host': n, 'managed_host': n * 2,
                                  'managed_daemon': n * 3, 'managed_total': n * 5},
                    'checkpoint_bytes': 1048576,
                    'base_ir_hash': 'base', 'candidate_ir_hash': 'candidate',
                    'standalone': dict(commit_ns=n, cli_patch_ns=n * 2, checkpoint_ns=n * 3, restore_ns=n * 4),
                    'managed': dict(commit_ns=n * 5, cli_patch_ns=n * 6, checkpoint_ns=n * 7,
                                    restore_ns=n * 8, build_ns=n * 9)}
        with tempfile.NamedTemporaryFile() as host:
            report = bench.make_report({'code_only': [row(100), row(200)], 'migrating': [row(300)]},
                                       host.name, 1000, 100000)
        code = report['workloads']['code_only']
        self.assertEqual(code['rpc_ns']['state']['comparison']['p50'],
                         {'standalone': 100, 'managed': 400, 'delta': 300, 'ratio': 4.0})
        self.assertEqual(code['latency_ns']['commit']['comparison']['p95']['delta'], 800)
        self.assertEqual(code['rss_bytes']['comparison']['p50']['ratio'], 5.0)
        self.assertIsNone(code['rpc_ns']['tick']['managed'])
        self.assertIsNone(code['rpc_ns']['tick']['comparison'])
        self.assertIn('do not expose', report['notes']['tick'])
        self.assertEqual(report['workloads']['migrating']['latency_ns']['managed_build']['p50'], 2700)
        with tempfile.NamedTemporaryFile() as host:
            with self.assertRaises(bench.DemoError):
                bench.make_report({'code_only': [row(1)]}, host.name, 1000, 1000)
            changed = row(2)
            changed['candidate_ir_hash'] = 'different'
            with self.assertRaises(bench.DemoError):
                bench.make_report({'code_only': [row(1), changed]}, host.name, 1000, 100000)


class WireTest(unittest.TestCase):
    def test_failed_shutdown_reaps_the_standalone_host(self):
        class LocalDemo:
            def __init__(self, path):
                self.op_dir = path

            def spawn(self, role, argv, pass_fd=None, **kw):
                return subprocess.Popen(argv, **kw)

            def operator_env(self):
                return None

        with tempfile.TemporaryDirectory() as tmp:
            host = subprocess.Popen(['/usr/bin/sleep', '30'])
            try:
                with self.assertRaises(bench.DemoError):
                    bench.Benchmark.stop_standalone(LocalDemo(tmp),
                                                    {'pid': host.pid, 'socket': str(Path(tmp, 'missing'))})
                self.assertIsNotNone(host.wait(timeout=10))
            finally:
                if host.poll() is None:
                    host.kill()
                    host.wait()

    def test_agent_bridge_preserves_blocking_mode_of_shared_descriptor(self):
        class LocalDemo:
            home = '/tmp'

            def spawn(self, role, argv, pass_fd=None, **kw):
                return subprocess.Popen(argv, pass_fds=(pass_fd,), **kw)

            def agent_env(self):
                return None

        agent, server = socket.socketpair()

        def serve():
            with server, server.makefile('rb') as stream:
                for line in stream:
                    request = json.loads(line)
                    response = {'v': 2, 'id': request['id'], 'ok': True, 'result': {}}
                    server.sendall(json.dumps(response).encode() + b'\n')

        thread = threading.Thread(target=serve)
        thread.start()
        rpc = bench.Rpc(LocalDemo(), 'agent', 2, fd=agent.fileno())
        try:
            rpc.call('inspect')
            self.assertTrue(os.get_blocking(agent.fileno()))
            # A separate client can still use the same delegated stream after the timer.
            agent.sendall(b'{"v":2,"id":"cli","method":"inspect","params":{}}\n')
            with agent.makefile('rb') as stream:
                self.assertEqual(json.loads(stream.readline())['id'], 'cli')
        finally:
            rpc.close()
            agent.close()
            thread.join(timeout=10)
        self.assertFalse(thread.is_alive())

    def test_persistent_bridge_reads_complete_replies_and_checks_errors(self):
        class LocalDemo:
            def __init__(self, path):
                self.op_dir = path

            def spawn(self, role, argv, pass_fd=None, **kw):
                return subprocess.Popen(argv, **kw)

            def operator_env(self):
                return None

        with tempfile.TemporaryDirectory() as tmp:
            path = str(Path(tmp, 'rpc.sock'))
            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            server.bind(path)
            server.listen()
            requests = []

            def serve():
                conn, _ = server.accept()
                with conn, conn.makefile('rb') as stream:
                    for line in stream:
                        request = json.loads(line)
                        requests.append(request)
                        response = {'v': 1, 'id': request['id'], 'ok': request['method'] != 'tick'}
                        response.update({'result': {'value': 42}} if response['ok'] else
                                        {'error': {'code': 'E_UNKNOWN_METHOD'}})
                        payload = json.dumps(response).encode() + b'\n'
                        conn.sendall(payload[:7])
                        conn.sendall(payload[7:])
                server.close()

            thread = threading.Thread(target=serve)
            thread.start()
            rpc = bench.Rpc(LocalDemo(tmp), 'operator', 1, path=path)
            try:
                elapsed, result = rpc.call('state', {'path': 'marker'})
                self.assertGreater(elapsed, 0)
                self.assertEqual(result['value'], 42)
                rpc.call('tick', error='E_UNKNOWN_METHOD')
            finally:
                rpc.close()
                thread.join(timeout=10)
            self.assertFalse(thread.is_alive())
            self.assertEqual([r['method'] for r in requests], ['state', 'tick'])
            self.assertNotEqual(requests[0]['id'], requests[1]['id'])


if __name__ == '__main__':
    unittest.main()
