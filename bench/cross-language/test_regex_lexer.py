"""Regex state machines and lexer ports checked against the independent oracle."""
import os
from pathlib import Path
import random
import sys
import tempfile
import unittest

import regex_lexer_bench as runner

oracle = runner.oracle


def token_hash(tokens):
    """The README's hash, computed from an explicit (kind, start, length) list."""
    h = 2166136261
    for token in tokens:
        for v in token:
            h = ((h ^ v) * 16777619) % 2 ** 32
    return h


class OracleTests(unittest.TestCase):
    def test_compiler_and_simulation_agree_with_python_re(self):
        rnd = random.Random(7)
        patterns = [b'a', b'ab|c', b'(a|b)*c', b'a{2,3}b', b'a{0,2}', b'x?y+', b'[a-c]+d', b'[^a]b', b'.a.',
                    b'(ab){2}', b'a{3,}', b'(a*)*b', b'', b'(|a)b', rb'a\.b', b'[a-]x', b'(a?){3}a{3}', b'[]a]',
                    *(p for p, _ in oracle.PATTERNS.values())]
        for pattern in patterns:
            for _ in range(200):
                data = bytes(rnd.choice(b'abcdx.-]@\n') for _ in range(rnd.randrange(40)))
                with self.subTest(pattern=pattern, data=data):
                    self.assertEqual(oracle.regex_expected(pattern, data)[:3], oracle.regex_reference(pattern, data))

    def test_line_rules(self):
        # lines, matched, line-number sum: no extra line after a final newline; empty lines count.
        self.assertEqual(oracle.regex_expected(b'x', b'')[:3], (0, 0, 0))
        self.assertEqual(oracle.regex_expected(b'x', b'\n\nx')[:3], (3, 1, 3))
        self.assertEqual(oracle.regex_expected(b'', b'a\n\n')[:3], (2, 2, 3))
        # Two RANGE tests at each of the 3 bytes of "zzz" for "ab": both start states stay active.
        self.assertEqual(oracle.regex_expected(b'a|b', b'zzz'), (1, 0, 0, 6, 1))

    def test_pathological_work_is_exactly_linear(self):
        for name in ('optional-24', 'nested-plus'):
            pattern = oracle.PATTERNS[name][0]
            one = oracle.regex_expected(pattern, oracle.PATHOLOGICAL_BLOCK)
            many = oracle.regex_expected(pattern, oracle.pathological_fixture(385 * 37 + 100))
            self.assertEqual(many, (16 * 37, one[1] * 37, many[2], one[3] * 37, one[4]))
        self.assertEqual(oracle.regex_expected(oracle.PATTERNS['optional-24'][0], oracle.PATHOLOGICAL_BLOCK)[1:3], (1, 16))

    def test_lexer_rules_from_explicit_tokens(self):
        cases = {
            b'0..10': [(3, 0, 1), (6, 1, 2), (3, 3, 2)],
            b'1.e5 1e+ 7u32 2.5E-3x': [(3, 0, 1), (6, 1, 1), (1, 2, 2), (3, 5, 2), (6, 7, 1), (3, 9, 4), (4, 14, 7)],
            b'fn fnx // \xce\xb1 \n"a\\"\xe2\x82\xac"': [(2, 0, 2), (1, 3, 3), (7, 7, 6), (5, 14, 8)],
            b'a->b::c=>d/=e#': [(1, 0, 1), (6, 1, 2), (1, 3, 1), (6, 4, 2), (1, 6, 1), (6, 7, 2), (1, 9, 1),
                                (6, 10, 2), (1, 12, 1), (6, 13, 1)],
        }
        for data, tokens in cases.items():
            counts = [sum(1 for t in tokens if t[0] == k) for k in range(1, 8)]
            with self.subTest(data=data):
                self.assertEqual(oracle.lex_expected(data), ('ok', len(tokens), token_hash(tokens), counts))
        for data, offset in ((b'"abc', 0), (b'x "a\nb"', 2), (b'"a\\\n"', 0), (b'x $', 2), (b'\xc3\xa9', 0), (b'a`', 1)):
            with self.subTest(data=data):
                self.assertEqual(oracle.lex_expected(data), ('error', offset))

    def test_fixtures_are_exact(self):
        self.assertEqual(len(oracle.log_fixture(12345)), 12345)
        source = oracle.source_fixture(54321)
        self.assertEqual(len(source), 54321)
        self.assertEqual(oracle.lex_expected(source)[0], 'ok')
        self.assertEqual(oracle.sha(oracle.log_fixture(runner.MIB)), runner.FIXTURE_SHA256[('log', 1)])
        self.assertEqual(oracle.sha(oracle.source_fixture(runner.MIB)), runner.FIXTURE_SHA256[('source', 1)])


class PortTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix='regex-lexer-tests-')
        cls.addClassCleanup(temp.cleanup)
        cls.out = Path(temp.name)
        cls.launcher, cls.pure, cls.controls, _ = runner.build(cls.out, Path(os.environ['ZORN']))
        cls.program, cls.fixture, cls.pattern = cls.out / 'program', cls.out / 'fixture', cls.out / 'pattern'
        cls.log = oracle.log_fixture(64 * 1024)
        cls.pathological = oracle.pathological_fixture(385 * 8)

    def regex_cases(self):
        edge = [b'', b'\n', b'\n\ntimeout', b'x\r\ntimeout\r\n', b'\xff\xfetimeout\n\x00\n', b'timeou\ntimeout']
        cases = [(p, self.log if kind == 'log' else self.pathological) for p, kind in oracle.PATTERNS.values()]
        return cases + [(p, d) for p in (b'', b'timeout', b'(a|b)*c') for d in edge]

    def run_port(self, command, args, expected, size, timeout=None):
        return runner.sample(self.launcher, command, args, expected, size, timeout)

    def test_every_port_matches_the_oracle(self):
        self.assertEqual(set(self.pure), set(runner.PURE))
        lexer_inputs = [oracle.source_fixture(64 * 1024), b'', b'0..10 1e+ 1.5e3x 1.e5 7u32', b'a//b\nc',
                        b'"a\\"b" x', b'"abc', b'"a\nb"', b'x $', b'"a\\\n"', b'\xc3\xa9', b'a->b::c=>d/=e#']
        for label, command in self.pure.items():
            for pattern, data in self.regex_cases():
                self.program.write_bytes(oracle.program(pattern))
                self.fixture.write_bytes(data)
                lines, matched, linesum, steps, states = oracle.regex_expected(pattern, data)
                for mode, work in (('nfa', steps), ('dfa', states)):
                    with self.subTest(port=label, mode=mode, pattern=pattern, size=len(data)):
                        self.run_port(command, [mode, self.program, self.fixture], (lines, matched, linesum, work),
                                      len(data))
            for data in lexer_inputs:
                self.fixture.write_bytes(data)
                with self.subTest(port=label, workload='lex', data=data[:40]):
                    self.run_port(command, ['lex', self.program, self.fixture], oracle.lex_expected(data), len(data))

    def test_ports_reject_bad_programs_and_the_dfa_limit(self):
        limit = b'(a|b)*a(a|b){13}c'
        rng = random.Random(3)
        data = bytes(rng.choice(b'ab') for _ in range(300000))
        with self.assertRaisesRegex(ValueError, 'DFA state limit'):
            oracle.regex_expected(limit, data)
        valid = oracle.program(b'a')
        bad = {'dfa limit': oracle.program(limit), 'start out of range': b'ZRX1\x01\x00\x01\x00' + bytes(8),
               'magic': b'ZRX2' + valid[4:], 'truncated': valid[:-1], 'unknown op': valid[:8] + b'\x07' + valid[9:],
               'target out of range': valid[:12] + b'\xff\x00' + valid[14:]}
        self.fixture.write_bytes(data)
        for label, command in self.pure.items():
            for name, program in bad.items():
                self.program.write_bytes(program)
                for mode in (('dfa',) if name == 'dfa limit' else ('nfa', 'dfa')):
                    with self.subTest(port=label, case=name, mode=mode):
                        with self.assertRaisesRegex(RuntimeError, 'benchmark failed'):
                            self.run_port(command, [mode, self.program, self.fixture], (0, 0, 0, 0), len(data))

    def test_controls_match_the_oracle(self):
        self.assertEqual(set(self.controls), set(runner.CONTROLS))
        for label, command in self.controls.items():
            for pattern, data in self.regex_cases():
                if oracle.PATTERNS['optional-24'][0] == pattern or oracle.PATTERNS['nested-plus'][0] == pattern:
                    continue
                self.pattern.write_bytes(pattern)
                self.fixture.write_bytes(data)
                with self.subTest(control=label, pattern=pattern, size=len(data)):
                    self.run_port(command, [self.pattern, self.fixture], oracle.regex_expected(pattern, data)[:3] + (0,),
                                  len(data))
            # A smaller instance of the pathological shape must still finish and be exact.
            pattern, data = b'(a?){6}a{6}', b'aaaaa\naaaaaa\n' * 50
            self.pattern.write_bytes(pattern)
            self.fixture.write_bytes(data)
            with self.subTest(control=label, pattern=pattern):
                self.run_port(command, [self.pattern, self.fixture], (100, 50, 2550, 0), len(data))

    def test_control_timeout_is_reported_and_kills_the_process(self):
        sleeper = [sys.executable, '-c', 'import time; time.sleep(60)']
        self.assertIsNone(self.run_port(sleeper, [], (0, 0, 0, 0), 1, timeout=0.5))

    def test_rejects_wrong_results_and_malformed_output(self):
        for text, message in (('1 1 1 1 5', 'result mismatch'), ('1 1 1 1', 'result mismatch'),
                              ('1 1 1 1 0', 'malformed'), ('a b', 'malformed'), ('', 'malformed')):
            fake = [sys.executable, '-c', f'print({text!r})']
            with self.subTest(output=text), self.assertRaisesRegex(ValueError, message):
                self.run_port(fake, [], (1, 1, 1, 2), 1)
        fake = [sys.executable, '-c', 'print("ok 1 2 0 0 0 0 0 1 0 9")']
        with self.assertRaisesRegex(ValueError, 'result mismatch'):
            self.run_port(fake, [], ('ok', 1, 3, [0, 0, 0, 0, 0, 1, 0]), 1)
        fake = [sys.executable, '-c', 'print("error 4 9")']
        with self.assertRaisesRegex(ValueError, 'result mismatch'):
            self.run_port(fake, [], ('error', 3), 1)


if __name__ == '__main__':
    unittest.main()
