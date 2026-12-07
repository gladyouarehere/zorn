"""Tests for the cross-language cold startup, binary size, and compile-time benchmark suite."""

import contextlib
import io
import os
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "startup_size_compile"))
import programs
import startup_size_compile_bench as bench


class StartupSizeCompileGeneratorTests(unittest.TestCase):
    def test_exact_agentlang_loc_and_non_empty_code_for_all_languages(self):
        generators = {
            "agentlang": programs.al_sources,
            "c": programs.c_sources,
            "cpp": programs.cpp_sources,
            "rust": programs.rust_sources,
            "go": programs.go_sources,
            "java": programs.java_sources,
            "zig": programs.zig_sources,
            "node": programs.node_sources,
            "python": programs.python_sources,
        }
        for name, expected_loc in (("small", 50), ("medium", 2000)):
            spec = programs.SPECS[name]
            self.assertEqual(spec.target_loc, expected_loc)
            al_files = programs.al_sources(spec, edited=False)
            al_loc = sum(len(lines) for lines in al_files.values())
            self.assertEqual(al_loc, expected_loc)
            for family, gen in generators.items():
                files = gen(spec, edited=False)
                self.assertTrue(files)
                for rel, lines in files.items():
                    if rel.endswith((".alproj", "go.mod")):
                        continue
                    for line in lines:
                        stripped = line.strip()
                        self.assertTrue(stripped, f"blank padding line in {name}/{family}/{rel}")
                        self.assertFalse(
                            stripped.startswith(("//", "#", "/*")) and not stripped.startswith("#include")
                            and not stripped.startswith("#ifndef") and not stripped.startswith("#define")
                            and not stripped.startswith("#endif"),
                            f"comment padding line in {name}/{family}/{rel}: {line!r}",
                        )

    def test_single_function_edit_changes_one_file_and_oracle(self):
        generators = {
            "agentlang": programs.al_sources,
            "c": programs.c_sources,
            "cpp": programs.cpp_sources,
            "rust": programs.rust_sources,
            "go": programs.go_sources,
            "java": programs.java_sources,
            "zig": programs.zig_sources,
            "node": programs.node_sources,
            "python": programs.python_sources,
        }
        for spec in programs.SPECS.values():
            for seed in (0, 1, 42, 1337, (1 << 63) + 99):
                base = programs.expected_value(spec, seed, edited=False)
                edited = programs.expected_value(spec, seed, edited=True)
                self.assertNotEqual(base, edited, f"edit did not change oracle for {spec.name} seed={seed}")
                self.assertGreaterEqual(base, 0)
                self.assertLessEqual(base, programs.MASK64)
            for family, gen in generators.items():
                base_files = gen(spec, edited=False)
                edited_files = gen(spec, edited=True)
                self.assertEqual(set(base_files), set(edited_files))
                changed = [rel for rel in base_files if base_files[rel] != edited_files[rel]]
                self.assertEqual(changed, [programs.edited_relpath(family, spec)], f"{spec.name}/{family}")

    def test_cli_validation_rejects_invalid_options(self):
        for bad_args in (
            ["--sizes", "small", "small"],
            ["--languages", "Python", "Python"],
            ["--compile-rounds", "0"],
            ["--native-image-rounds", "0"],
            ["--startup-samples", "0"],
            ["--seed", "-1"],
        ):
            with self.subTest(bad_args=bad_args), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                bench.parse_args(bad_args)


