"""Independent input, corruption, and all-language sorting/search checks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import sort_bench as bench
import sort_python as kernels


class SortOracleTests(unittest.TestCase):
    def test_deterministic_inputs_and_checksums(self):
        self.assertEqual(list(bench.values(5, "random")),
                         [-180148361, 1295015530, -1512310079, -883124948, 81661595])
        expected = {
            "random": (14552834638505405595, 12057947317780079723),
            "nearly_sorted": (12738590312836549461, 12167608586423915642),
            "reverse": (7104491598016832099, 2149441321957456590),
            "duplicates": (7140133065081339489, 2150081421333897545),
        }
        for distribution, (numbers, strings) in expected.items():
            self.assertEqual(bench.checksum(33, distribution, "i64"), numbers)
            self.assertEqual(bench.checksum(33, distribution, "string"), strings)

    def test_sortedness_and_permutation_corruption_are_rejected(self):
        original = sorted(bench.values(33, "random"))
        expected = bench.checksum(33, "random", "i64")
        kernels.verify(original, None, False, expected)
        unsorted = original.copy()
        unsorted[0], unsorted[-1] = unsorted[-1], unsorted[0]
        with self.assertRaisesRegex(ValueError, "not sorted"):
            kernels.verify(unsorted, None, False, expected)
        replaced = original.copy()
        replaced[-1] = replaced[-2]
        with self.assertRaisesRegex(ValueError, "permutation mismatch"):
            kernels.verify(replaced, None, False, expected)
        with self.assertRaisesRegex(ValueError, "permutation mismatch"):
            kernels.verify(original[:-1], None, False, expected)

    def test_search_checks_hit_miss_and_first_duplicate(self):
        values = sorted(bench.values(33, "duplicates"))
        answers = [0] * len(values)
        kernels.searches(values, answers, False)
        expected = bench.checksum(33, "duplicates", "i64")
        kernels.verify(values, answers, False, expected)
        wrong_miss = answers.copy()
        wrong_miss[1] = 0
        with self.assertRaisesRegex(ValueError, "missing key found"):
            kernels.verify(values, wrong_miss, False, expected)
        duplicate = next(i for i in range(0, len(values), 2)
                         if answers[i] + 1 < len(values) and values[answers[i] + 1] == values[answers[i]])
        wrong_hit = answers.copy()
        wrong_hit[duplicate] += 1
        with self.assertRaisesRegex(ValueError, "invalid lower bound"):
            kernels.verify(values, wrong_hit, False, expected)

    def test_runner_rejects_bad_checksum_and_timings(self):
        for result in ({"checksum": "8", "ns_per_step": [10]},
                       {"checksum": "7", "ns_per_step": []},
                       {"checksum": "7", "ns_per_step": [0]},
                       {"checksum": "7", "ns_per_step": [True]}):
            with self.subTest(result=result), self.assertRaises(ValueError):
                bench.sample([sys.executable, "-c", "print(" + repr(json.dumps(result)) + ")"], 7, 1)

    def test_encoding_keeps_all_supported_cases_distinct(self):
        codes = {bench.config(size, kind, dist, algorithm)
                 for size in (1, 10000, 100000, 1000000)
                 for kind in bench.TYPES for dist in bench.DISTRIBUTIONS for algorithm in bench.ALGORITHMS}
        self.assertEqual(len(codes), 4 * 2 * 4 * 5)
        with self.assertRaises(ValueError):
            bench.config(1 << 20, "i64", "random", "radix")


class SortContainerTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("AGENTLANG"), "requires the shared benchmark container")
    def test_wrong_permutation_checksum_aborts_every_language(self):
        with tempfile.TemporaryDirectory(prefix="al-sort-negative-") as temporary:
            out = Path(temporary)
            implementations, _ = bench.build(out, Path(os.environ["AGENTLANG"]))
            data = out / "input.txt"
            original = list(bench.values(33, "random"))
            data.write_text("".join(f"{v}\n" for v in original), encoding="ascii")
            expected = bench.checksum(33, "random", "i64")
            wrong = str(expected ^ 1)
            for language, launcher in implementations.items():
                if language == "agentlang":
                    args = launcher + [str(bench.config(33, "i64", "random", "quicksort")), "0", "1", wrong]
                else:
                    args = launcher + ["i64", "quicksort", str(data), "0", "1", wrong]
                with self.subTest(language=language):
                    result = subprocess.run(args, text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0, f"{language} accepted a wrong checksum")
            # A value shifted by 2^32 has the same four low bytes. The range
            # guard must reject it rather than letting the hash hide corruption.
            original[0] += 1 << 32
            data.write_text("".join(f"{v}\n" for v in original), encoding="ascii")
            for language, launcher in implementations.items():
                if language == "agentlang":  # Its checked u32 cast enforces the same bound.
                    continue
                args = launcher + ["i64", "quicksort", str(data), "0", "1", str(expected)]
                with self.subTest(language=language, corruption="high bits"):
                    result = subprocess.run(args, text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0, f"{language} accepted an out-of-range value")

    @unittest.skipUnless(os.environ.get("AGENTLANG"), "requires the shared benchmark container")
    def test_all_languages_all_kernels_and_edge_sizes(self):
        command = [sys.executable, "-IB", str(HERE / "sort_bench.py"), "--sizes", "1", "33",
                   "--warmup", "0", "--samples", "2", "--rounds", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(len(report["cases"]), 80)
        names = {"agentlang", "C", "C++", "Rust", "Java", "Go", "Zig", "Node.js", "Python"}
        for case in report["cases"]:
            with self.subTest(size=case["size"], kind=case["type"],
                              distribution=case["distribution"], algorithm=case["algorithm"]):
                self.assertEqual(case["checksum"], str(bench.checksum(case["size"], case["distribution"], case["type"])))
                self.assertEqual(set(case["implementations"]), names)
                for implementation in case["implementations"].values():
                    run, = implementation["runs"]
                    self.assertEqual(run["checksum"], case["checksum"])
                    self.assertEqual(len(run["ns_per_step"]), 2)
                    self.assertTrue(all(n > 0 for n in run["ns_per_step"]))


if __name__ == "__main__":
    unittest.main()
