"""Oracle and adapter tests of the gemm-ikj focus case.

python3 -B -m unittest discover -s bench/steady/cases -p test_gemm_ikj.py
"""
import array
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

CASES = Path(__file__).resolve().parent
sys.path.insert(0, str(CASES.parents[1]))  # bench/, for `from steady import steady`
spec = importlib.util.spec_from_file_location("zorn_focus_case_gemm_ikj_test", CASES / "gemm-ikj.py")
gemm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gemm)
N = gemm.N


def ikj_output(fixture):
    """The C = A x B the kernels compute, in the same i,k,j order, from the binary fixture."""
    values = array.array("d")
    values.frombytes(fixture)
    if sys.byteorder != "little":
        values.byteswap()
    a, b, c = values[:N * N], values[N * N:], [0.0] * (N * N)
    for i in range(N):
        for k in range(N):
            value = a[i * N + k]
            row = i * N
            for j in range(N):
                c[row + j] += value * b[k * N + j]
    out = array.array("d", c)
    if sys.byteorder != "little":
        out.byteswap()
    return out.tobytes()


def corrupt(payload, element, delta=1.0 / 1024):
    values = array.array("d")
    values.frombytes(payload)
    values[element] += delta
    return values.tobytes()


class GemmIkjOracle(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fixture = gemm.NUM["input_data"]("gemm", N)
        cls.good = ikj_output(cls.fixture)

    def prep(self):
        return {"expected": gemm.NUM["gemm_expected"](N), "verified": {}}

    def checked(self, payload, prep=None):
        prep = prep or self.prep()
        prep["verified"][gemm.digest(payload)] = payload
        sample = {"ns_per_unit": 1.0, "result": gemm.digest(payload)}
        gemm.check(prep, "c", sample)
        return prep, sample

    def test_reuses_the_numeric_suite(self):
        self.assertEqual(len(self.fixture), 2 * N * N * 8)
        self.assertIn("-ffp-contract=off", gemm.NUM["CFLAGS"])
        self.assertEqual(gemm.NUM["CFLAGS"][0], "-O2")
        self.assertNotIn("-ffast-math", gemm.NUM["CFLAGS"])

    def test_correct_output_passes_every_element(self):
        prep, sample = self.checked(self.good)
        report = prep["verified"][sample["result"]]
        self.assertEqual(report["max_abs_error"], 0.0)  # Exact: small integers / 256.
        gemm.check(prep, "zorn", sample)  # A verified digest is accepted again.

    def test_one_corrupted_element_fails(self):
        for element in (0, N + 1, N * N // 2 + 7, N * N - 1):
            with self.subTest(element=element), self.assertRaisesRegex(ValueError, "dot-product oracle"):
                self.checked(corrupt(self.good, element))

    def test_wrong_length_nonfinite_and_missing_outputs_fail(self):
        for payload in (self.good[:-8], self.good + bytes(8), corrupt(self.good, 5, float("nan"))):
            with self.subTest(size=len(payload)), self.assertRaises(ValueError):
                self.checked(payload)
        with self.assertRaisesRegex(ValueError, "no recorded output"):
            gemm.check(self.prep(), "c", {"ns_per_unit": 1.0, "result": gemm.digest(self.good)})

    def test_checksum_must_name_the_output(self):
        prep = self.prep()
        prep["verified"][gemm.digest(self.good)] = corrupt(self.good, 3)
        with self.assertRaisesRegex(ValueError, "checksum"):
            gemm.check(prep, "c", {"ns_per_unit": 1.0, "result": gemm.digest(self.good)})

    def test_a_failed_digest_is_not_cached_as_verified(self):
        bad = corrupt(self.good, 9)
        prep = self.prep()
        for _ in range(2):
            with self.assertRaises(ValueError):
                self.checked(bad, prep)

    def test_load_numeric_refuses_a_changed_suite(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "bench.py"
            path.write_text("import run\nCFLAGS = ['-O2']\ndef input_data(mode, n): pass\n")
            with self.assertRaisesRegex(ValueError, "gemm_expected"):
                gemm.load_numeric(path)

    @unittest.skipUnless(shutil.which(os.environ.get("CC", "cc")), "needs a C compiler")
    def test_real_c_control_passes_and_its_corruption_fails(self):
        cc = os.environ.get("CC", "cc")
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            subprocess.run([cc, "-std=c17", *gemm.NUM["CFLAGS"], gemm.NUMERIC / "native_host.c",
                            gemm.NUMERIC / "native.c", "-o", out / "native", "-lm"], check=True)
            (out / "in").write_bytes(self.fixture)
            subprocess.run([out / "native", str(gemm.MODE_GEMM), str(N), out / "in", out / "c"],
                           check=True, stdout=subprocess.DEVNULL)
            payload = (out / "c").read_bytes()
        self.assertEqual(payload, self.good)
        self.checked(payload)
        with self.assertRaisesRegex(ValueError, "dot-product oracle"):
            self.checked(corrupt(payload, N * 3 + 2))


if __name__ == "__main__":
    unittest.main()
