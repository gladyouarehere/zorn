"""Exercise the full DeltaBlue constraint solver across all languages and sizes."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import deltablue_bench as db


class DeltaBlueTests(unittest.TestCase):
    def test_oracle_formulas(self):
        self.assertEqual((db.chain_oracle(100), db.projection_oracle(100)), (5051, 347675))
        self.assertEqual((db.chain_oracle(500), db.projection_oracle(500)), (5451, 2745675))
        self.assertEqual((db.chain_oracle(1000), db.projection_oracle(1000)), (5951, 7993175))
        self.assertEqual(db.packed_oracle(100), (5051 << 32) | 347675)

    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                         "requires the shared benchmark container")
    def test_all_implementations_at_all_problem_sizes(self):
        command = [
            sys.executable, "-IB", str(HERE / "deltablue_bench.py"),
            os.environ["AWFY_CHECKOUT"],
            "--sizes", "100,500,1000",
            "--rounds", "1",
            "--samples", "2",
            "--warmup", "1",
            "--java-warmup", "2",
        ]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["sizes"], [100, 500, 1000])
        expected_langs = {
            "agentlang (arena)",
            "C++ (upstream)",
            "Rust",
            "Go",
            "Java (upstream)",
            "Node.js (upstream)",
            "Python (upstream)",
        }
        for size in (100, 500, 1000):
            with self.subTest(size=size):
                size_report = report["sizes_results"][str(size)]
                expected = db.packed_oracle(size)
                self.assertEqual(size_report["expected_chain"], db.chain_oracle(size))
                self.assertEqual(size_report["expected_projection"], db.projection_oracle(size))
                self.assertEqual(size_report["expected_packed"], expected)
                self.assertEqual(set(size_report["implementations"]), expected_langs)
                for language, result in size_report["implementations"].items():
                    with self.subTest(implementation=language):
                        run, = result["runs"]
                        self.assertEqual((run["result"], run["result_final"]), (expected, expected))
                        self.assertEqual(len(run["ns_per_step"]), 2)
                        self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                        self.assertGreater(run["peak_rss_kib"], 0)
