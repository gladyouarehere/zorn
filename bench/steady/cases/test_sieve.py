from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from steady.focus import load_case

case = load_case('sieve')


class SieveOracle(unittest.TestCase):
    def test_positions_not_only_count(self):
        for size, count in [(5000, 669), (257, 55)]:
            flags = case.expected(size)
            self.assertEqual((flags[0], sum(flags) - 1, case.sieve_oracle(size)[0]), (1, count, count))
            row = {'result': count, 'result_final': count}
            case.verify(row, flags, count, flags)
            wrong = bytearray(flags)
            wrong[2], wrong[3] = wrong[3], wrong[2]
            with self.assertRaises(ValueError):
                case.verify(row, wrong, count, flags)
            with self.assertRaises(ValueError):
                case.verify({**row, 'result_final': count - 1}, flags, count, flags)
