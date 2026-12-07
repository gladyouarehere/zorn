#!/usr/bin/env python3
"""Deterministic map oracles and all seven implementations in the shared image."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import hashmap_bench as bench


class HashMapOracleTests(unittest.TestCase):
    def test_default_rounds_balance_every_starting_position_in_both_directions(self):
        languages = list(bench.LANGUAGES)
        self.assertEqual(bench.DEFAULT_ROUNDS, 2 * len(languages))
        for start in (0, len(languages)):
            rounds = [bench.common.rotation(languages, i) for i in range(start, start + len(languages))]
            for position in range(len(languages)):
                self.assertEqual({order[position] for order in rounds}, set(languages))

    def test_known_answers_and_odd_mixed_workload(self):
        one = bench.expected(1)
        self.assertEqual(one["insert_fresh"], (1, 267615716))
        self.assertEqual(one["update"], (2, 267615719))
        self.assertEqual(one["delete"], (1, 0))
        self.assertEqual(bench.expected(17)["lookup_mixed_zipf"], (50, 3341537825))
        self.assertEqual(bench.expected(17)["churn"], (17, 3341537830))

    def test_incorrect_result_fingerprint_time_and_rss_are_rejected(self):
        for result, fingerprint, ns, rss in ((0, 7, 1, 1), (3, 0, 1, 1), (3, 7, 0, 1), (3, 7, 1, 0)):
            process = subprocess.CompletedProcess([], 0, json.dumps({"result": result, "fingerprint": fingerprint, "ns": ns}),
                                                  f"__AL_PEAK_RSS_KIB__={rss}\n")
            with self.subTest(result=result, fingerprint=fingerprint, ns=ns, rss=rss), \
                 mock.patch.object(bench.subprocess, "run", return_value=process), self.assertRaises(ValueError):
                bench.sample(["driver"], "launcher", "Python", 3, "insert_fresh", (3, 7))


@unittest.skipUnless(os.environ.get("AGENTLANG"), "requires the shared benchmark image")
class HashMapIntegrationTests(unittest.TestCase):
    def test_all_languages_and_operations_agree_at_two_sizes(self):
        command = [sys.executable, "-IB", str(HERE / "hashmap_bench.py"), "--sizes", "17,1000", "--rounds", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["sizes"], [17, 1000])
        for n in report["sizes"]:
            size_report = report["sizes_results"][str(n)]
            self.assertEqual(set(size_report["implementations"]), set(bench.LANGUAGES))
            expected = bench.expected(n)
            for language, phases in size_report["implementations"].items():
                wanted = set(bench.PHASES)
                if language not in bench.PRESIZED: wanted.remove("insert_presized")
                self.assertEqual(set(phases), wanted)
                for phase, data in phases.items():
                    with self.subTest(size=n, language=language, phase=phase):
                        self.assertEqual(len(data["runs"]), 1)
                        run = data["runs"][0]
                        self.assertEqual((run["result"], run["fingerprint"]), expected[phase])
                        self.assertGreater(run["ns"], 0)
                        self.assertGreater(run["peak_rss_kib"], 0)
                        self.assertGreater(data["ns_per_operation_median"], 0)


if __name__ == "__main__":
    unittest.main()
