"""Exercise the optional native OCaml adapter independently of the harness."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import sweep

HERE = Path(__file__).resolve().parent


@unittest.skipUnless(shutil.which("ocamlopt"), "requires ocamlopt")
class OcamlAdapterTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        root = Path(cls.directory.name)
        for name in ("CrossLanguageOcaml.ml", "CrossLanguageOcamlClock.c"):
            shutil.copy(HERE / name, root / name)
        cls.binary = root / "adapter"
        subprocess.run(["ocamlopt", "-O3", "-o", str(cls.binary),
                        "CrossLanguageOcamlClock.c", "CrossLanguageOcaml.ml"],
                       cwd=root, check=True, capture_output=True, text=True)

    def run_adapter(self, name, variant, size, expected, *args):
        return subprocess.run([str(self.binary), name, variant, str(size), str(expected),
                               "3", "2", *args], capture_output=True, text=True)

    def test_matched_kernels_protocol_and_bad_oracles(self):
        for name, sizes in {"sieve": (1, 5000), "queens": (2, 4, 8),
                            "mandelbrot": (1, 7, 130), "permute": (1, 6, 7)}.items():
            for size in sizes:
                expected = sweep.ORACLES[name](size)[0]
                for variant in ("matched", "upstream"):
                    with self.subTest(name=name, size=size, variant=variant):
                        probe = self.run_adapter(name, variant, size, expected, "--verify-only")
                        self.assertEqual(probe.returncode, 0, probe.stderr)
                        verified = json.loads(probe.stdout)
                        self.assertEqual(verified["result"], expected)
                        run = self.run_adapter(name, variant, size, expected)
                        self.assertEqual(run.returncode, 0, run.stderr)
                        started, first, final = map(json.loads, run.stdout.splitlines())
                        self.assertEqual(started, {"started": True})
                        self.assertEqual((first["result"], final["result_final"]), (expected, expected))
                        self.assertEqual(first["first_ns"], final["warmup_ns"][0])
                        self.assertEqual(len(final["warmup_ns"]), 3)
                        self.assertEqual(len(final["steady_ns"]), 2)
                        self.assertTrue(all(t > 0 for t in final["warmup_ns"] + final["steady_ns"]))
                        self.assertFalse(final["warmup_stable"])
                        self.assertFalse(final["runtime"]["jit_enabled"])
                        self.assertEqual(final["runtime"]["engine"], "OCaml")
                        for mode in ((), ("--verify-only",)):
                            bad = self.run_adapter(name, variant, size, expected + 1, *mode)
                            self.assertNotEqual(bad.returncode, 0)
                            self.assertEqual(bad.stdout, "" if mode else '{"started":true}\n')

    def test_rejects_invalid_invocations(self):
        for args in (("sieve", "matched", "0", "0", "1", "1"),
                     ("queens", "matched", "13", "1", "1", "1"),
                     ("sieve", "unknown", "10", "4", "1", "1"),
                     ("sieve", "matched", "10", "4", "0", "1"),
                     ("sieve", "matched", "10", "4", "1", "0"),
                     ("sieve", "matched", "10", "4", "1", "1", "--bad")):
            with self.subTest(args=args):
                result = subprocess.run([str(self.binary), *args], capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
