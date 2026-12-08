"""Exercise the saved, native-compiled SBCL adapter independently of the harness."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import sweep


@unittest.skipUnless(shutil.which("sbcl"), "SBCL is not installed")
class SbclAdapterTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.exe = Path(cls.tmp.name) / "sbcl-adapter"
        source = Path(__file__).with_name("CrossLanguageSbcl.lisp")
        fasl = Path(cls.tmp.name) / "adapter.fasl"
        subprocess.run([
            "sbcl", "--noinform", "--disable-debugger",
            "--eval", f'(compile-file "{source}" :output-file "{fasl}")',
            "--eval", f'(load "{fasl}")',
            "--eval", f'(sb-ext:save-lisp-and-die "{cls.exe}" :toplevel #\'main :executable t)',
        ], check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_adapter(self, name, variant, size, expected, *extra):
        return subprocess.run([str(self.exe), name, variant, str(size), str(expected),
                               "3", "2", *extra], text=True, capture_output=True)

    def test_kernels_and_protocol(self):
        all_times = []
        for name, sizes in {"sieve": (1, 50, 5000), "queens": (2, 4, 8),
                            "mandelbrot": (1, 9, 130), "permute": (1, 6, 7)}.items():
            for size in sizes:
                expected = sweep.ORACLES[name](size)[0]
                for variant in ("matched", "upstream"):
                    with self.subTest(name=name, size=size, variant=variant):
                        p = self.run_adapter(name, variant, size, expected, "--verify-only")
                        self.assertEqual(p.returncode, 0, p.stderr)
                        self.assertEqual(json.loads(p.stdout)["result"], expected)
                p = self.run_adapter(name, "matched", size, expected)
                self.assertEqual(p.returncode, 0, p.stderr)
                started, first, final = map(json.loads, p.stdout.splitlines())
                self.assertEqual(started, {"started": True})
                self.assertEqual(first["result"], expected)
                self.assertEqual(final["result_final"], expected)
                self.assertEqual(first["first_ns"], final["warmup_ns"][0])
                self.assertEqual(len(final["warmup_ns"]), 3)
                self.assertEqual(len(final["steady_ns"]), 2)
                times = final["warmup_ns"] + final["steady_ns"]
                self.assertTrue(all(t > 0 for t in times))
                all_times.extend(times)
                if name == "sieve" and size == 5000:
                    self.assertGreater(max(final["steady_ns"]), 1000)
                self.assertEqual(final["runtime"]["engine"], "SBCL")
                self.assertIs(final["runtime"]["jit_enabled"], False)
                self.assertEqual(final["runtime"]["clock"], "CLOCK_MONOTONIC")
                self.assertEqual(final["runtime"]["clock_resolution_ns"], 1)
        self.assertTrue(any(t % 1000 != 0 for t in all_times), f"expected sub-microsecond clock resolution: {all_times}")

    def test_bad_oracle_and_arguments_fail(self):
        for extra in ((), ("--verify-only",)):
            p = self.run_adapter("sieve", "matched", 50, 999, *extra)
            self.assertNotEqual(p.returncode, 0)
            self.assertEqual(p.stdout, "" if extra else '{"started":true}\n')
        p = self.run_adapter("sieve", "other", 50, 15)
        self.assertNotEqual(p.returncode, 0)


if __name__ == "__main__":
    unittest.main()
