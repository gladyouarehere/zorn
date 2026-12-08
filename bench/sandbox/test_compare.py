"""Checks for the sandbox comparison's correctness gate and native control."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("sandbox_comparison", HERE / "compare.py")
compare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compare)


class ComparisonTests(unittest.TestCase):
    def test_every_frame_is_required_and_a_mismatch_is_rejected(self):
        expected = [f"{i:016x}" for i in range(compare.PATH_FRAMES)]
        compare.verify_checksums(expected, expected.copy(), "case")
        for index in (0, compare.PATH_FRAMES // 2, compare.PATH_FRAMES - 1):
            altered = expected.copy()
            altered[index] = "ffffffffffffffff"
            with self.subTest(frame=index), self.assertRaisesRegex(ValueError, f"frame {index}"):
                compare.verify_checksums(expected, altered, "case")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            compare.verify_checksums(expected, expected[:-1], "case")
        with self.assertRaisesRegex(ValueError, "did not produce changing"):
            compare.verify_checksums(["0" * 16] * compare.PATH_FRAMES,
                                     ["0" * 16] * compare.PATH_FRAMES, "case")

    def test_all_cases_validate_before_any_timing(self):
        calls = []
        def validate(case):
            calls.append(("validate", case))
            if case == "bad":
                raise ValueError("bad checksum")
            return case
        def measure(case, index):
            calls.append(("measure", case))
            return index
        with self.assertRaisesRegex(ValueError, "bad checksum"):
            compare.preflight_then_measure(["good", "bad"], validate, measure)
        self.assertEqual(calls, [("validate", "good"), ("validate", "bad")])
        calls.clear()
        _, measured = compare.preflight_then_measure(["a", "b"], validate, measure)
        self.assertEqual(measured, [0, 1])
        self.assertEqual(calls, [("validate", "a"), ("validate", "b"),
                                 ("measure", "a"), ("measure", "b")])

    def test_percentiles_and_reject_missing_samples(self):
        stats = compare.distribution(list(range(1, 101)))
        self.assertEqual(stats, {"p50_ns": 50.5, "p95_ns": 95, "p99_ns": 99, "max_ns": 100})
        sample = {"warmup_ns": [1] * compare.WARMUP, "latency_ns": [10] * compare.SAMPLES,
                  "schedule_lateness_ns": [0] * compare.SAMPLES,
                  "throughput_batch_ns": [100] * compare.BATCHES, "peak_rss_kib": 42}
        self.assertEqual(compare.summarize(sample)["uncapped_fps"][0],
                         compare.BATCH_FRAMES * 1_000_000_000 / 100)
        sample["latency_ns"] = sample["latency_ns"][:-1]
        with self.assertRaisesRegex(ValueError, "missing latency_ns"):
            compare.summarize(sample)


class ReferenceTests(unittest.TestCase):
    def test_compilers_produce_identical_changing_frames(self):
        with tempfile.TemporaryDirectory() as temp:
            outputs = []
            parent_memory = bytearray(96 * 1024 * 1024)
            parent_memory[-1] = 1
            for cc in compare.COMPILERS:
                exe = Path(temp) / cc
                subprocess.run([cc, *compare.C_FLAGS, str(compare.REFERENCE / "scene.c"),
                                str(compare.REFERENCE / "driver.c"), "-lm", "-o", str(exe)], check=True)
                run = subprocess.run([str(exe), "verify", "32", "18", "16"],
                                     check=True, capture_output=True, text=True)
                checksums = json.loads(run.stdout)["checksums"]
                self.assertEqual(len(checksums), 16)
                self.assertGreater(len(set(checksums)), 1)
                outputs.append(checksums)
                invalid = subprocess.run([str(exe), "verify", "0", "18", "1"], capture_output=True)
                self.assertNotEqual(invalid.returncode, 0)
                measured = subprocess.run([str(exe), "measure", "32", "18", "1", "1", "1", "1", "1000000"],
                                          check=True, capture_output=True, text=True)
                rss = json.loads(measured.stdout)["peak_rss_kib"]
                self.assertGreater(rss, 0)
                self.assertLess(rss, 64 * 1024, "RSS must exclude the larger launcher")
            self.assertEqual(*outputs)


if __name__ == "__main__":
    unittest.main()
