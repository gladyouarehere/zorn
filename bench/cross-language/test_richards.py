"""Exercise the full Richards scheduler and both published count oracles."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).resolve().parent


class RichardsTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                         "requires the shared benchmark container")
    def test_all_implementations_at_both_idle_counts(self):
        for idle, queued, held in ((1000, 2322, 928), (10000, 23246, 9297)):
            with self.subTest(idle=idle):
                command = [sys.executable, "-IB", str(HERE / "richards_bench.py"), os.environ["AWFY_CHECKOUT"],
                           "--idle-count", str(idle), "--rounds", "1", "--samples", "2", "--warmup", "2",
                           "--java-warmup", "2"]
                report = json.loads(subprocess.check_output(command, text=True))
                self.assertEqual((report["idle_count"], report["expected_queue_count"], report["expected_hold_count"]),
                                 (idle, queued, held))
                self.assertEqual(set(report["implementations"]), {
                    "agentlang (arena)", "C++ (upstream)", "Rust", "Go", "Java (upstream)",
                    "Node.js (upstream)", "Python (upstream)",
                })
                expected = (queued << 32) | held
                for language, result in report["implementations"].items():
                    with self.subTest(implementation=language):
                        run, = result["runs"]
                        self.assertEqual((run["result"], run["result_final"]), (expected, expected))
                        self.assertEqual(len(run["ns_per_step"]), 2)
                        self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                        self.assertGreater(run["peak_rss_kib"], 0)
                        self.assertIsNone(run["branch_counters"])
