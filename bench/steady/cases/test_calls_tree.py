"""Independent oracle and invocation-count tests for both calls focus cases."""
import importlib.util
from pathlib import Path
import sys
import unittest

CASES = Path(__file__).resolve().parent
sys.path.insert(0, str(CASES.parents[1]))
spec = importlib.util.spec_from_file_location("calls_tree_case", CASES / "calls-tree.py")
calls = importlib.util.module_from_spec(spec)
spec.loader.exec_module(calls)


class CallsOracle(unittest.TestCase):
    def test_known_results(self):
        for name, size, result in [("calls-tree", 0, 0), ("calls-tree", 1, 1),
                                   ("calls-tree", 13, 233), ("calls-tree", 25, 75025),
                                   ("calls-depth", 0, 0), ("calls-depth", 1, 1),
                                   ("calls-depth", 73, 73), ("calls-depth", 2000, 2000)]:
            self.assertEqual(calls.oracle(name, size, 1), (1 << 32) + result)

    def test_wrong_result_and_invocation_count_are_rejected(self):
        for name, size, steps in [("calls-tree", 25, 40), ("calls-depth", 2000, 10000)]:
            prep = {"name": name, "size": size, "validate": 3, "warmup": 5, "steps": steps}
            valid = {"result": calls.oracle(name, size, 3),
                     "result_final": calls.oracle(name, size, 8 + steps)}
            calls.check(prep, "zorn", valid)
            for field, increment in (("result", 1), ("result_final", 1),
                                     ("result", 1 << 32), ("result_final", 1 << 32)):
                broken = {**valid, field: valid[field] + increment}
                with self.assertRaises(ValueError):
                    calls.check(prep, "c", broken)


if __name__ == "__main__":
    unittest.main()
