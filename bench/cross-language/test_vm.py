"""Bytecode contract, corruption rejection and container-wide dispatch checks."""
import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from vm import bench, programs, python_vm


class VMTests(unittest.TestCase):
    def test_guest_results_counts_and_coverage(self):
        golden_counts = {'fib': 31932, 'sieve': 1717, 'sorting': 7319, 'opcodes': 76}
        for name, make in programs.PROGRAMS.items():
            with self.subTest(program=name):
                coverage = set()
                vm = python_vm.run_vm(make(), coverage)
                self.assertEqual((vm['registers'], vm['memory']), programs.expected(name))
                self.assertEqual(vm['steps'], golden_counts[name])
                self.assertEqual(bench.expected_steps(name), golden_counts[name])
                if name == 'opcodes': self.assertEqual(coverage, set(range(32)))
        self.assertEqual(bench.expected_ast(), 121)
        counter = [0]
        self.assertEqual(python_vm.evaluate(python_vm.make_tree(), 0, counter), 121)
        self.assertEqual(counter[0], 511)

    def test_rejects_all_categories_of_corruption(self):
        regs, memory = programs.expected('fib')
        valid = {'vm': {'registers': regs, 'memory': memory, 'steps': 31932},
                 'ast': 121, 'ast_visits': 511, 'vm_ns': 12, 'ast_ns': 9}
        bench.validate([valid], 'fib', 1)
        for field in ('register', 'memory', 'steps', 'ast', 'visits', 'time', 'bool'):
            sample = copy.deepcopy(valid)
            if field == 'register': sample['vm']['registers'][0] += 1
            if field == 'memory': sample['vm']['memory'][127] = 1
            if field == 'steps': sample['vm']['steps'] += 1
            if field == 'ast': sample['ast'] += 1
            if field == 'visits': sample['ast_visits'] -= 1
            if field == 'time': sample['vm_ns'] = 0
            if field == 'bool': sample['vm']['memory'][0] = False
            with self.subTest(field=field), self.assertRaises(ValueError):
                bench.validate([sample], 'fib', 1)
        with self.assertRaises(ValueError): bench.validate([], 'fib', 1)

    def test_benchmark_modules_do_not_collide_during_discovery(self):
        for modules in (('test_startup_size_compile', 'test_vm'), ('test_vm', 'test_startup_size_compile')):
            script = (
                'import importlib, pathlib, sys; '
                f'sys.path.insert(0, {str(HERE)!r}); '
                f'importlib.import_module({modules[0]!r}); importlib.import_module({modules[1]!r}); '
                'startup = importlib.import_module("test_startup_size_compile"); '
                'vm = importlib.import_module("test_vm"); '
                'assert pathlib.Path(startup.programs.__file__).parent.name == "startup_size_compile"; '
                'assert pathlib.Path(vm.programs.__file__).parent.name == "vm"; '
                'assert vm.bench.programs is vm.programs'
            )
            with self.subTest(order=modules):
                subprocess.run([sys.executable, '-IB', '-c', script], check=True)

    def test_assembler_rejects_bad_inputs(self):
        a = programs.Assembler()
        with self.assertRaises(ValueError): a.emit('NOPE')
        a.label('again')
        with self.assertRaises(ValueError): a.label('again')
        a.emit('JMP', 'missing')
        with self.assertRaises(KeyError): a.assemble()

    @unittest.skipUnless(os.environ.get('ZORN'), 'requires the shared benchmark container')
    def test_all_languages_all_guests(self):
        p = subprocess.run([sys.executable, '-IB', str(HERE / 'vm/bench.py'), '--warmup', '0', '--samples', '1'],
                           text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        report = json.loads(p.stdout)
        self.assertEqual({case['program'] for case in report['cases']}, set(programs.PROGRAMS))
        for case in report['cases']:
            self.assertEqual(set(case['implementations']), set(bench.LANGUAGES))
            for result in case['implementations'].values():
                batch, = result['runs']
                bench.validate(batch, case['program'], 1)


if __name__ == '__main__': unittest.main()
