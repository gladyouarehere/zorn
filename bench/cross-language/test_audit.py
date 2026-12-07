"""Regression tests for the benchmark auditor's pass and fail checks."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import audit


class AuditTests(unittest.TestCase):
    def test_oracles_cover_distinct_runtime_inputs(self):
        for workload, sizes in {
            "sieve": {5000: 669, 997: 168},
            "queens": {8: 1, 2: 0},
            "mandelbrot": {130: 232154, 30: 13243},
            "storage": {7: 5461, 6: 1365},
            "permute": {6: 8660, 5: 1237, 1: 3},
        }.items():
            for size, checksum in sizes.items():
                with self.subTest(workload=workload, size=size):
                    self.assertEqual(audit.oracle(workload, size), checksum)
        self.assertEqual(audit.oracle("mandelbrot", 1), 128)

    def test_probe_rejects_a_fixed_checksum_or_wrong_final_result(self):
        command = ["python3", "run.py", "--python-sample", "/awfy", "sieve"]
        with mock.patch.object(audit, "sample", return_value={"result": 669, "result_final": 669}) as call:
            result = audit.runtime_check(command, "Python", 5000, 669, 997, 168)
            self.assertEqual(result["status"], "fail")
            self.assertEqual([args[0][0][-1] for args in call.call_args_list], ["5000", "997"])
        with self.assertRaises(ValueError):
            audit.require_checksum({"result": 168, "result_final": 669}, 168)

    def test_timing_thresholds_and_batch_units(self):
        self.assertEqual(audit.timing_check([6_250_000, 5_000_000, 5_000_000], 3)["status"], "pass")
        self.assertTrue(audit.timing_check([6_250_001, 5_000_000, 5_000_000], 3)["cold_spike"])
        short = audit.timing_check([5_000_000, 4_999_999, 5_000_000], 3)
        self.assertEqual(short["status"], "fail")
        self.assertEqual(short["short_rounds"], [1])
        self.assertEqual(audit.timing_check([5_000_000], 3)["status"], "fail")
        native = ["host", "ref", "workload.so", "--steps", "2", "--samples", "1"]
        self.assertEqual(audit.batch_ns(native, "C", "queens", {"ns_per_step": [3_000_000]}),
                         6_000_000)
        java = ["java", "CrossLanguageJava", "2"]
        self.assertEqual(audit.batch_ns(java, "Java (matched)", "queens",
                                        {"steady_ns": [2_000_000, 4_000_000]}), 6_000_000)

    def test_internal_plt_call_fails_and_external_import_is_allowed(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            source = directory / "test.c"
            source.write_text("""
#include <stdio.h>
__attribute__((noinline, visibility(INTERNAL))) int hot(int value) { return value + 1; }
__attribute__((visibility("default"))) int entry(int value) {
    puts("benchmark fixture");
    return hot(value);
}
""")
            for visibility in ("hidden", "default"):
                with self.subTest(visibility=visibility):
                    path = directory / (visibility + ".so")
                    audit.capture("gcc", "-O2", "-fPIC", "-shared", f'-DINTERNAL="{visibility}"',
                                  source, "-o", path)
                    code = list(audit.instructions(audit.capture("objdump", "-d", "-w", "-Mintel", path)))
                    result = audit.linkage_check(path, code, audit.nm_symbols(path), {"entry"})
                    self.assertEqual(result["status"], "pass" if visibility == "hidden" else "fail")
                    self.assertEqual(result["internal_plt_call_count"], int(visibility == "default"))
                    if visibility == "default":
                        self.assertEqual(result["internal_plt_call_examples"], [{"caller": "entry", "target": "hot"}])

    def test_bad_arguments_return_one_json_report(self):
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            self.assertEqual(audit.main(["/unused", "--rounds", "2"]), 1)
        report = json.loads(stdout.getvalue())
        self.assertEqual(report["status"], "fail")
        self.assertIn("--rounds", report["error"])


if __name__ == "__main__":
    unittest.main()