@unittest.skipUnless(os.environ.get("AGENTLANG"), "requires the shared benchmark container")
class StartupSizeCompileContainerTests(unittest.TestCase):
    def _assert_report(self, report, expected_sizes, expected_impls):
        self.assertEqual(report["schema"], "agentlang.startup-size-compile/v1")
        self.assertEqual(set(report["sizes"]), set(expected_sizes))
        self.assertGreater(report["runtime_sizes"]["agentlang_cli_bytes"], 0)
        self.assertGreater(report["runtime_sizes"]["agentlang_host_unstripped_bytes"], 0)
        self.assertGreater(report["runtime_sizes"]["agentlang_host_stripped_bytes"], 0)
        self.assertLessEqual(
            report["runtime_sizes"]["agentlang_host_stripped_bytes"],
            report["runtime_sizes"]["agentlang_host_unstripped_bytes"],
        )

        no_compile = {"Node.js", "Python", "agentlang-host (gcc)"}
        for size_name in expected_sizes:
            expected_loc = programs.SPECS[size_name].target_loc
            sdata = report["sizes"][size_name]
            self.assertEqual(sdata["target_loc"], expected_loc)
            self.assertNotEqual(sdata["expected_base"], sdata["expected_edited"])
            self.assertEqual(len(sdata["startup_order"]), 2)
            impls = sdata["implementations"]
            self.assertEqual(set(impls), set(expected_impls))
            if "agentlang (gcc)" in impls:
                self.assertEqual(impls["agentlang (gcc)"]["source_loc"], expected_loc)
            if "agentlang (clang)" in impls:
                self.assertEqual(impls["agentlang (clang)"]["source_loc"], expected_loc)

            for impl, info in impls.items():
                with self.subTest(size=size_name, impl=impl):
                    self.assertGreater(info["source_loc"], 0)
                    self.assertGreater(info["source_bytes"], 0)
                    sz = info["artifact_size"]
                    self.assertGreater(sz["unstripped_bytes"], 0)
                    if impl in ("Node.js", "Python"):
                        self.assertIsNone(sz["stripped_bytes"])
                    else:
                        self.assertIsNotNone(sz["stripped_bytes"])
                        self.assertGreater(sz["stripped_bytes"], 0)
                        self.assertLessEqual(sz["stripped_bytes"], sz["unstripped_bytes"])
                    if impl in no_compile:
                        self.assertIsNone(info["clean_compile"])
                        self.assertIsNone(info["incremental_rebuild"])
                    else:
                        self.assertGreater(info["clean_compile"]["median_ms"], 0)
                        self.assertGreater(info["clean_compile"]["peak_rss_kib"], 0)
                        self.assertGreater(info["incremental_rebuild"]["median_ms"], 0)
                        self.assertGreater(info["incremental_rebuild"]["peak_rss_kib"], 0)
                        self.assertGreater(info["incremental_rebuild"]["ratio_vs_clean"], 0)
                    cs = info["cold_startup"]
                    self.assertEqual(cs["samples"], 2)
                    self.assertEqual(len(cs["wall_ns"]), 2)
                    self.assertGreater(cs["wall_ms"]["median"], 0)
                    self.assertGreaterEqual(cs["wall_ms"]["p95"], cs["wall_ms"]["median"])
                    self.assertGreater(cs["peak_rss_kib"]["median"], 0)
                    self.assertGreaterEqual(cs["peak_rss_kib"]["p95"], cs["peak_rss_kib"]["median"])

    def test_small_all_thirteen_implementations_end_to_end(self):
        cli = Path(os.environ["AGENTLANG"]).resolve()
        cpu = min(os.sched_getaffinity(0))
        report = bench.run_benchmark(
            cli=cli,
            cpu=cpu,
            sizes=["small"],
            languages=list(bench.ALL_IMPLEMENTATIONS),
            compile_rounds=1,
            native_image_rounds=1,
            startup_samples=2,
            seed=42,
            pin_cpu=False,
        )
        self._assert_report(report, ["small"], bench.ALL_IMPLEMENTATIONS)

    def test_medium_multi_module_all_fast_implementations_end_to_end(self):
        cli = Path(os.environ["AGENTLANG"]).resolve()
        cpu = min(os.sched_getaffinity(0))
        fast_impls = [name for name in bench.ALL_IMPLEMENTATIONS if name != "Java (GraalVM native-image)"]
        report = bench.run_benchmark(
            cli=cli,
            cpu=cpu,
            sizes=["medium"],
            languages=fast_impls,
            compile_rounds=1,
            native_image_rounds=1,
            startup_samples=2,
            seed=programs.MASK64,
            pin_cpu=False,
        )
        self._assert_report(report, ["medium"], fast_impls)


if __name__ == "__main__":
    unittest.main()
