"""Cross-language tree and DNA ports checked against independent vectors."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import benchgame_dna_bench as runner


class DiscoveryImportTests(unittest.TestCase):
    def test_dna_import_preserves_sandbox_package(self):
        script = """
import sys
from pathlib import Path
here = Path(sys.argv[1])
root = here.parents[1]
sys.path[:0] = [str(here), str(root)]
import benchgame_dna_bench as runner
from bench.sandbox import parallel, showcase
assert Path(runner.oracle.__file__).resolve() == here / 'benchgame_dna/oracle.py'
assert Path(runner.common.__file__).resolve() == here / 'run.py'
assert Path(parallel.__file__).resolve() == root / 'bench/sandbox/parallel.py'
assert Path(showcase.__file__).resolve() == root / 'bench/sandbox/showcase.py'
"""
        subprocess.run([sys.executable, '-IB', '-c', script, str(HERE)], check=True)


class BenchGameDNATests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix='dna-tests-')
        cls.addClassCleanup(temp.cleanup)
        cls.out = Path(temp.name)
        cls.launcher, cls.commands, _ = runner.build(cls.out, Path(os.environ['ZORN']))
        cls.tables = cls.out / 'tables'
        cls.tables.write_bytes(runner.oracle.config())
        cls.fixture = cls.out / 'fixture'
        cls.output = cls.out / 'output'
        cls.fixture.write_bytes(b'')

    def sample(self, command, op, size, expected, iterations=1):
        return runner.sample(self.launcher, command, op, size, self.tables, self.fixture,
                             iterations, expected, self.output)

    def test_published_n1000_reference_vectors(self):
        # Published Benchmarks Game fasta-output.txt and revcomp-output.txt;
        # N=1000 produces 10,000 bases. These hashes are independent of the ports.
        original = runner.oracle.fasta(10000)
        self.assertEqual(runner.oracle.sha(original), '62d1e8d0df7938d2aefda9a37887e0389231ea72c099c29a51afb6edca1bdc73')
        self.assertEqual(runner.oracle.sha(runner.oracle.revcomp(original)),
                         '549dcdcc7df2685145e6cbdfd682469bd9c12ff1beec93c270f8ba447acd4855')

    def test_every_port_produces_each_tree_and_exact_dna(self):
        self.assertEqual(set(self.commands), {'zorn', 'C', 'C++', 'Rust', 'Zig', 'Go',
                                             'Java G1GC', 'Java ZGC', 'Java SerialGC', 'Node.js (V8)', 'Python'})
        for label, command in self.commands.items():
            with self.subTest(port=label, workload='trees'):
                sample = self.sample(command, 0, 5, 63, iterations=3)
                self.assertEqual((sample['nodes'], sample['trees'], sample['short_lived_trees']), (379, 5, 3))
                self.assertEqual(sample['stretch_checksum'], 127)
                self.assertGreater(sample['allocation_throughput_nodes_per_second'], 0)
            for size in (1, 61, 10000):
                with self.subTest(port=label, workload='fasta', size=size):
                    data = runner.oracle.fasta(size)
                    self.sample(command, 1, size, runner.oracle.sha(data))
            for data in (runner.oracle.fasta(10000),
                         b'>all codes\nACGTUMRWSYKVHDBNacgtumrwsykvhdbn\r\n>empty\n>tail\nAaCGt\n',
                         b'>long unwrapped sequence\n' + b'acgt' * 2049):
                with self.subTest(port=label, workload='revcomp', size=len(data)):
                    self.fixture.write_bytes(data)
                    expected = runner.oracle.sha(runner.oracle.revcomp(data))
                    self.sample(command, 2, 0, expected)

    def test_rejects_bad_checksum_and_digest(self):
        # Including one bad tree among valid results must fail the whole run.
        for values in ('127\\n63\\n63\\n62\\n63\\n63', '127\\n63\\n63\\n63\\n63\\n0'):
            bad_trees = [sys.executable, '-c', f'print("{values}")']
            with self.assertRaisesRegex(ValueError, 'tree checksum mismatch'):
                self.sample(bad_trees, 0, 5, 63, iterations=3)
        bad_output = [sys.executable, '-c', 'print("wrong")']
        with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
            self.sample(bad_output, 1, 1, '0' * 64)


if __name__ == '__main__':
    unittest.main()
