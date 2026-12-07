#!/usr/bin/env python3
"""Exercise the sustained HTTP load oracle and every server implementation."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import http_load_bench as bench


class WrongBody(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "3")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(b"bad")
        self.close_connection = True

    def log_message(self, *_):
        pass


class HttpLoadTests(unittest.TestCase):
    def test_tail_percentiles_are_nearest_rank(self):
        self.assertEqual(bench.percentiles(list(range(1, 1001))),
                         {"p50": 500, "p95": 950, "p99": 990, "p99_9": 999})
        with self.assertRaises(ValueError):
            bench.percentiles([])

    def test_wrong_response_bytes_fail_the_load(self):
        server = HTTPServer(("127.0.0.1", 0), WrongBody)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            with self.assertRaisesRegex(ValueError, "byte oracle"):
                bench.phase(server.server_port, 1, 1, "close", b"ok\n")
        finally:
            server.shutdown()
            server.server_close()
            thread.join()

    def test_all_servers_validate_bodies_counters_modes_and_rejections(self):
        command = [sys.executable, "-IB", str(HERE / "http_load_bench.py"),
                   "--agentlang", os.environ["AGENTLANG"], "--samples", "8", "--warmup", "2",
                   "--levels", "1", "8"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertFalse(report["qualifying_request_count"])
        self.assertEqual(set(report["runs"]), set(bench.IMPLEMENTATIONS))
        for name, variants in report["runs"].items():
            with self.subTest(implementation=name):
                self.assertEqual(set(variants), {"single"} if name == "agentlang" else {"single", "multi"})
                for sizes in variants.values():
                    for entry in sizes.values():
                        self.assertEqual(set(entry["rejections"]), {"malformed", "oversized"})
                        self.assertIn("close", entry["tiers"])
                        self.assertIn("keep-alive", entry["tiers"])
                        if name == "agentlang":
                            self.assertIn("unsupported", entry["tiers"]["keep-alive"])
                        for mode, levels in entry["tiers"].items():
                            if mode == "keep-alive" and name == "agentlang":
                                continue
                            self.assertEqual(set(levels), {"1", "8"})
                            for sample in levels.values():
                                self.assertEqual(sample["requests"], 8)
                                self.assertEqual(sample["server_counter_after"] - sample["server_counter_before"], 8)
                                self.assertGreater(sample["requests_per_second"], 0)
                                self.assertGreater(sample["peak_rss_kib_sampled"], 0)
                                self.assertEqual(set(sample["latency_ns"]), {"p50", "p95", "p99", "p99_9"})


if __name__ == "__main__":
    unittest.main()
