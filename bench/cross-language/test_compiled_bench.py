"""Exercise optional compiled-runner discovery, validation and reporting."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import compiled_bench
import dynamic_bench
import run as runner


class CompiledBenchmarkTests(unittest.TestCase):
    def test_optional_tools_are_discovered_independently(self):
        with tempfile.TemporaryDirectory() as empty, mock.patch.dict(os.environ, {"PATH": empty}):
            tools = compiled_bench.discover_tools()
        self.assertEqual(compiled_bench.labels(tools), [])
        self.assertEqual(len(compiled_bench.missing_labels(tools)), 4)
        tools.update(dotnet="/dotnet", ocamlopt="/ocamlopt")
        self.assertEqual(compiled_bench.labels(tools), [".NET (CoreCLR)", ".NET (NativeAOT)", "OCaml"])
        self.assertEqual(compiled_bench.missing_labels(tools), ["SBCL"])

    def test_sweep_commands_scale_and_use_matched_kernels(self):
        case = runner.Case(50_000, 5133, 1, 1, 1, 1, 1, 1, 200)
        artifacts = {".NET (CoreCLR)": ["env", "DOTNET_TieredCompilation=1", "/jit"], "OCaml": ["/ocaml"]}
        commands, budgets = compiled_bench.commands(Path("/tmp/out"), artifacts, "sieve", case, True, 100, 8, 4)
        self.assertEqual(budgets, {".NET (CoreCLR)": (4, 2), "OCaml": (4, 2)})
        self.assertEqual(commands["OCaml"][-6:], ["sieve", "matched", "50000", "5133", "4", "2"])

    def test_measure_reports_samples_and_rejects_bad_runtime_or_budget(self):
        label = ".NET (CoreCLR)"
        sample = {"result": 669, "result_final": 669, "first_ns": 500, "cold_process_ns": 5000,
                  "cold_startup_ns": 4500, "warmup_ns": [500, 100], "warmup_median_ns": 300,
                  "steady_ns": [20, 30], "ns_per_step": [25], "peak_rss_kib": 40000,
                  "warmup_stable": False, "runtime": {"engine": "dotnet", "jit_enabled": True}}
        case = runner.Case(5000, 669, 1, 1, 1, 1, 1, 1)
        info = {"version": "10", "binary_bytes": 100, "binary_files": {"CrossLanguage": 100}}
        with mock.patch.object(dynamic_bench, "sample", return_value=sample):
            report = runner.measure("sieve", case, {label: ["rss", "jit"]}, [label], 1, [], None,
                                    compiled_languages=[label], compiled_budgets={label: (2, 2)},
                                    compiled_builds={label: info})
            summary = report["compiled"][label]
            self.assertEqual(summary["binary_bytes"], 100)
            self.assertEqual(summary["cold_process_ns"]["median"], 5000)
            self.assertEqual(summary["warmup_ns"]["median"], 300)
            self.assertEqual(summary["warm_ns"]["median"], 25)
            self.assertEqual(summary["cold_startup_ns"]["median"], 4500)
            self.assertEqual(summary["peak_rss_kib"]["median"], 40000)
            self.assertEqual(report["median_ns"][label], 25)
            with self.assertRaisesRegex(ValueError, "sample count"):
                runner.measure("sieve", case, {label: ["rss", "jit"]}, [label], 1, [], None,
                               compiled_languages=[label], compiled_budgets={label: (2, 1)},
                               compiled_builds={label: info})
            bad = {**sample, "runtime": {"engine": "dotnet", "jit_enabled": False}}
            with mock.patch.object(dynamic_bench, "sample", return_value=bad), self.assertRaisesRegex(ValueError, "runtime metadata"):
                compiled_bench.sample(["rss", "jit"], label)
