from array import array
import math
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from steady.focus import load_case

case = load_case('jacobi')


class GridOracle(unittest.TestCase):
    def test_final_grid_and_faults(self):
        n = case.N
        initial = case.fixture()
        expected = [v * math.cos(math.pi/(n-1))**case.STEPS for v in initial]
        for wrong_neighbor in (False, True):
            a, b = initial[:], array('d', [0]) * len(initial)
            for _ in range(case.STEPS):
                for y in range(1, n-1):
                    for p in range(y*n+1, (y+1)*n-1):
                        b[p] = 0.25 * (a[p-n] + a[p+n] + a[p-1] + a[p-1 if wrong_neighbor else p+1])
                a, b = b, a
            if wrong_neighbor:
                with self.assertRaisesRegex(ValueError, 'grid mismatch'):
                    case.verify(a.tobytes(), expected)
            else:
                case.verify(a.tobytes(), expected)
                with self.assertRaisesRegex(ValueError, 'grid mismatch'):
                    case.verify(b.tobytes(), expected)
                a[n] = 1e-20  # Within the interior tolerance, invalid on the boundary.
                with self.assertRaisesRegex(ValueError, 'nonzero boundary'):
                    case.verify(a.tobytes(), expected)
