#!/usr/bin/env python3
"""Exercise the C references and runtime-sized native ports through bench_host."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import subprocess
import unittest
from unittest import mock
import audit

HERE = Path(__file__).resolve().parent
# Swaps like the matched Permute ports but reports the count without reading the final array.
UNOBSERVED_PERMUTE = r"""
#include "bench_ref.h"

typedef struct { int32_t count; int32_t v[11]; } permuter_t;
typedef struct { uint64_t checksum; uint32_t size; } state_t;

static void swap_elements(permuter_t *p, size_t i, size_t j)
{
    int32_t tmp = p->v[i];
    p->v[i] = p->v[j];
    p->v[j] = tmp;
}

static void permute_prefix(permuter_t *p, size_t n)
{
    p->count++;
    if (n != 0) {
        size_t n1 = n - 1;
        permute_prefix(p, n1);
        for (size_t i = n; i-- > 0;) {
            swap_elements(p, n1, i);
            permute_prefix(p, n1);
            swap_elements(p, n1, i);
        }
    }
}

static void init(void *memory) { *(state_t *)memory = (state_t){0, 6}; }

int bench_ref_set_size(void *memory, uint32_t size)
{
    if (!size || size > 11) return 0;
    ((state_t *)memory)->size = size;
    return 1;
}

static void step(void *memory, double dt)
{
    state_t *s = memory;
    permuter_t p = {0};
    (void)dt;
    for (size_t i = 0; i < s->size; i++) p.v[i] = (int32_t)i;
    permute_prefix(&p, s->size);
    __asm__ __volatile__("" : : "r"(&p) : "memory");
    s->checksum = (uint64_t)p.count;
}

static uint64_t result(const void *memory) { return ((const state_t *)memory)->checksum; }

