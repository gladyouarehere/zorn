"""Exercise the Towers oracle and teardown across timed and warmup invocations."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).resolve().parent


class TowersTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                         "requires the shared benchmark container")
    def test_all_implementations_report_oracles_and_individual_samples(self):
        command = [sys.executable, "-IB", str(HERE / "towers_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--rounds", "1", "--samples", "2", "--warmup", "2"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual((report["disks_moved"], report["expected"]), (13, 8191))
        self.assertGreater(report["go"]["binary_bytes"], 0)
        self.assertEqual(set(report["implementations"]), {
            "agentlang (arena)", "C++ (heap)", "C++ (arena)", "Rust (heap)", "Rust (arena)",
            "Go", "Java (upstream)", "Node.js (upstream)", "Python (upstream)",
        })
        for language, result in report["implementations"].items():
            with self.subTest(implementation=language):
                run, = result["runs"]
                self.assertEqual((run["result"], run["result_final"]), (8191, 8191))
                self.assertEqual(len(run["ns_per_step"]), 2)
                self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                self.assertGreater(run["peak_rss_kib"], 0)
                if language == "Go":
                    self.assertGreater(run["cold_startup_ns"], 0)
                    self.assertIn("mallocs", run["memstats"])
