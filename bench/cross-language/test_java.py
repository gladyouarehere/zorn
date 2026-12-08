#!/usr/bin/env python3
"""Exercise the Java adapter against a pinned AWFY checkout when one is supplied."""
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("cross_language_run", HERE / "run.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class ToolDetectionTests(unittest.TestCase):
    def test_java_is_optional_when_neither_tool_is_in_path(self):
        with tempfile.TemporaryDirectory() as empty, mock.patch.dict(os.environ, {"PATH": empty}):
            self.assertEqual(runner.java_tools(), {"java": None, "javac": None})

    def test_java_is_optional_when_only_one_tool_is_in_path(self):
        with tempfile.TemporaryDirectory() as partial, mock.patch.dict(os.environ, {"PATH": partial}):
            java = Path(partial) / "java"
            java.symlink_to(sys.executable)
            self.assertEqual(runner.java_tools(), {"java": str(java), "javac": None})


class JavaSampleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.launcher = Path(cls.directory.name) / "storage_rss"
        runner.output("gcc", *runner.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", cls.launcher)

    def test_java_measurement_excludes_parent_rss_and_preserves_gc_log(self):
        allocation = bytearray(96 * 1024 * 1024)
        allocation[::4096] = b"x" * len(allocation[::4096])
        command = ["/bin/sh", "-c",
                   """printf '%s\\n' '{"result":669,"warmup_stable":false}' '{"result_final":669,"steady_ns":[2]}'
                   printf 'Using G1\\nGC(0) Pause Young\\n' >&2"""]
        case = runner.Case(5000, 669, 1, 1, 1, 1, 1, 1)
        report = runner.measure("sieve", case, {"Java (matched)": command},
                                ["Java (matched)"], 1, [], self.launcher)
        sample, = report["java"]["Java (matched)"]["runs"]
        self.assertLess(sample["peak_rss_kib"], len(allocation) // 1024)
        self.assertEqual(sample["gc_log"], ["Using G1", "GC(0) Pause Young"])
        self.assertEqual(sample["gc_pause_count"], 1)

    def test_failures_preserve_exit_status_and_stderr(self):
        for script, status in (("exit 42", 42), ("exit 143", 143), ("kill -TERM $$", -15)):
            command = ["/bin/sh", "-c", "printf 'failed\\n' >&2; " + script]
            with self.subTest(script=script), self.assertRaises(RuntimeError) as error:
                runner.java_sample(command, self.launcher)
            self.assertEqual(str(error.exception), f"Java benchmark failed (exit {status}):\nfailed\n")

    def test_launcher_preserves_existing_signal_error_protocol(self):
        result = subprocess.run([self.launcher, "/bin/sh", "-c", "printf 'failed\\n' >&2; kill -TERM $$"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 143)
        self.assertTrue(result.stderr.startswith("failed\n\n__ZORN_PEAK_RSS_KIB__="))
        self.assertNotIn("__ZORN_CHILD_SIGNAL__", result.stderr)

    def test_success_without_rss_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "did not report peak RSS"):
            runner.java_sample(["/bin/true"], "/bin/true")


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and shutil.which("java") and shutil.which("javac"),
                     "requires AWFY_CHECKOUT and OpenJDK")
class JavaBenchmarkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.classes = Path(cls.directory.name)
        cls.launcher = cls.classes / "storage_rss"
        runner.output("gcc", *runner.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", cls.launcher)
        checkout = Path(os.environ["AWFY_CHECKOUT"])
        if runner.output("git", "-C", checkout, "rev-parse", "HEAD") != runner.UPSTREAM:
            raise AssertionError("AWFY checkout has the wrong revision")
        source = checkout / "benchmarks/Java/src"
        runner.output("javac", "-d", cls.classes, *(source / f"{name}.java"
                      for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Permute")),
                      HERE / "CrossLanguageJava.java")

    def command(self, name, variant, size, expected):
        return ["java", *runner.JAVA_FLAGS, "-cp", self.classes, "CrossLanguageJava",
                name, variant, str(size), str(expected), "3", "2"]

    def test_upstream_and_matched_workloads_match_shared_oracles(self):
        for name, (size, expected, *_) in runner.CASES.items():
            for variant in ("upstream", "matched"):
                with self.subTest(workload=name, variant=variant):
                    sample = runner.java_sample(self.command(name, variant, size, expected), self.launcher)
                    self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))
                    self.assertEqual(len(sample["warmup_ns"]), 3)
                    self.assertEqual(len(sample["steady_ns"]), 2)
                    self.assertFalse(sample["warmup_stable"])
                    self.assertEqual(sample["first_ns"], sample["warmup_ns"][0])
                    self.assertGreaterEqual(sample["cold_process_ns"], sample["first_ns"])
                    self.assertGreater(sample["peak_rss_kib"], 0)
                    self.assertTrue(sample["tiered_compilation"])
                    self.assertTrue(sample["gc"])
                    self.assertGreaterEqual(sample["gc_pause_count"], 0)
                    self.assertTrue(sample["allocated_bytes"] is None or sample["allocated_bytes"] >= 0)
                    self.assertIn("-XX:+TieredCompilation", sample["input_arguments"])

    def test_matched_workloads_use_runtime_sizes(self):
        for name, size, expected in (("sieve", 50_000, 5133), ("queens", 12, 1), ("mandelbrot", 500, 3233055),
                                     ("permute", 8, 623530)):
            with self.subTest(workload=name):
                sample = runner.java_sample(self.command(name, "matched", size, expected), self.launcher)
                self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))

    def test_wrong_oracle_and_fixed_upstream_size_fail(self):
        for command in (self.command("sieve", "upstream", 5000, 0),
                        self.command("sieve", "upstream", 4999, 669),
                        self.command("queens", "upstream", 7, 1),
                        self.command("permute", "upstream", 7, 69281),
                        self.command("permute", "matched", 12, 10_699_776_686)):
            with self.subTest(command=command), self.assertRaises(RuntimeError):
                runner.java_sample(command, self.launcher)

    def test_warmup_stability_is_reported_from_the_recorded_curve(self):
        command = self.command("sieve", "matched", 5000, 669)
        command[-2:] = ["200", "2"]
        sample = runner.java_sample(command, self.launcher)
        times = sample["warmup_ns"]
        if sample["warmup_stable"]:
            self.assertGreaterEqual(len(times), 150)
            self.assertEqual(len(times) % 50, 0)
            medians = []
            for start in range(len(times) - 150, len(times), 50):
                window = sorted(times[start:start + 50])
                medians.append((window[24] + window[25]) // 2)
            self.assertLessEqual(max(medians), min(medians) * 1.10)
        else:
            self.assertEqual(len(times), 200)


if __name__ == "__main__":
    unittest.main()
