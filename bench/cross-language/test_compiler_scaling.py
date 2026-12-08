"""Exercise the generated projects and the real stage/compile measurement path."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import compiler_scaling as scaling


class CompilerScalingTests(unittest.TestCase):
    def test_historical_audit_accepts_cpu_before_compiler_paths(self):
        cli = os.environ["ZORN"]
        cpu = str(min(os.sched_getaffinity(0)))
        report = subprocess.check_output([sys.executable, "-IB", str(scaling.ROOT / "bench/check_scaling.py"),
                                          "--cpu", cpu, cli, cli], text=True)
        result = json.loads(report)
        self.assertEqual(set(result["cases"]), {"2500_functions_and_calls", "4096_mixed_variants"})
        self.assertEqual(result["rounds"], 8)

    def test_sizes_are_real_source_and_edit_changes_one_module(self):
        with tempfile.TemporaryDirectory(prefix="zorn-scale-test-", dir="/tmp") as temp:
            for size in scaling.SIZES:
                counts, extra = scaling.project_shape(size)
                base = scaling.write_zorn(Path(temp) / str(size) / "base", counts, extra)
                edited = scaling.write_zorn(Path(temp) / str(size) / "edited", counts, extra, edited=True)
                self.assertEqual(base["loc"], size)
                self.assertEqual(edited["loc"], size)
                self.assertGreaterEqual(len(counts), 4)
                left, right = base["project"].parent, edited["project"].parent
                changed = [p.name for p in left.glob("*.zorn") if p.read_bytes() != (right / p.name).read_bytes()]
                self.assertEqual(changed, ["m0.zorn"])
                self.assertIn("enum Mode { Idle, Ready(u64), Failed(u64) }", (left / "root.zorn").read_text())
                self.assertIn("Element", (left / "box.zorn").read_text())
                self.assertNotEqual(base["source_sha256"], edited["source_sha256"])

    def test_compilers_execute_the_same_project_and_patch(self):
        cli = Path(os.environ["ZORN"])
        helper = scaling.ensure_helper()
        with tempfile.TemporaryDirectory(prefix="zorn-scale-test-", dir="/tmp") as temp:
            scratch = Path(temp)
            host = scaling.build_host(scratch)
            result = scaling.run_size(500, argparse.Namespace(warmup=0, rounds=1), cli, helper, host, scratch)
        self.assertNotEqual(result["base_ir_hash"], result["edited_ir_hash"])
        expected = {"zorn-syntax", "zorn-ir", "zorn-ir-lower", "zorn-check", "zorn-ir-finalize", "zorn-patch",
                    "zorn-codegen-c", "patch-codegen", "c-backend", "patch-check-codegen-compile",
                    "full-build-zorn", *["full-build-" + name for name in scaling.LANGUAGES]}
        self.assertEqual(set(result["stages"]), expected)
        for stage in result["stages"].values():
            self.assertGreater(stage["median_ms"], 0)
            self.assertGreater(stage["peak_rss_kib"], 0)
            self.assertGreater(stage["lines_per_second"], 0)


if __name__ == "__main__":
    unittest.main()