const bench_ref_t *bench_ref_describe(void)
{
    static const bench_ref_t ref = {"permute", sizeof(state_t), init, step, BENCH_RESULT_U64, result, NULL};
    return &ref;
}
"""
spec = importlib.util.spec_from_file_location("cross_language_run", HERE / "run.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class NativeBenchmarkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.compilers = [cc for cc in ("gcc", "clang") if shutil.which(cc)]
        if not all(shutil.which(tool) for tool in ("gcc", "g++", "rustc", "zig")):
            raise unittest.SkipTest("requires gcc, g++, rustc and zig")
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        out = Path(cls.directory.name)
        root = runner.ROOT
        cls.host = runner.build_host(out)
        cls.legacy = out / "arith.so"
        runner.output("gcc", *runner.C_FLAGS[2], "-I", root / "bench/ref",
                      root / "bench/ref/arith.c", "-o", cls.legacy)
        cls.variants = {}
        for name, (size, expected, *_) in runner.CASES.items():
            variants = cls.variants[name] = {}
            for cc in cls.compilers:
                for level in (2, 3):
                    so = out / f"{name}-{cc}-O{level}.so"
                    runner.output(cc, *runner.C_FLAGS[level], "-I", root / "bench/ref",
                                  f"-DAWFY_{name.upper()}", HERE / "reference.c", "-o", so)
                    variants[f"C ({cc} -O{level})"] = ("ref", so)
            rust = out / f"{name}.a"
            runner.output("rustc", *runner.RUST_FLAGS, HERE / f"{name}.rs", "-o", rust)
            native = [("C++ (matched)", [f"-DAWFY_MATCHED_{name.upper()}"]),
                      ("Rust", ["-DAWFY_KERNEL", str(rust)])]
            for mode in runner.ZIG_MODES:
                zig = out / f"{name}-{mode}.a"
                runner.output("zig", "build-lib", *runner.ZIG_FLAGS, "-O", mode,
                              "--cache-dir", out / "zig-cache", f"-femit-bin={zig}", HERE / f"{name}.zig")
                native.append((f"Zig ({mode})", ["-DAWFY_KERNEL", str(zig), *runner.ZIG_LINK_FLAGS]))
            for label, extra in native:
                so = out / f"{name}-{label.replace(' ', '-').replace('(', '').replace(')', '')}.so"
                runner.output("g++", *runner.CPP_FLAGS, "-I", root / "bench/ref", f"-DAWFY_SIZE={size}",
                              f"-DAWFY_EXPECTED={expected}", f"-DAWFY_INPUT_{name.upper()}",
                              HERE / "reference.cpp", *extra, "-o", so)
                variants[label] = ("ref", so)
            if os.environ.get("ZORN"):
                for cc in cls.compilers:
                    bundle = out / f"{name}-{cc}.zornbundle"
                    runner.output(os.environ["ZORN"], "--json", "build", HERE / f"{name}.zorn", "-o", bundle,
                                  env={**os.environ, "CC": cc})
                    manifest = json.loads((bundle / "manifest.json").read_text())
                    variants[f"zorn ({cc})"] = ("step", bundle / manifest["binary"])

    def sample(self, mode, so, size):
        return json.loads(runner.output(self.host, mode, so, "--size", str(size), "--steps", "3",
                                        "--samples", "1", "--warmup", "2", "--validate", "1"))

    def test_matched_variants_validate_runtime_sizes_before_and_after_batches(self):
        cases = {"sieve": ((1, 0), (30, 10), (5000, 669), (50_000, 5133)),
                 "queens": ((1, 1), (2, 0), (4, 1), (8, 1), (12, 1)),
                 "mandelbrot": ((1, 128), (130, 232154)),
                 "permute": ((1, 3), (2, 10), (5, 1237), (6, 8660), (8, 623530))}
        for name, inputs in cases.items():
            for label, (mode, so) in self.variants[name].items():
                for size, expected in inputs:
                    with self.subTest(workload=name, variant=label, size=size):
                        sample = self.sample(mode, so, size)
                        self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))
                        self.assertEqual((sample["validate_steps"], sample["steps"], sample["samples"]), (1, 3, 1))

    def test_size_outside_native_capacity_is_rejected(self):
        for name, size in (("sieve", 32 * 1024**2 + 1), ("queens", 13), ("permute", 12)):
            for label, (mode, so) in self.variants[name].items():
                with self.subTest(workload=name, variant=label):
                    with self.assertRaises(subprocess.CalledProcessError):
                        self.sample(mode, so, size)

    def test_bad_sizes_and_legacy_reference(self):
        mode, so = self.variants["sieve"]["C (gcc -O2)"]
        for value in ("0", "4294967296", "30bad"):
            with self.subTest(size=value), self.assertRaises(subprocess.CalledProcessError):
                self.sample(mode, so, value)
        with self.assertRaises(subprocess.CalledProcessError):
            self.sample("ref", self.legacy, 30)
        sample = json.loads(runner.output(self.host, "ref", self.legacy, "--steps", "1",
                                          "--samples", "1", "--warmup", "1", "--validate", "1"))
        self.assertEqual((sample["result"], sample["result_final"]),
                         (runner.steady.EXPECTED["arith"], runner.steady.EXPECTED["arith"]))

    def test_o3_changes_only_optimization_flag(self):
        self.assertEqual(runner.C_FLAGS[3], ["-O3" if flag == "-O2" else flag for flag in runner.C_FLAGS[2]])
        self.assertEqual(runner.C_FLAGS[2], runner.steady.SHIPPED_FLAGS)

    def test_batch_counters_allow_unavailable_hardware(self):
        mode, so = self.variants["sieve"]["C (gcc -O2)"]
        sample = json.loads(runner.output(self.host, mode, so, "--size", "5000", "--steps", "3",
                                          "--samples", "2", "--validate", "1", "--counters"))
        audit.require_checksum(sample, 669)
        self.assertEqual(len(sample["hardware_counters"]), 2)
        events = {"cycles", "instructions", "branches", "branch_misses", "cache_misses"}
        self.assertEqual(set(sample["counter_open_errno"]), events)
        for batch in sample["hardware_counters"]:
            self.assertEqual(set(batch), events)
            for name, count in batch.items():
                if count is not None:
                    self.assertEqual(sample["counter_open_errno"][name], 0)
                    self.assertGreaterEqual(count["enabled_ns"], count["running_ns"])
                    self.assertGreater(count["running_ns"], 0)

    def test_pmu_reports_each_batch_without_requiring_counter_access(self):
        labels = ["C (gcc -O2)"]
        if os.environ.get("ZORN"):
            labels.append("zorn (gcc)")
        for label in labels:
            with self.subTest(variant=label):
                mode, so = self.variants["sieve"][label]
                args = (self.host, mode, so, "--size", "5000", "--steps", "100", "--samples", "2")
                self.assertNotIn("pmu", json.loads(runner.output(*args)))
                sample = json.loads(runner.output(*args, "--pmu"))
                self.assertEqual((sample["result"], sample["result_final"]), (669, 669))
                self.assertEqual(len(sample["pmu"]), 2)
                for batch in sample["pmu"]:
                    self.assertEqual(set(batch), set(runner.PMU_METRICS))
                    for metric, count in batch.items():
                        if metric == "ipc" or count is None:
                            continue
                        self.assertGreater(count["running_ns"], 0)
                        self.assertLessEqual(count["running_ns"], count["enabled_ns"])
                        self.assertAlmostEqual(count["scaled"],
                                               count["raw"] * count["enabled_ns"] / count["running_ns"])
                    instructions, cycles = batch["instructions"], batch["cycles"]
                    if instructions is not None and cycles is not None and cycles["raw"]:
                        self.assertAlmostEqual(batch["ipc"], instructions["scaled"] / cycles["scaled"])
                    else:
                        self.assertIsNone(batch["ipc"])

    def test_audit_observes_optimized_queens_board_stores(self):
        for label, (mode, so) in self.variants["queens"].items():
            with self.subTest(variant=label):
                code = list(audit.instructions(audit.capture("objdump", "-d", "-w", "-Mintel", so)))
                command = [self.host, mode, so, "--steps", "1", "--samples", "1",
                           "--warmup", "1", "--size", "8", "--validate", "1"]
                result = audit.native_output_check("queens", so, code, command, label, 8, 1, so.parent)
                self.assertEqual(result["status"], "pass", result)

    def test_audit_observes_permute_swaps_through_the_restored_array(self):
        for label, (mode, so) in self.variants["permute"].items():
            with self.subTest(variant=label):
                code = list(audit.instructions(audit.capture("objdump", "-d", "-w", "-Mintel", so)))
                command = [self.host, mode, so, "--steps", "1", "--samples", "1",
                           "--warmup", "1", "--size", "6", "--validate", "1"]
                result = audit.output_check("permute", command, label, so, code, 6, 8660, so.parent)
                self.assertEqual(result["status"], "pass", result)
                self.assertEqual(result["observed_store"]["single_checksums"], [3, 3])
                self.assertEqual(result["observed_store"]["checksums"], [0, 0])

    def test_audit_rejects_permute_without_a_final_array_check(self):
        out = Path(self.directory.name)
        source = out / "unobserved_permute.c"
        source.write_text(UNOBSERVED_PERMUTE)
        so = out / "unobserved_permute.so"
        runner.output("gcc", *runner.C_FLAGS[2], "-I", runner.ROOT / "bench/ref", source, "-o", so)
        code = list(audit.instructions(audit.capture("objdump", "-d", "-w", "-Mintel", so)))
        command = [self.host, "ref", so, "--steps", "1", "--samples", "1",
                   "--warmup", "1", "--size", "6", "--validate", "1"]
        result = audit.output_check("permute", command, "C (gcc -O2)", so, code, 6, 8660, out)
        self.assertEqual(result["status"], "fail", result)
        self.assertGreater(result["store_count"], 0)
        # A lost swap store leaves the reported count unchanged.
        self.assertIn([8660, 8660], [control.get("checksums") for control in result["control_examples"]], result)
        upstream = audit.output_check("permute", command, "C++ (upstream)", so, code, 6, 8660, out)
        self.assertEqual(upstream["status"], "fail")
        self.assertIn("without reading its array", upstream["reason"])

    @unittest.skipUnless(os.environ.get("ZORN"), "requires ZORN")
    def test_audit_rejects_cell_rebuilt_with_missing_poll(self):
        _, cell = self.variants["sieve"]["zorn (gcc)"]
        bundle = cell.parent
        out = Path(self.directory.name)
        original = audit.safety_check("sieve", "zorn (gcc)", cell,
                                      audit.nm_symbols(cell), out / "checked-sieve")
        self.assertEqual(original["status"], "pass", original)
        scratch = out / "changed-cell"
        scratch.mkdir()
        generated = (bundle / "generated.c").read_text()
        changed = generated.replace("zorn_safepoint(ctx, 0u);", "", 1)
        self.assertNotEqual(changed, generated)
        (scratch / "generated.c").write_text(changed)
        shutil.copy(bundle / "zorn_rt.h", scratch)
        compiled = scratch / "generated.so"
        audit.capture("gcc", *runner.steady.SHIPPED_FLAGS, "-fstack-usage", "-I.",
                      "generated.c", "-o", compiled, cwd=scratch)
        artifact = bundle / "changed.so"
        shutil.copy(compiled, artifact)
        changed_result = audit.safety_check("sieve", "zorn (gcc)", artifact,
                                            audit.nm_symbols(artifact), out / "replay-sieve")
        self.assertEqual(changed_result["status"], "fail", changed_result)
        self.assertFalse(changed_result["matches_checked_rebuild"])


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("ZORN"),
                     "requires AWFY_CHECKOUT and ZORN")
class RunnerReportTests(unittest.TestCase):
    def test_report_contains_same_compiler_ratios(self):
        compilers = [cc for cc in ("gcc", "clang") if shutil.which(cc)]
        rounds = 3 * len(compilers) + 4 + len(runner.ZIG_MODES)
        java = all(runner.java_tools().values())
        if java:
            rounds += 2  # upstream and matched
        # The adapter suites exercise all script and dynamic engines. Keep this full
        # report test to Node and LuaJIT/CPython so it does not start redundant processes.
        scripts = runner.script_tools()
        scripts.update(bun=None, deno=None)
        script_languages = runner.script_labels(scripts)
        rounds += len(script_languages)
        dynamic = runner.dynamic_tools()
        dynamic.update(lua=None, pypy=None, ruby=None, ruby_yjit=None)
        dynamic_languages = runner.dynamic_bench.labels(dynamic)
        rounds += len(dynamic_languages)
        compiled_languages = runner.compiled_bench.labels(runner.compiled_bench.discover_tools())
        rounds += len(compiled_languages)
        sizes = {name: (size, expected, 1, 1, 1, 1)
                 for name, (size, expected, *_) in runner.CASES.items()}
        affinity = os.sched_getaffinity(0)
        args = ["run.py", os.environ["AWFY_CHECKOUT"], "--zorn", os.environ["ZORN"], "--pmu",
                "--rounds", str(rounds), "--java-warmup", "2", "--java-samples", "2",
                "--script-warmup", "2", "--script-samples", "2",
                "--dynamic-warmup", "1", "--dynamic-samples", "1"]
        try:
            with mock.patch.object(sys, "argv", args), mock.patch.object(runner, "CASES", sizes), \
                 mock.patch.object(runner, "script_tools", return_value=scripts), \
                 mock.patch.object(runner, "dynamic_tools", return_value=dynamic), \
                 contextlib.redirect_stdout(io.StringIO()) as stdout:
                runner.run()
            report = json.loads(stdout.getvalue())
        finally:
            os.sched_setaffinity(0, affinity)
        self.assertEqual(report["go"]["goarch"], runner.output("go", "env", "GOARCH"))
        self.assertGreater(report["go"]["build_ns"], 0)
        self.assertGreater(report["go"]["binary_bytes"], 0)
        self.assertEqual(report["dynamic"]["available"], dynamic_languages)
        self.assertEqual(report["compiled"]["available"], compiled_languages)
        for key in ("luajit", "cpython"):
            self.assertIn(key, report["tools"])
            self.assertIn(key, report["flags"])
        for adapter in ("CrossLanguageLua.lua", "CrossLanguagePython.py", "CrossLanguageRuby.rb", "lua_clock.c"):
            self.assertIn(adapter, report["sha256"])
        for name in sizes:
            workload = report["workloads"][name]
            self.assertEqual(set(workload["scripts"]), set(script_languages))
            self.assertEqual(set(workload["pmu"]), set(report["languages"]))
            for label, pmu in workload["pmu"].items():
                if label in {"Go", *workload["java"], *script_languages, *dynamic_languages, *compiled_languages}:
                    self.assertIsNone(pmu)
                    continue
                self.assertEqual(len(pmu["batches"]), rounds)
                self.assertEqual(pmu["available_batches"],
                                 {metric: sum(batch[metric] is not None for batch in pmu["batches"])
                                  for metric in runner.PMU_METRICS})
            for label in script_languages:
                self.assertEqual(len(workload["scripts"][label]["runs"]), rounds)
                self.assertGreater(workload["scripts"][label]["peak_rss_kib"]["min"], 0)
            self.assertEqual(set(workload["dynamic"]), set(dynamic_languages))
            for label in dynamic_languages:
                self.assertEqual(len(workload["dynamic"][label]["runs"]), rounds)
                self.assertGreater(workload["dynamic"][label]["peak_rss_kib"]["min"], 0)
            self.assertEqual(set(workload.get("compiled", {})), set(compiled_languages))
            for label in compiled_languages:
                self.assertEqual(len(workload["compiled"][label]["runs"]), rounds)
                self.assertGreater(workload["compiled"][label]["peak_rss_kib"]["min"], 0)
            for position in range(rounds):
                self.assertEqual(len({order[position] for order in workload["order"]}), rounds)
            self.assertEqual(len(workload["go"]["runs"]), rounds)
            for position in range(rounds):
                self.assertEqual(sum(order[position] == "Go" for order in workload["order"]), 1)
            for sample in workload["go"]["runs"]:
                self.assertGreater(sample["cold_startup_ns"], 0)
                self.assertGreaterEqual(sample["cold_process_ns"], sample["cold_startup_ns"])
                self.assertGreater(sample["peak_rss_kib"], 0)
                self.assertIn("total_alloc_bytes", sample["memstats"])
            if java:
                for variant in ("Java (upstream)", "Java (matched)"):
                    self.assertEqual(len(workload["java"][variant]["runs"]), rounds)
            for cc in compilers:
                for level in (2, 3):
                    key = f"zorn ({cc}) / C ({cc} -O{level})"
                    self.assertAlmostEqual(workload["zorn_c_ratio"][key],
                                           workload["median_ns"][f"zorn ({cc})"] /
                                           workload["median_ns"][f"C ({cc} -O{level})"])

    def test_sweep_rejects_mismatches_before_and_after_measurement(self):
        case = runner.measurement_cases("sieve", True, 2, 2)[1]
        self.assertEqual((case.size, case.expected), (50_000, 5133))
        for before, after in ((669, 5133), (5133, 669)):
            sample = {"result": before, "result_final": after, "ns_per_step": [1]}
            with self.subTest(before=before, after=after), \
                    mock.patch.object(runner, "output", return_value=json.dumps(sample)), \
                    self.assertRaisesRegex(ValueError, "sieve 50000 Python: expected 5133"):
                runner.measure("sieve", case, {"Python": ["python"]}, ["Python"], 1, [], None)


if __name__ == "__main__":
    unittest.main()
