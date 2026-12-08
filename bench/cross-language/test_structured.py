#!/usr/bin/env python3
"""Check structured fixture construction, full AST parity and instrumentation."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import structured_bench as bench

fixtures = bench.fixtures


def xml_tree(element):
    if element.tag == 'string':
        return element.text or ''
    if element.tag != 'array':
        raise ValueError(element.tag)
    return [xml_tree(child) for child in element]


class StructuredFixtureTests(unittest.TestCase):
    def test_exact_size_deep_tree_and_canonicalization(self):
        for fmt in fixtures.FORMATS:
            for size in (4096, fixtures.MIB):
                with self.subTest(format=fmt, size=size):
                    data, serial, ast = fixtures.corpus(fmt, size)
                    self.assertEqual(len(data), size)
                    self.assertNotEqual(data, serial)
                    self.assertTrue(ast.startswith(b'(' * fixtures.DEPTH))
                    if fmt == 'toml':
                        self.assertEqual(tomllib.loads(data.decode())['value'], tomllib.loads(serial.decode())['value'])
                    elif fmt == 'yaml':
                        self.assertEqual(json.loads(data), json.loads(serial))
                    elif fmt == 'xml':
                        self.assertEqual(xml_tree(ET.fromstring(data)), xml_tree(ET.fromstring(serial)))
                    else:
                        self.assertEqual(ast, serial)
                    self.assertEqual((data, serial, ast), fixtures.corpus(fmt, size))

    def test_serialization_distinguishes_tree_structure_and_contents(self):
        cases = [['a', ['b']], [['a'], 'b'], ['a', ['c']], ['a', []], ['a', ['']]]
        for fmt in fixtures.FORMATS:
            digests = {hashlib.sha256(fixtures.document(case, fmt)).hexdigest() for case in cases}
            self.assertEqual(len(digests), len(cases))

    def test_bad_metrics_are_rejected(self):
        for label in bench.SCOPES:
            with self.subTest(label=label), self.assertRaises(ValueError):
                bench.allocation_data(label, {'parse_allocations': -1, 'serialize_allocations': 1})


@unittest.skipUnless(os.environ.get('ZORN'), 'requires the shared benchmark container')
class StructuredImplementationsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix='zorn-structured-tests-')
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.commands, cls.launcher, cls.counter = bench.build(cls.out)
        cls.fixture = cls.out / 'fixture'

    def check_all(self, fmt, root):
        data = fixtures.document(root, fmt, False)
        serial, ast = fixtures.document(root, fmt), fixtures.document(root, 'sexp')
        expected = hashlib.sha256(serial).hexdigest(), hashlib.sha256(ast).hexdigest()
        self.fixture.write_bytes(data)
        for label, command in self.commands.items():
            with self.subTest(format=fmt, implementation=label):
                result = bench.sample(label, command, self.launcher, self.counter, self.fixture,
                                      fixtures.FORMATS.index(fmt), self.out, expected)
                if label not in bench.PROFILED:
                    counts = bench.allocation_data(label, result)
                    self.assertGreater(counts['parse'], 0)
                    self.assertGreater(counts['serialize'], 0)
                canonical = self.out / 'canonical'; canonical.write_bytes((self.out / 'output').read_bytes())
                bench.sample(label, command, self.launcher, self.counter, canonical,
                             fixtures.FORMATS.index(fmt), self.out, expected)

    def test_nested_tree_escapes_empty_values_and_roundtrip(self):
        root = [[], '', ['a"b', '\\', '\n\t', '<&>', "'"], [['deep']], 'last']
        for fmt in fixtures.FORMATS:
            self.check_all(fmt, root)

    def test_rejects_truncation_escapes_and_trailing_input(self):
        cases = (
            (0, b'value = ["a"'), (0, b'value = ["\\x"]'),
            (1, b'["a",]'), (1, b'[] trailing'), (1, b'["\xff"]'),
            (2, b'<array><string>&bad;</string></array>'), (2, b'<array><string>a</string>'),
            (3, b'("a"'), (3, b'("a") trailing'), (3, b'("a""b")'),
        )
        for fmt, data in cases:
            self.fixture.write_bytes(data)
            for label, implementation in self.commands.items():
                with self.subTest(format=fmt, implementation=label, data=data):
                    args = [str(x) for x in (*implementation, self.fixture, fmt, self.out / 'badout', self.out / 'badast')]
                    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                            env={**os.environ, 'STRUCT_PROFILE': '0'})
                    self.assertNotEqual(result.returncode, 0, (label, data, result.stdout))

    def test_profiled_allocation_counts(self):
        root = [['a long string ' * 10, ['another string ' * 8]], [], 'end']
        fmt = 'yaml'; self.fixture.write_bytes(fixtures.document(root, fmt, False))
        expected = tuple(hashlib.sha256(x).hexdigest() for x in
                         (fixtures.document(root, fmt), fixtures.document(root, 'sexp')))
        for label in bench.PROFILED:
            with self.subTest(implementation=label):
                result = bench.sample(label, self.commands[label], self.launcher, self.counter,
                                      self.fixture, fixtures.FORMATS.index(fmt), self.out, expected, True)
                counts = bench.allocation_data(label, result)
                self.assertEqual(counts['measurement'], 'separate profiled pass')
                if label == 'Python':
                    self.assertGreater(counts['parse']['object'], 0)
                    self.assertGreater(counts['serialize']['object'], 0)
                else:
                    self.assertGreater(counts['parse'], 0)
                    self.assertGreater(counts['serialize'], 0)

    def test_rejects_a_copy_instead_of_serializing_the_ast(self):
        self.fixture.write_bytes(b'[ "x" ]\n')
        script = ('import pathlib,sys; p=pathlib.Path(sys.argv[1]).read_bytes(); '
                  'pathlib.Path(sys.argv[3]).write_bytes(p); pathlib.Path(sys.argv[4]).write_bytes(p); '
                  'print("{\\"parse_ns\\":1,\\"serialize_ns\\":1}")')
        root = ['x']
        expected = tuple(hashlib.sha256(x).hexdigest() for x in
                         (fixtures.document(root, 'yaml'), fixtures.document(root, 'sexp')))
        with self.assertRaisesRegex(ValueError, 'canonical SHA-256 mismatch'):
            bench.sample('Python', [sys.executable, '-c', script], self.launcher, self.counter,
                         self.fixture, 1, self.out, expected)


if __name__ == '__main__':
    unittest.main()
