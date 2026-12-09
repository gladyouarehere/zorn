from array import array
import math
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from steady.focus import load_case

case = load_case('fft')


class FFTOracle(unittest.TestCase):
    def test_impulse(self):
        n = case.N
        expected = case.expected([1] + [0]*(n-1))
        actual = array('d', [1]*n + [0]*n)
        case.NUM['verify']('fft', n, actual.tobytes(), expected)
        actual[0] += 1e-10  # Equivalent within tolerance, not byte-identical.
        case.NUM['verify']('fft', n, actual.tobytes(), expected)
        actual[0] = 2
        with self.assertRaisesRegex(ValueError, 'Parseval'):
            case.NUM['verify']('fft', n, actual.tobytes(), expected)

    def test_complex_tone_bin_and_phase(self):
        n, k = case.N, 13
        signal = [1j * complex(math.cos(math.tau*k*i/n), math.sin(math.tau*k*i/n)) for i in range(n)]
        expected = case.expected(signal)
        actual = array('d', [0.]*(2*n))
        actual[n+k] = n
        case.NUM['verify']('fft', n, actual.tobytes(), expected)
        for wrong in (n+k+1, k):  # Same energy, wrong bin or phase.
            corrupt = actual[:]
            corrupt[n+k], corrupt[wrong] = 0, n
            with self.assertRaisesRegex(ValueError, 'direct DFT'):
                case.NUM['verify']('fft', n, corrupt.tobytes(), expected)
