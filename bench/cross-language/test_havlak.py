#!/usr/bin/env python3
"""AWFY Havlak: oracle, driver-contract and report checks for all seven implementations."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import havlak_bench as bench
import run as common

IMPLEMENTATIONS = {"zorn", "C++ (upstream)", "Rust", "Go", "Java (upstream)", "Node.js (upstream)",
                   "Python (upstream)"}


class ResultContractTests(unittest.TestCase):
    """Malformed driver output must fail the run instead of entering a report."""

    GOOD = {"result": bench.packed(1), "result_final": bench.packed(1), "ns_per_step": [5],
            "allocations": [{"gc_collections": 0}]}

    def test_oracle_table_matches_upstream_verify_result(self):
        self.assertEqual(bench.ORACLE, {15000: 46602, 1500: 6102, 150: 2052, 15: 1647, 1: 1605})
        self.assertEqual(bench.packed(1500), 6102 * 2**32 + 5213)
        self.assertLess(bench.packed(15000), 2**53)  # exact in JavaScript numbers

    def test_bad_results_are_rejected(self):
        fields = ("gc_collections",)
        self.assertEqual(bench.checked_result(dict(self.GOOD), 1, 1, fields, "good"), self.GOOD)
        for case in ({**self.GOOD, "result": bench.packed(15)}, {**self.GOOD, "result_final": 0},
                     {**self.GOOD, "ns_per_step": [0]}, {**self.GOOD, "ns_per_step": [5, 6]},
                     {**self.GOOD, "ns_per_step": [True]}, {**self.GOOD, "allocations": []},
                     {**self.GOOD, "allocations": [{"gc_collections": -1}]},
                     {**self.GOOD, "allocations": [{"gc_collections": 1.5}]},
                     {**self.GOOD, "allocations": [{"other": 1}]}, {**self.GOOD, "extra": 1}):
            with self.subTest(case=case), self.assertRaises(ValueError):
                bench.checked_result(case, 1, 1, fields, "bad")

    def test_profiles_require_one_positive_count_per_sample(self):
        fields = ("allocation_objects", "allocation_bytes")
        for payload in ({"result": bench.packed(1), "result_final": bench.packed(1),
                         "allocation_objects": [0], "allocation_bytes": [8]},
                        {"result": bench.packed(1), "result_final": bench.packed(1),
                         "allocation_objects": [3, 4], "allocation_bytes": [8]},
                        {"result": bench.packed(15), "result_final": bench.packed(1),
                         "allocation_objects": [3], "allocation_bytes": [8]},
                        {"result": bench.packed(1), "result_final": bench.packed(15),
                         "allocation_objects": [3], "allocation_bytes": [8]}):
            command = [sys.executable, "-c", "print(" + repr(json.dumps(payload)) + ")"]
            with self.subTest(payload=payload), self.assertRaises(ValueError):
                bench.run_profile(command, 1, 0, 1, fields, "fake")
        good = {"result": bench.packed(1), "result_final": bench.packed(1),
                "allocation_objects": [3], "allocation_bytes": [8]}
        command = [sys.executable, "-c", "print(" + repr(json.dumps(good)) + ")"]
        self.assertEqual(bench.run_profile(command, 1, 0, 1, fields, "fake"),
                         [{"allocation_objects": 3, "allocation_bytes": 8}])

    def test_python_driver_rejects_counts_without_an_oracle(self):
        for arguments in (["2", "0", "1"], ["1", "0", "0"], ["x", "0", "1"], ["+1", "0", "1"]):
            with self.subTest(arguments=arguments), self.assertRaises(SystemExit):
                bench.driver_counts(arguments)
        self.assertEqual(bench.driver_counts(["1500", "0", "2"]), (1500, 0, 2))


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("ZORN"),
                     "requires the shared benchmark image and pinned checkout")
class HavlakTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="havlak-tests-")
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.out = Path(cls.tmp.name)
        cls.upstream = Path(os.environ["AWFY_CHECKOUT"])
        cls.cli = Path(os.environ["ZORN"])
        cls.commands, cls.profiles, cls.launcher, _ = bench.build(cls.out, cls.upstream, cls.cli, common)

    def test_launcher_reports_rss_and_cpu_and_fails_bad_processes(self):
        good = json.dumps(ResultContractTests.GOOD)
        result = bench.run_timed([sys.executable, "-c", f"print({good!r})"], self.launcher, 1, 0, 1,
                                 ("gc_collections",), "fake")
        self.assertGreater(result["peak_rss_kib"], 0)
        self.assertEqual(set(result["process"]), set(bench.PROCESS_FIELDS))
        with self.assertRaises(RuntimeError):
            bench.run_timed([sys.executable, "-c", f"print({good!r}); raise SystemExit(3)"], self.launcher,
                            1, 0, 1, ("gc_collections",), "failing")
        with self.assertRaises(ValueError):
            bench.run_timed([sys.executable, "-c", f"print({good!r}); print({good!r})"], self.launcher,
                            1, 0, 1, ("gc_collections",), "two lines")

    def test_zorn_host_and_launcher_build_warning_free_with_clang(self):
        steady = common.steady
        sources = [bench.ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
        providers = [bench.ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
        subprocess.run(["clang", *steady.HOST_FLAGS, "-I", bench.ROOT / "runtime/include", "-I",
                        bench.ROOT / "bench/ref", HERE / "havlak_host.c", *sources, *providers, "-o",
                        self.out / "havlak_host_clang", "-pthread", "-ldl", "-lm",
                        "-Wl," + ",".join("--wrap=" + name for name in bench.WRAPPED)],
                       check=True, capture_output=True, text=True)
        subprocess.run(["clang", *steady.HOST_FLAGS, HERE / "havlak_rusage.c", "-o", self.out / "rusage_clang"],
                       check=True, capture_output=True, text=True)

    def test_every_implementation_matches_the_other_oracle_sizes(self):
        # Inner 1 is covered end to end below and 1500 by the benchmark defaults.
        for inner in (15, 150, 15000):
            for name, command in self.commands.items():
                with self.subTest(implementation=name, inner=inner):
                    result = bench.run_timed(command, self.launcher, inner, 0, 1, bench.ALLOCATIONS[name][0], name)
                    self.assertEqual(result["result"], bench.packed(inner))

    def test_every_driver_rejects_counts_without_an_oracle(self):
        drivers = {**self.commands, **{name + " profile": command for name, command in self.profiles.items()}}
        for name, command in drivers.items():
            for arguments in (["2", "0", "1"], ["1", "0", "0"], ["x", "0", "1"], ["1", "0"]):
                with self.subTest(driver=name, arguments=arguments):
                    result = subprocess.run([*map(str, command), *arguments], capture_output=True, text=True)
                    self.assertNotEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout, "")

    def test_node_profile_requires_startup_flags(self):
        flag = "--disable-optimizing-compilers"
        driver = [HERE / "havlak.js", "--profile", self.upstream / "benchmarks/JavaScript", "1", "0", "1"]
        for supplied in ([], ["--no-disable-optimizing-compilers"],
                         [flag, "--no-disable-optimizing-compilers"], [flag, flag]):
            with self.subTest(flags=supplied):
                result = subprocess.run(["node", *supplied, *map(str, driver)], capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn("profile requires Node startup flag", result.stderr)

    def test_node_profile_rejects_bad_oracles(self):
        with tempfile.TemporaryDirectory(prefix="havlak-bad-oracle-") as directory:
            (Path(directory) / "havlak.js").write_text(
                "class Havlak {}\nclass LoopTesterApp { main() { return [0, 0]; } }\n"
                "exports.newInstance = () => new Havlak();\n", encoding="utf-8")
            for warmup in ("0", "1"):
                with self.subTest(warmup=warmup):
                    result = subprocess.run(
                        ["node", "--disable-optimizing-compilers", str(HERE / "havlak.js"), "--profile",
                         directory, "1", warmup, "1"], capture_output=True, text=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")
                    self.assertIn("Havlak oracle mismatch", result.stderr)

    def test_all_seven_implementations_report_latency_allocations_and_rss(self):
        command = [sys.executable, "-IB", str(HERE / "havlak_bench.py"), str(self.upstream),
                   "--zorn", str(self.cli), "--inner", "1", "--rounds", "1", "--samples", "1",
                   "--warmup", "1", "--profile-samples", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["expected"], {"loops": 1605, "nodes": 5213, "result": bench.packed(1)})
        self.assertEqual(report["main_arguments"], [1, 50, 10, 10, 5])
        self.assertEqual(set(report["implementations"]), IMPLEMENTATIONS)
        self.assertEqual(report["conditions_before"], report["conditions_after"])
        self.assertEqual(len(report["order"]), 1)
        self.assertEqual(set(report["order"][0]), IMPLEMENTATIONS)
        for name in bench.SOURCES:
            self.assertIn(f"bench/cross-language/{name}", report["sha256"])
        for name, entry in report["implementations"].items():
            with self.subTest(implementation=name):
                run = entry["runs"][0]
                self.assertEqual((run["result"], run["result_final"]), (bench.packed(1), bench.packed(1)))
                self.assertEqual(len(run["ns_per_step"]), 1)
                self.assertGreater(run["peak_rss_kib"], 0)
                self.assertGreater(run["process"]["user_ns"] + run["process"]["system_ns"], 0)
                fields = bench.ALLOCATIONS[name][0]
                self.assertEqual(set(entry["allocations"]), set(fields))
                self.assertGreater(entry["allocations"][fields[0]]["median"], 0)
        agent = report["implementations"]["zorn"]["runs"][0]["allocations"][0]
        # The step destroys its app, so every block it maps is unmapped again before it returns.
        self.assertEqual(agent["mmap_calls"], agent["munmap_calls"])
        self.assertGreaterEqual(agent["peak_mapped_bytes"], agent["peak_live_bytes"])
        self.assertGreater(agent["alloc_calls"] + agent["realloc_calls"], 100000)
        # Rust and upstream C++ destroy the app inside the timed region, as zorn does.
        rust = report["implementations"]["Rust"]["runs"][0]["allocations"][0]
        self.assertEqual(rust["alloc_calls"], rust["dealloc_calls"])
        cpp = report["implementations"]["C++ (upstream)"]["runs"][0]["allocations"][0]
        self.assertEqual(cpp["new_calls"], cpp["delete_calls"])
        self.assertGreater(report["implementations"]["Go"]["runs"][0]["allocations"][0]["mallocs"], 100000)
        self.assertGreater(
            report["implementations"]["Java (upstream)"]["runs"][0]["allocations"][0]["thread_allocated_bytes"], 0)
        self.assertGreater(
            report["implementations"]["Node.js (upstream)"]["runs"][0]["allocations"][0]["v8_allocated_bytes"], 0)
        self.assertEqual(set(report["profiles"]), set(bench.PROFILES))
        self.assertIn("--disable-optimizing-compilers", report["profile_scope"]["Node.js (upstream)"])
        for name, profile in report["profiles"].items():
            with self.subTest(profile=name):
                fields = bench.PROFILES[name][0]
                self.assertEqual(len(profile["samples"]), 1)
                self.assertGreater(profile["samples"][0][fields[0]], 100000)
                if name != "Python (upstream)":
                    self.assertGreater(profile["samples"][0]["allocation_bytes"], 0)


if __name__ == "__main__":
    unittest.main()
