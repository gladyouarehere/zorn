"""Independent numerical controls and the complete physics benchmark matrix."""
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
spec = importlib.util.spec_from_file_location('physics_benchmark', HERE/'physics/bench.py')
bench = importlib.util.module_from_spec(spec); spec.loader.exec_module(bench)
oracle = bench.oracle

class PhysicsOracleTests(unittest.TestCase):
    def test_oracle_does_not_reuse_another_suite_module(self):
        other = object()
        with mock.patch.dict(sys.modules, {'oracle': other}):
            loaded = bench.load_oracle()
            self.assertTrue(callable(loaded.simulate))
            self.assertIs(sys.modules['oracle'], other)

    def test_jacobi_eigenmode_and_corruption(self):
        n = 16
        values = bench.fixture('grid', n)
        expected = bench.expected_for('grid', n, values)
        result = bench.verify('grid', n, bench.pack(expected), expected, values)
        self.assertAlmostEqual(result['l2_norm'], result['expected_l2_norm'], places=13)
        bad = expected[:]; bad[n+1] += 0.001
        with self.assertRaisesRegex(ValueError, 'value mismatch'):
            bench.verify('grid', n, bench.pack(bad), expected, values)
        bad[-1] = float('nan')
        with self.assertRaisesRegex(ValueError, 'nonfinite'):
            bench.verify('grid', n, bench.pack(bad), expected, values)

    def test_tree_matches_direct_force_and_uses_approximation(self):
        inputs = bench.fixture('tree', 64)
        a, b, _, _, mass = inputs
        root = oracle.partition(list(range(len(a))), a, b, mass)
        direct = oracle.direct_forces(a, b, mass)
        approximate = []
        for i in range(len(a)):
            force = [0.0, 0.0]; oracle.acceleration(root, i, a, b, force); approximate.append(force)
        error = math.sqrt(sum((f[0]-g[0])**2+(f[1]-g[1])**2 for f,g in zip(approximate,direct)))
        norm = math.sqrt(sum(g[0]**2+g[1]**2 for g in direct))
        self.assertGreater(error, 0.0)
        self.assertLess(error/norm, 0.02)

    def test_two_body_exact_integration_and_corruption(self):
        v = [[0.25, 0.75], [0.5, 0.5], [0.0, 0.0], [0.0, 0.0], [0.5, 0.5]]
        expected = oracle.simulate(v)
        a,b,vx,vy = [part[:] for part in v[:4]]
        for _ in range(3):
            force = oracle.direct_forces(a,b,v[4])
            for i in range(2):
                vx[i] += force[i][0]*0.0001; vy[i] += force[i][1]*0.0001
                a[i] += vx[i]*0.0001; b[i] += vy[i]*0.0001
        self.assertEqual(expected, a+b+vx+vy)
        result = bench.verify('tree', 2, bench.pack(expected), expected, v)
        self.assertGreater(result['kinetic_energy'], 0.0)
        expected_bad = expected[:]; expected_bad[4] += 0.001
        with self.assertRaisesRegex(ValueError, 'value mismatch'):
            bench.verify('tree', 2, bench.pack(expected_bad), expected, v)
        with self.assertRaisesRegex(ValueError, 'length mismatch'):
            bench.verify('tree', 2, bench.pack(expected)[:-1], expected, v)

    def test_sample_rejects_stale_output(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)/'result'; output.write_bytes(b'stale')
            with mock.patch.object(bench, 'command', return_value='{"elapsed_ns":1}'):
                with self.assertRaises(FileNotFoundError):
                    bench.sample(['broken'], 'grid', 16, Path(temp)/'input', output, [], [])

@unittest.skipUnless(os.environ.get('ZORN'), 'requires the shared benchmark container')
class PhysicsImplementationsTests(unittest.TestCase):
    def test_every_port_and_workload(self):
        args = [sys.executable,'-IB',str(HERE/'physics/bench.py'),'--rounds','1','--grid-size','16','--bodies','64']
        report = json.loads(subprocess.check_output(args,text=True))
        self.assertEqual(set(report['cases']), {'grid/16','tree/64'})
        for case,data in report['cases'].items():
            self.assertEqual(set(data['implementations']),set(bench.IMPLEMENTATIONS))
            for name,result in data['implementations'].items():
                with self.subTest(case=case,implementation=name):
                    self.assertGreater(result['median_ns'],0)
                    self.assertGreater(result['ratio_to_c'],0)
                    self.assertTrue(result['runs'][0]['verification'])

if __name__ == '__main__': unittest.main()
