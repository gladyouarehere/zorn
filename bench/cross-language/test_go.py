"""Check the Go runner's runtime inputs and byte oracles."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest

import application_bench as apps
import audit
import go_bench
import run as common


class GoTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.out = Path(temporary.name)
        cls.go, _ = go_bench.build(cls.out)
        cls.launcher = cls.out / "storage_rss"
        common.output("gcc", *common.steady.HOST_FLAGS,
                      common.HERE / "storage_rss.c", "-o", cls.launcher)

    def test_numeric_input_and_shared_oracle(self):
        for name, size, expected in (("sieve", 50_000, 5133), ("queens", 12, 1),
                                     ("mandelbrot", 130, 232154), ("permute", 8, 623530)):
            with self.subTest(workload=name):
                sample = go_bench.sample([self.go, name, str(size), str(expected), "1", "3", "2"], self.launcher)
                self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))
                self.assertEqual(len(sample["ns_per_step"]), 2)
        with self.assertRaisesRegex(RuntimeError, "oracle mismatch"):
            go_bench.sample([self.go, "sieve", "30", "11", "1", "1", "1"], self.launcher)
        with self.assertRaisesRegex(RuntimeError, "invalid integer argument"):
            go_bench.sample([self.go, "permute", "12", "1", "1", "1", "1"], self.launcher)

    def test_audit_reads_go_samples_and_probes_runtime_sizes(self):
        command = [self.go, "sieve", "5000", "669", "1", "4", "2"]
        sample = go_bench.sample(command, self.launcher)
        self.assertEqual(audit.batch_ns(command, "Go", "sieve", sample), 4 * sum(sample["ns_per_step"]))
        result = audit.runtime_check(command, "Go", 5000, 669, 997, 168, self.out)
        self.assertEqual(result["status"], "pass", result)

    def test_word_count_checks_utf8_across_chunks_and_grows_the_map(self):
        data, oracle = self.out / "input.txt", self.out / "oracle.txt"
        text = "a" * 4095 + "β\u00a0alpha\u3000café\n" + "a b c d e f g h i j café αβ"
        data.write_bytes(text.encode())
        oracle.write_bytes(apps.word_fixture(text))
        command = [self.go, "word-count", data, oracle, "1", "2"]
        result = go_bench.sample(command, self.launcher)
        self.assertEqual(result["result_final"], oracle.stat().st_size)
        oracle.write_bytes(b"wrong\n")
        with self.assertRaisesRegex(RuntimeError, "byte oracle mismatch"):
            go_bench.sample(command, self.launcher)
        data.write_bytes(b"malformed\xc3")
        with self.assertRaisesRegex(RuntimeError, "not valid UTF-8"):
            go_bench.sample(command, self.launcher)


@unittest.skipUnless(os.environ.get("AGENTLANG"), "requires agentlang built by the shared Docker wrapper")
class ApplicationReportTests(unittest.TestCase):
    def test_word_count_and_http_share_verified_fixtures(self):
        report = json.loads(common.output(sys.executable, "-IB", common.HERE / "application_bench.py",
                                          "--rounds", "2", "--warmup", "1", "--samples", "1"))
        self.assertEqual(report["order"], [["agentlang", "Go"], ["Go", "agentlang"]])
        for workload, expected_samples in (("word_count", 1), ("http", 2 * apps.REQUESTS)):
            with self.subTest(workload=workload):
                implementations = report["workloads"][workload]
                for label in report["order"][0]:
                    runs = implementations[label]["runs"]
                    self.assertEqual(len(runs), 2)
                    self.assertTrue(all(len(run["ns_per_step"]) == expected_samples for run in runs))
                for run in implementations["Go"]["runs"]:
                    self.assertGreater(run["cold_process_ns"], 0)
                    self.assertGreater(run["peak_rss_kib"], 0)
                    self.assertIn("total_alloc_bytes", run["memstats"])
                    self.assertIn("gc_log", run)
