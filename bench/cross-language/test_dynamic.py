"""Exercise the LuaJIT, PUC-Rio Lua, CPython, PyPy, and Ruby (with/without YJIT) runners."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import dynamic_bench
import run as runner

HERE = Path(__file__).resolve().parent


class DynamicDetectionTests(unittest.TestCase):
    def test_optional_runtimes_and_yjit_are_discovered_independently(self):
        with tempfile.TemporaryDirectory() as empty, mock.patch.dict(os.environ, {"PATH": empty}):
            tools = dynamic_bench.discover_tools()
            self.assertEqual(tools, {spec.key: None for spec in dynamic_bench.RUNTIMES})
            self.assertEqual(dynamic_bench.labels(tools), [])
            self.assertEqual(dynamic_bench.missing_labels(tools),
                             ["LuaJIT", "Lua", "CPython", "PyPy", "Ruby", "Ruby (YJIT)"])
            tools.update(luajit="/luajit", lua="/lua", cpython="/python3", ruby="/ruby")
            self.assertEqual(dynamic_bench.labels(tools), ["LuaJIT", "Lua", "CPython", "Ruby"])
            self.assertEqual(dynamic_bench.missing_labels(tools), ["PyPy", "Ruby (YJIT)"])
            tools.update(pypy="/pypy3", ruby_yjit="/ruby")
            self.assertEqual(dynamic_bench.labels(tools),
                             ["LuaJIT", "Lua", "CPython", "PyPy", "Ruby", "Ruby (YJIT)"])
            self.assertEqual(dynamic_bench.missing_labels(tools), [])

    def test_sweep_budgets_and_commands_scale_by_work(self):
        tools = {spec.key: f"/{spec.binary}" for spec in dynamic_bench.RUNTIMES}
        case = runner.Case(50_000, 5133, 1, 1, 1, 1, 1, 1, 200)
        cmds, budgets = dynamic_bench.commands(
            Path("/tmp/out"), tools, Path("/tmp/awfy"), "sieve", case, sweep_mode=True,
            lua_clock=Path("/tmp/out/zorn_lua_clock.so"), base_work=100,
        )
        self.assertEqual(set(cmds), set(dynamic_bench.labels(tools)))
        self.assertEqual(budgets["LuaJIT"], (500, 50))
        self.assertEqual(budgets["Lua"], (16, 16))
        self.assertEqual(budgets["CPython"], (16, 16))
        self.assertEqual(budgets["PyPy"], (500, 50))
        self.assertEqual(budgets["Ruby"], (16, 16))
        self.assertEqual(budgets["Ruby (YJIT)"], (500, 50))
        self.assertEqual(cmds["Lua"][-1], Path("/tmp/out/zorn_lua_clock.so"))
        self.assertEqual(cmds["LuaJIT"][-1], "none")
        self.assertIn("--disable-yjit", cmds["Ruby"])
        self.assertIn("--yjit", cmds["Ruby (YJIT)"])
        self.assertEqual(cmds["CPython"][-5], "matched")

    def test_measure_summarizes_cold_warmup_warm_and_checks_sample_count(self):
        case = runner.Case(5000, 669, 1, 1, 1, 1, 1, 1)
        label = "PyPy"
        sample = {
            "result": 669, "result_final": 669,
            "first_ns": 500, "cold_process_ns": 5000,
            "warmup_ns": [500, 100, 50], "warmup_median_ns": 100,
            "steady_ns": [20, 30], "warm_median_ns": 25, "ns_per_step": [25],
            "peak_rss_kib": 40_000, "warmup_stable": True,
        }
        with mock.patch.object(dynamic_bench, "sample", return_value=sample):
            report = runner.measure(
                "sieve", case, {label: ["rss", "pypy3", "-IB", "adapter.py"]}, [label], 1, [], None,
                dynamic_languages=[label], dynamic_budgets={label: (3, 2)},
                dynamic_versions={"pypy": "Python 3.12 [PyPy 8.1.1]"},
            )
        summary = report["dynamic"][label]
        self.assertEqual(summary["version"], "Python 3.12 [PyPy 8.1.1]")
        self.assertEqual(summary["flags"], ["-IB"])
        self.assertEqual(summary["cold_process_ns"]["median"], 5000)
        self.assertEqual(summary["cold_first_ns"]["median"], 500)
        self.assertEqual(summary["warmup_ns"]["median"], 100)
        self.assertEqual(summary["warmup_run_median_ns"]["median"], 100)
        self.assertEqual(summary["warm_ns"]["median"], 25)
        self.assertEqual(summary["warm_run_median_ns"]["median"], 25)
        self.assertEqual(summary["peak_rss_kib"]["median"], 40_000)
        self.assertEqual(summary["stable_runs"], 1)
        self.assertEqual(report["median_ns"][label], 25)
        with mock.patch.object(dynamic_bench, "sample", return_value=sample), \
                self.assertRaisesRegex(ValueError, "sample count"):
            runner.measure(
                "sieve", case, {label: ["rss", "pypy3"]}, [label], 1, [], None,
                dynamic_languages=[label], dynamic_budgets={label: (3, 1)},
            )

    def test_runtime_metadata_verification_rejects_mismatched_jit_mode(self):
        for label, bad in (
            ("LuaJIT", {"engine": "LuaJIT", "jit_enabled": False}),
            ("Lua", {"engine": "Lua", "jit_enabled": True}),
            ("CPython", {"engine": "PyPy", "jit_enabled": True}),
            ("PyPy", {"engine": "PyPy", "jit_enabled": False}),
            ("Ruby", {"engine": "ruby", "yjit_enabled": True}),
            ("Ruby (YJIT)", {"engine": "ruby", "yjit_enabled": False}),
        ):
            with self.subTest(label=label), self.assertRaises(ValueError):
                dynamic_bench.verify_runtime_metadata(label, bad)


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT"), "requires the pinned AWFY checkout")
class DynamicBenchmarkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.out = Path(cls.directory.name)
        cls.upstream = Path(os.environ["AWFY_CHECKOUT"])
        if runner.output("git", "-C", cls.upstream, "rev-parse", "HEAD") != runner.UPSTREAM:
            raise AssertionError("AWFY checkout has the wrong revision")
        cls.tools = dynamic_bench.discover_tools()
        missing = dynamic_bench.missing_labels(cls.tools)
        if missing:
            raise AssertionError(f"missing required container runtimes: {', '.join(missing)}")
        cls.launcher = cls.out / "storage_rss"
        runner.output("gcc", *runner.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", cls.launcher)
        cls.lua_clock = dynamic_bench.build_lua_clock(cls.out)
        cls.versions = dynamic_bench.tool_versions(cls.tools)

    def command(self, label, name, variant, size, expected, warmup=3, samples=2, upstream=None):
        spec = dynamic_bench.SPECS_BY_LABEL[label]
        return dynamic_bench.command(
            self.launcher, self.tools, spec, upstream or self.upstream,
            name, variant, size, expected, warmup, samples, lua_clock=self.lua_clock,
        )

    def test_versions_report_all_six_runtimes_and_yjit_difference(self):
        self.assertIn("LuaJIT", self.versions["luajit"])
        self.assertIn("Lua", self.versions["lua"])
        self.assertIn("Python", self.versions["cpython"])
        self.assertIn("PyPy", self.versions["pypy"])
        self.assertIn("ruby", self.versions["ruby"])
        self.assertNotIn("+YJIT", self.versions["ruby"])
        self.assertIn("+YJIT", self.versions["ruby_yjit"])

    def test_all_six_runtimes_match_upstream_oracles_and_report_cold_warmup_warm_and_rss(self):
        for name, (size, expected, *_) in runner.CASES.items():
            preflight_sinks = {}
            final_sinks = {}
            for spec in dynamic_bench.RUNTIMES:
                with self.subTest(runtime=spec.label, workload=name):
                    cmd = self.command(spec.label, name, "upstream", size, expected, warmup=3, samples=2)
                    sample = dynamic_bench.sample(cmd, spec.label)
                    self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))
                    self.assertEqual(len(sample["warmup_ns"]), 3)
                    self.assertEqual(len(sample["steady_ns"]), 2)
                    self.assertEqual(sample["first_ns"], sample["warmup_ns"][0])
                    self.assertGreaterEqual(sample["cold_process_ns"], sample["first_ns"])
                    self.assertGreater(sample["warmup_median_ns"], 0)
                    self.assertGreater(sample["warm_median_ns"], 0)
                    self.assertGreater(sample["peak_rss_kib"], 0)
                    self.assertIsInstance(sample["sink"], int)
                    self.assertIsInstance(sample["preflight_sink"], int)
                    preflight_sinks[spec.label] = sample["preflight_sink"]
                    final_sinks[spec.label] = sample["sink"]
            # Every runtime uses the exact same board checksum and FNV-1a sink formula.
            self.assertEqual(len(set(preflight_sinks.values())), 1, preflight_sinks)
            self.assertEqual(len(set(final_sinks.values())), 1, final_sinks)

    def test_runtime_inputs_and_checksums_change_after_warmup(self):
        for spec in dynamic_bench.RUNTIMES:
            for name, variant, size, expected, alt_size, alt_expected in (
                ("sieve", "upstream", 5000, 669, 997, 168),
                ("queens", "matched", 8, 1, 2, 0),
                ("mandelbrot", "upstream", 130, 232154, 30, 13243),
                ("permute", "matched", 6, 8660, 7, 69281),
            ):
                with self.subTest(runtime=spec.label, workload=name):
                    cmd = self.command(spec.label, name, variant, size, expected, warmup=3, samples=1)
                    out = subprocess.run(
                        [*cmd, "--probe", str(alt_size), str(alt_expected)],
                        capture_output=True, text=True, check=True, env=dynamic_bench.clean_env(),
                    ).stdout
                    first, last = map(json.loads, out.splitlines())
                    self.assertEqual(first["result"], expected)
                    probe = last["probe"]
                    self.assertEqual((probe["size"], probe["result"]), (alt_size, alt_expected))
                    expected_sink = (((probe["previous_sink"] ^ probe["checksum"]) * 16777619) ^ alt_size) & 0xffffffff
                    self.assertEqual(probe["sink"], expected_sink)

    def test_matched_sweep_sizes_on_every_runtime(self):
        for spec in dynamic_bench.RUNTIMES:
            for name, size, expected in (("sieve", 50_000, 5133), ("queens", 12, 1), ("mandelbrot", 220, 639352)):
                with self.subTest(runtime=spec.label, workload=name):
                    cmd = self.command(spec.label, name, "matched", size, expected, warmup=1, samples=1)
                    sample = dynamic_bench.sample(cmd, spec.label)
                    self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))

    def test_jit_warmup_stability_heuristic_on_jit_runtimes(self):
        for label in ("LuaJIT", "PyPy", "Ruby (YJIT)"):
            with self.subTest(runtime=label):
                cmd = self.command(label, "sieve", "upstream", 5000, 669, warmup=200, samples=5)
                sample = dynamic_bench.sample(cmd, label)
                times = sample["warmup_ns"]
                if sample["warmup_stable"]:
                    self.assertGreaterEqual(len(times), 150)
                    self.assertEqual(len(times) % 50, 0)
                    medians = []
                    for start in range(len(times) - 150, len(times), 50):
                        window = sorted(times[start:start + 50])
                        medians.append((window[24] + window[25]) / 2.0)
                    self.assertLessEqual(max(medians), min(medians) * 1.10)
                else:
                    self.assertEqual(len(times), 200)

    def test_wrong_oracles_and_fixed_upstream_queens_size_fail(self):
        for label in ("LuaJIT", "Lua", "CPython", "PyPy", "Ruby", "Ruby (YJIT)"):
            with self.subTest(runtime=label, case="wrong_oracle"):
                cmd = self.command(label, "sieve", "upstream", 5000, 0, warmup=1, samples=1)
                with self.assertRaisesRegex(RuntimeError, "preflight failed"):
                    dynamic_bench.sample(cmd, label)
            with self.subTest(runtime=label, case="bad_queens_size"):
                cmd = self.command(label, "queens", "upstream", 7, 1, warmup=1, samples=1)
                with self.assertRaisesRegex(RuntimeError, "preflight failed"):
                    dynamic_bench.sample(cmd, label)

    def test_intermediate_oracle_mismatch_fails_for_lua_python_and_ruby(self):
        fixtures = {
            "LuaJIT": (
                "benchmarks/Lua/sieve.lua",
                "local calls = 0; return { sieve = function() calls = calls + 1; return calls == %d and 0 or 669 end }\n",
            ),
            "CPython": (
                "benchmarks/Python/sieve.py",
                "calls = 0\nclass Sieve:\n  def _sieve(self, flags, size):\n    global calls; calls += 1; return 0 if calls == %d else 669\n",
            ),
            "Ruby": (
                "benchmarks/Ruby/sieve.rb",
                "class Sieve\n  def initialize; @calls = 0; end\n  def sieve(_f, _s); @calls += 1; @calls == %d ? 0 : 669; end\nend\n",
            ),
        }
        for label, (relpath, template) in fixtures.items():
            base = self.out / f"fixture-{label.lower()}"
            target = base / relpath
            target.parent.mkdir(parents=True, exist_ok=True)
            for bad_call in (2, 3, 4):
                target.write_text(template % bad_call)
                cmd = self.command(label, "sieve", "upstream", 5000, 669, warmup=1, samples=1, upstream=base)
                with self.subTest(runtime=label, bad_call=bad_call), \
                        self.assertRaisesRegex(RuntimeError, "oracle mismatch"):
                    dynamic_bench.sample(cmd, label)

    def test_upstream_queens_rejects_invalid_written_board(self):
        fixtures = {
            "LuaJIT": (
                "benchmarks/Lua/queens.lua",
                "local q = {}; function q:queens() self.queen_rows = {1,1,1,1,1,1,1,1}; return true end; "
                "function q:benchmark() return self:queens() end; return q\n",
            ),
            "CPython": (
                "benchmarks/Python/queens.py",
                "class Queens:\n  def queens(self): self._queen_rows = [0]*8; return True\n  def benchmark(self): return self.queens()\n",
            ),
            "Ruby": (
                "benchmarks/Ruby/queens.rb",
                "class Queens\n  def queens; @queen_rows = Array.new(8, 0); true; end\n  def benchmark; queens; end\nend\n",
            ),
        }
        for label, (relpath, source) in fixtures.items():
            base = self.out / f"bad-board-{label.lower()}"
            target = base / relpath
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(source)
            cmd = self.command(label, "queens", "upstream", 8, 1, warmup=1, samples=1, upstream=base)
            with self.subTest(runtime=label), self.assertRaisesRegex(RuntimeError, "invalid queen board"):
                dynamic_bench.sample(cmd, label)

    def test_upstream_permute_rejects_correct_count_with_corrupt_array(self):
        fixtures = {
            "LuaJIT": ("Lua/permute.lua", "return {benchmark = function(self) self.v = {1,0,0,0,0,0}; return 8660 end}\n"),
            "CPython": ("Python/permute.py", "class Permute:\n  def benchmark(self):\n    self._v = [1,0,0,0,0,0]\n    return 8660\n"),
            "Ruby": ("Ruby/permute.rb", "class Permute\n  def benchmark; @v = [1,0,0,0,0,0]; 8660; end\nend\n"),
        }
        for label, (path, source) in fixtures.items():
            base = self.out / f"bad-permute-{label.lower()}"
            target = base / "benchmarks" / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(source)
            cmd = self.command(label, "permute", "upstream", 6, 8660, upstream=base)
            with self.subTest(runtime=label), self.assertRaisesRegex(RuntimeError, "did not restore its array"):
                dynamic_bench.sample(cmd, label)

    def test_balanced_rotation_includes_all_six_dynamic_runtimes(self):
        dynamic_labels = dynamic_bench.labels(self.tools)
        rounds = len(dynamic_labels)
        case = runner.Case(5000, 669, 1, 1, 1, 1, 1, 1)
        cmds, budgets = dynamic_bench.commands(
            self.out, self.tools, self.upstream, "sieve", case, sweep_mode=False,
            lua_clock=self.lua_clock, warmup_override=3, samples_override=2,
        )
        workload = runner.measure(
            "sieve", case, cmds, dynamic_labels, rounds, [], self.launcher,
            dynamic_languages=dynamic_labels, dynamic_budgets=budgets,
            dynamic_versions=self.versions,
        )
        self.assertEqual(set(workload["dynamic"]), set(dynamic_labels))
        for position in range(rounds):
            self.assertEqual(len({order[position] for order in workload["order"]}), rounds)
        for label in dynamic_labels:
            summary = workload["dynamic"][label]
            self.assertEqual(len(summary["runs"]), rounds)
            self.assertEqual(summary["version"], self.versions[dynamic_bench.SPECS_BY_LABEL[label].key])
            self.assertEqual(summary["flags"], list(dynamic_bench.SPECS_BY_LABEL[label].flags))
            self.assertGreater(summary["cold_process_ns"]["median"], 0)
            self.assertGreater(summary["cold_first_ns"]["median"], 0)
            self.assertGreater(summary["warmup_ns"]["median"], 0)
            self.assertGreater(summary["warm_ns"]["median"], 0)
            self.assertGreater(summary["peak_rss_kib"]["median"], 0)
            self.assertEqual(workload["median_ns"][label], summary["warm_run_median_ns"]["median"])


if __name__ == "__main__":
    unittest.main()
