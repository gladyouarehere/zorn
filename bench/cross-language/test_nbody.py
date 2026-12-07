"""Check all NBody ports and the native harness's per-batch oracle."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import nbody_bench as runner


class NBodyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.out = Path(directory.name)
        upstream = Path(os.environ["AWFY_CHECKOUT"])
        runner.verify_upstream(upstream)
        cls.native, cls.managed, _, cls.go_build = runner.build(cls.out, upstream, Path(os.environ["AGENTLANG"]))

    def test_all_implementations_validate_each_runtime_step_count(self):
        self.assertEqual(set(self.native), {
            "agentlang (gcc)", "agentlang (clang)", "C (gcc)", "C (clang)",
            "Rust", "Zig (ReleaseSafe)", "Zig (ReleaseFast)",
        })
        self.assertEqual(set(self.managed), {"Go", "Java (upstream)", "Node.js (upstream)", "Python (upstream)"})
        self.assertGreater(self.go_build["binary_bytes"], 0)
        for steps, expected in runner.ENERGIES.items():
            for label, command in (self.native | self.managed).items():
                with self.subTest(steps=steps, implementation=label):
                    launcher = self.out / "storage_rss" if label == "Go" else None
                    result = runner.measure(command, label in self.native, steps, expected,
                                            warmup=0, samples=2, go_launcher=launcher)
                    self.assertAlmostEqual(result["result"], expected, delta=runner.TOLERANCE)
                    self.assertAlmostEqual(result["result_final"], expected, delta=runner.TOLERANCE)
                    if label == "Go":
                        self.assertGreater(result["cold_startup_ns"], 0)
                        self.assertGreater(result["peak_rss_kib"], 0)
                        self.assertIn("total_alloc_bytes", result["memstats"])

    def test_bad_validation_oracle_prevents_timing(self):
        command = runner.command_for(self.native["C (gcc)"], True, 1000, 0.0, warmup=0, samples=1)
        process = subprocess.run(command, capture_output=True, text=True)
        self.assertNotEqual(process.returncode, 0)
        self.assertIn("oracle mismatch", process.stderr + process.stdout)

    def test_wrong_energy_in_an_intermediate_batch_fails(self):
        source = self.out / "bad_batch.c"
        source.write_text(r'''
#include "bench_ref.h"

static void init(void *p) { *(int *)p = 0; }
static void step(void *p, double dt) { (void)dt; ++*(int *)p; }
static double result(const void *p) { return *(const int *)p == 2 ? 0.0 : -0.5; }

const bench_ref_t *bench_ref_describe(void)
{
    static const bench_ref_t desc = {
        .name = "bad_batch", .state_size = sizeof(int), .init = init, .step = step,
        .result_kind = BENCH_RESULT_F64, .result_f64 = result,
    };
    return &desc;
}
''')
        so = source.with_suffix(".so")
        host = self.native["C (gcc)"][0]
        runner.common.output("gcc", *runner.common.C_FLAGS[2], "-I", runner.ROOT / "bench/ref",
                             source, "-o", so)
        process = subprocess.run(
            [host, "ref", so, "--steps", "1", "--validate", "1", "--warmup", "0",
             "--samples", "2", "--expect-f64", "-0.5", str(runner.TOLERANCE)],
            capture_output=True, text=True,
        )
        self.assertNotEqual(process.returncode, 0)
        self.assertIn("got 0, expected -0.5", process.stderr + process.stdout)
