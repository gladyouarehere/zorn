"""Independent numerical/framebuffer oracles and all benchmark ports."""
from array import array
import cmath
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

bench = load('numeric_benchmark', HERE/'numeric/bench.py')
oracle = load('numeric_framebuffer_oracle', HERE/'numeric/oracle.py')


def pack(values):
    values = array('d', values)
    if sys.byteorder != 'little': values.byteswap()
    return values.tobytes()


class NumericOracleTests(unittest.TestCase):
    def test_gemm_exact_every_element_and_wrong_output(self):
        n = 16
        expected = bench.gemm_expected(n)
        actual = []
        for i in range(n):
            for j in range(n):
                dot = sum(((((i*17+k*13)%31)-15)/16.0)*(((((j*19+k*7)%29)-14)/16.0)) for k in range(n))
                self.assertEqual(expected[i][j], dot)
                actual.append(dot)
        self.assertEqual(bench.verify('gemm',n,pack(actual),expected)['error_norm'], 0)
        actual[-1] += 1
        with self.assertRaisesRegex(ValueError, 'GEMM element error'):
            bench.verify('gemm',n,pack(actual),expected)

    def test_fft_parseval_and_selected_bins_reject_corruption(self):
        n = 16
        source = [complex((((i*17)%251)-125)/128.0, (((i*29)%241)-120)/128.0) for i in range(n)]
        dft = [sum(source[i]*cmath.exp(-2j*math.pi*k*i/n) for i in range(n)) for k in range(n)]
        expected = bench.fft_expected(n)
        result = [v.real for v in dft] + [v.imag for v in dft]
        bench.verify('fft', n, pack(result), expected)
        swapped = result[:]
        swapped[1], swapped[2] = swapped[2], swapped[1]
        swapped[n+1], swapped[n+2] = swapped[n+2], swapped[n+1]
        with self.assertRaisesRegex(ValueError, 'direct DFT mismatch'):
            bench.verify('fft', n, pack(swapped), expected)
        result[1] += 1.0
        with self.assertRaisesRegex(ValueError, 'FFT'):
            bench.verify('fft',n,pack(result),expected)
        result[1] = float('nan')
        with self.assertRaisesRegex(ValueError, 'nonfinite'):
            bench.verify('fft',n,pack(result),expected)

    def test_graphics_oracles_and_corruption(self):
        for mode in ('ray','raster'):
            for n in (32,512):
                with self.subTest(mode=mode,size=n):
                    frame = getattr(oracle,mode)(n)
                    digest = hashlib.sha256(frame).hexdigest()
                    self.assertEqual(digest,bench.FRAME_SHA256[(mode,n)])
                    bench.verify(mode,n,frame,digest)
                    changed = bytearray(frame); changed[-1] ^= 1
                    with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
                        bench.verify(mode,n,changed,digest)
                    with self.assertRaisesRegex(ValueError, 'length mismatch'):
                        bench.verify(mode,n,frame[:-1],digest)

    def test_sample_rejects_missing_result_instead_of_reusing_previous_file(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)/'result'
            output.write_bytes(b'stale')
            with mock.patch.object(bench, 'command', return_value='{"elapsed_ns":1}'):
                with self.assertRaises(FileNotFoundError):
                    bench.sample(['broken'], 'ray', 32, Path(temp)/'input', output, 'unused')


@unittest.skipUnless(os.environ.get('AGENTLANG'), 'requires the shared benchmark container')
class NumericImplementationsTests(unittest.TestCase):
    def test_every_port_and_workload(self):
        command = [sys.executable,'-IB',str(HERE/'numeric/bench.py'), '--rounds','1',
                   '--gemm-sizes','16','64','--fft-size','64','--image-size','32']
        report = json.loads(subprocess.check_output(command,text=True))
        self.assertEqual(set(report['cases']), {'gemm/16','gemm/64','fft/64','ray/32','raster/32'})
        for case, data in report['cases'].items():
            self.assertEqual(set(data['implementations']), set(bench.IMPLEMENTATIONS))
            for name, result in data['implementations'].items():
                with self.subTest(case=case,implementation=name):
                    self.assertGreater(result['median_ns'],0)
                    self.assertGreater(result['ratio_to_c'],0)
                    self.assertEqual(len(result['runs']),1)
                    self.assertTrue(result['runs'][0]['verification'])

if __name__ == '__main__': unittest.main()
