#!/usr/bin/env python3
"""Storage comparison oracles and optional cross-language smoke test."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
spec = importlib.util.spec_from_file_location("storage_bench", HERE / "storage_bench.py")
storage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(storage)


class StorageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.launcher = Path(cls.temporary.name) / "storage_rss"
        subprocess.check_call(["gcc", "-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                               str(HERE / "storage_rss.c"), "-o", str(cls.launcher)])

    def test_tail_statistics_use_nearest_rank(self):
        summary = storage.stats(list(range(1, 101)))
        self.assertEqual((summary["median"], summary["p95"], summary["p99"]), (50.5, 95, 99))
        self.assertEqual(summary["p99_minus_median"], 48.5)

    def test_wrong_pre_or_post_batch_oracle_is_rejected(self):
        for first, last in ((0, 5461), (5461, 0)):
            output = json.dumps({"result": first, "result_final": last, "ns_per_step": [1]})
            with self.subTest(first=first, last=last), self.assertRaises(ValueError):
                storage.sample([sys.executable, "-c", "print(" + repr(output) + ")"], self.launcher)

    def test_child_rss_excludes_the_python_parents_high_water_mark(self):
        allocation = bytearray(64 * 1024 * 1024)
        allocation[::4096] = b"x" * len(allocation[::4096])
        result = subprocess.run([self.launcher, "/bin/true"], capture_output=True, text=True, check=True)
        peak = int(result.stderr.split("__AL_PEAK_RSS_KIB__=")[-1])
        self.assertLess(peak, len(allocation) // 1024)

    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AL_STORAGE_TEST_BIN"),
                         "requires AWFY_CHECKOUT, AL_STORAGE_TEST_BIN and all benchmark toolchains")
    def test_all_implementations_report_oracles_and_individual_samples(self):
        command = [sys.executable, "-IB", str(HERE / "storage_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--agentlang", os.environ["AL_STORAGE_TEST_BIN"], "--rounds", "1", "--samples", "2", "--warmup", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(set(report["implementations"]), {
            "agentlang (fresh domain)", "C++ (upstream)", "Rust", "Go", "Java (upstream)",
            "Node.js (upstream)", "Python (upstream)"})
        self.assertGreater(report["go"]["binary_bytes"], 0)
        go = report["implementations"]["Go"]["runs"][0]
        self.assertGreater(go["memstats"]["mallocs"], 0)
        self.assertIn("num_gc", go["memstats"])
        self.assertGreater(go["cold_process_ns"], 0)
        for name, result in report["implementations"].items():
            with self.subTest(implementation=name):
                run = result["runs"][0]
                self.assertEqual((run["result"], run["result_final"]), (5461, 5461))
                self.assertEqual(len(run["ns_per_step"]), 2)
                self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                self.assertGreater(run["peak_rss_kib"], 0)


if __name__ == "__main__":
    unittest.main()
