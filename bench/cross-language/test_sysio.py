#!/usr/bin/env python3
"""Check the sysio oracles, the harness's rejection of bad results, and every implementation."""
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import textwrap
import threading
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import sysio_bench as bench


def brute_checksum(size):
    s1 = s2 = 0
    for i in range(size):
        s1 += (i * 167 + 13) % 251
        s2 += s1
    return {"bytes": size, "s1": s1, "s2": s2}


def config(**overrides):
    values = dict(rounds=1, warmup_rounds=0, spawn_count=5, spawn_inflight=[1], pipe_mib=[1],
                  fanin_conns=[2], fanin_messages=20, fanin_warmup=2, fanin_size=64,
                  rpc_clients=[1], rpc_requests=10, rpc_warmup=1)
    values.update(overrides)
    return argparse.Namespace(**values)


# A comparison program that follows the protocol but reports what it is told to.
FAKE = textwrap.dedent("""
    import os, sys, json
    mode, behaviour = sys.argv[1], os.environ["FAKE_BEHAVIOUR"]
    print("READY", flush=True)
    assert sys.stdin.readline().strip() == "go"
    keep = []
    if behaviour == "leak":
        keep.append(os.pipe())
    if behaviour == "zombie":
        keep.append(os.posix_spawn(sys.executable, [sys.executable, "-c", "pass"], {}))
    size = int(sys.argv[3])
    s1 = s2 = 0
    for i in range(size):
        s1 += (i * 167 + 13) % 251
        s2 += s1
    if behaviour == "corrupt":
        s2 += 1
    print(json.dumps({"rounds": [{"bytes": size, "s1": s1, "s2": s2, "elapsed_ns": 1}]}), flush=True)
    for line in sys.stdin:
        if line.strip() == "exit":
            break
""")


class SysioTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="al-sysio-test-")
        cls.out = Path(cls.temp.name)
        cls.driver = cls.out / "driver"
        subprocess.run(["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                        str(bench.SRC / "driver.c"), "-o", str(cls.driver)], check=True)
        cls.fake = cls.out / "fake.py"
        cls.fake.write_text(FAKE)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def test_checksum_oracle_matches_the_definition(self):
        for size in (0, 1, 250, 251, 252, 502, 70001):
            with self.subTest(size=size):
                self.assertEqual(bench.checksum_oracle(size), brute_checksum(size))

    def test_exit_sum_and_percentiles(self):
        self.assertEqual(bench.exit_sum_oracle(253), sum(range(251)) + 0 + 1)
        self.assertEqual(bench.percentiles(list(range(1, 1001))),
                         {"p50": 500, "p95": 950, "p99": 990, "p99_9": 999})

    def run_fake(self, behaviour):
        old = os.environ.get("FAKE_BEHAVIOUR")
        os.environ["FAKE_BEHAVIOUR"] = behaviour
        try:
            return bench.run_pipe("Fake", config(pipe_mib=[1]), {"child": "/unused"},
                                  {"Fake": [sys.executable, "-IB", str(self.fake)]}, self.out, "pipe-read")
        finally:
            if old is None:
                del os.environ["FAKE_BEHAVIOUR"]
            else:
                os.environ["FAKE_BEHAVIOUR"] = old

    def test_a_correct_report_passes(self):
        result = self.run_fake("good")
        self.assertEqual(result["1"]["checksum_oracle"], bench.checksum_oracle(bench.MIB))

    def test_a_wrong_checksum_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "differs from oracle"):
            self.run_fake("corrupt")

    def test_a_leaked_pipe_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "leaked descriptors"):
            self.run_fake("leak")

    def test_an_unreaped_child_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "still has child processes"):
            self.run_fake("zombie")

    def test_the_driver_rejects_a_wrong_echo(self):
        server = socket.create_server(("127.0.0.1", 0))
        port = server.getsockname()[1]

        def corrupt_echo():
            conn, _ = server.accept()
            with conn:
                data = conn.recv(64)
                conn.sendall(bytes([data[0] ^ 1]) + data[1:])
                conn.recv(64)

        thread = threading.Thread(target=corrupt_echo)
        thread.start()
        try:
            p = subprocess.run([str(self.driver), "fanin", str(port), "1", "1", "1", "64"],
                               capture_output=True, text=True, timeout=60)
        finally:
            thread.join()
            server.close()
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("echoed byte 0 differs", p.stderr)

    def test_every_implementation_passes_every_check(self):
        command = [sys.executable, "-IB", str(HERE / "sysio_bench.py"), "--agentlang", os.environ["AGENTLANG"],
                   "--rounds", "1", "--warmup-rounds", "1", "--spawn-count", "20", "--spawn-inflight", "1", "16",
                   "--pipe-mib", "1", "--fanin-conns", "16", "256", "--fanin-messages", "1000",
                   "--fanin-warmup", "256", "--rpc-requests", "300", "--rpc-warmup", "20"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(set(report["runs"]), set(bench.IMPLEMENTATIONS))
        self.assertEqual(set(report["rpc_result_shapes"]), set(bench.IMPLEMENTATIONS))
        for name, runs in report["runs"].items():
            with self.subTest(implementation=name):
                self.assertEqual(set(runs), set(bench.WORKLOADS))
                self.assertEqual(set(runs["spawn"]), {"1", "16"})
                for tier in runs["spawn"].values():
                    self.assertEqual(len(tier["rounds"]), 2)
                    self.assertTrue(all(r["exit_sum"] == bench.exit_sum_oracle(20) for r in tier["rounds"]))
                for direction in ("pipe-read", "pipe-write"):
                    self.assertEqual(runs[direction]["1"]["checksum_oracle"], bench.checksum_oracle(bench.MIB))
                self.assertEqual(runs["fanin"]["16"]["messages"], 1000)
                if name == "agentlang":
                    self.assertIn("unsupported", runs["fanin"]["256"])
                    self.assertEqual(set(runs["spawn"]["1"]["broker_retries"]),
                                     {"busy_retries", "start_retries", "pipe_restarts"})
                else:
                    self.assertEqual(runs["fanin"]["256"]["connections"], 256)
                for method in ("ping", "state"):
                    self.assertEqual(runs["rpc"][method]["1"]["requests"], 300)
                    self.assertEqual(set(runs["rpc"][method]["1"]["latency_ns"]), {"p50", "p95", "p99", "p99_9"})


if __name__ == "__main__":
    unittest.main()
