"""Check the ECS oracle, frame statistics and all container implementations."""

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import unittest

RUNNER = Path(__file__).with_name("ecs") / "run.py"
spec = importlib.util.spec_from_file_location("ecs_run", RUNNER)
ecs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ecs)


class EcsTests(unittest.TestCase):
    def test_oracle_before_and_after_stale_delivery(self):
        for ticks, expected in ((0, "15a189ad1622d5d0"), (1, "63fe1f28c4bbf4f8"),
                                (4, "0c5fb254f6161f00"), (5, "d28b3bb300663d1f"),
                                (9, "aac0e2d1d2b96969")):
            with self.subTest(ticks=ticks):
                self.assertEqual(ecs.oracle(1027, ticks), expected)

    def test_percentiles_keep_individual_frames_and_jitter(self):
        self.assertEqual(ecs.stats(range(1, 1001)), {
            "median": 500.5, "p95": 950, "p99_9": 999, "max": 1000,
            "p99_9_minus_median": 498.5, "max_minus_median": 499.5,
        })

    def test_all_implementations_agree_on_timed_world(self):
        # Eleven total ticks exercise two stale deliveries per lane for three buckets.
        command = [sys.executable, "-IB", str(RUNNER), "--sizes", "100003",
                   "--warmup", "2", "--ticks", "9", "--rounds", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["affinity"], [report["cpu"]])
        self.assertEqual(tuple(report["implementations"]), ecs.IMPLEMENTATIONS)
        workload, = report["workloads"]
        self.assertEqual(workload["entities"], 100003)
        self.assertEqual(workload["ticks"], 11)
        self.assertEqual(workload["live_events"], 10 * 256)
        self.assertEqual(workload["stale_events"], 7 * 256)
        self.assertEqual(workload["expected_checksum"], "481db40d589c3aa6")
        self.assertEqual(tuple(workload["results"]), ecs.IMPLEMENTATIONS)
        for label, row in workload["results"].items():
            with self.subTest(implementation=label):
                run, = row["runs"]
                self.assertEqual(run["checksum"], workload["expected_checksum"])
                self.assertEqual(len(run["frame_ns"]), 9)
                self.assertTrue(all(frame > 0 for frame in run["frame_ns"]))
                self.assertEqual(row["frame_ns"], ecs.stats(run["frame_ns"]))
                self.assertGreater(row["peak_rss_kib"], 0)
