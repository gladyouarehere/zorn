"""Exercise the multi-megabyte word-count corpus, oracles and adapters."""
import collections
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

import word_count_bench as bench


class WordCountFixtureTests(unittest.TestCase):
    def test_exact_bytes_and_construction_oracle(self):
        with tempfile.TemporaryDirectory() as tmp:
            path, oracle = Path(tmp) / 'input', Path(tmp) / 'oracle'
            case = bench.fixture(path, oracle, bench.MIB, 10_000)
            self.assertEqual(path.stat().st_size, bench.MIB)
            text = path.read_bytes().decode('utf-8')
            separators = '[' + ''.join(re.escape(chr(c)) for c in bench.SPACE_POINTS) + ']+'
            counts = collections.Counter(w for w in re.split(separators, text) if w)
            expected = b''.join(word.encode() + b'\t' + str(count).encode() + b'\n'
                                for word, count in sorted(counts.items(), key=lambda p: p[0].encode()))
            self.assertEqual(len(counts), 10_000)
            self.assertEqual(sum(counts.values()), case['tokens'])
            self.assertEqual(expected, oracle.read_bytes())
            self.assertEqual(hashlib.sha256(expected).hexdigest(), case['output_sha256'])
            for char in 'éλ東京мирمرحباन🍀𐐷':
                self.assertTrue(char in text, f'missing character {char}')
            for c in bench.SPACE_POINTS:
                self.assertTrue(chr(c) in text, f'missing separator U+{c:04X}')


@unittest.skipUnless(os.environ.get('AGENTLANG'), 'requires the shared benchmark container')
class WordCountImplementationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix='al-word-test-')
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.commands, cls.launcher, cls.env = bench.build(cls.out, Path(os.environ['AGENTLANG']))

    def check_all(self, data, expected, tokens):
        (self.out / 'input.txt').write_bytes(data)
        expected_hash = hashlib.sha256(expected).hexdigest()
        for label, command in self.commands.items():
            with self.subTest(implementation=label):
                result = bench.sample(label, command, self.launcher, self.out, self.env, expected_hash, tokens)
                self.assertEqual(result['output_sha256'], expected_hash)
                self.assertGreater(result['wall_ns'], 0)
                self.assertGreater(result['wait4_peak_rss_kib'], 0)

    def test_all_whitespace_and_non_whitespace_scalars(self):
        # Includes NUL, BOM, the non-White_Space controls, and UTF-16 sort inversion.
        words = ['z', '\ufeff', '\ue000', '𐀀', 'x\0y', '\x1c', '\u2060', 'café']
        text = ''.join(word + chr(c) for word in words for c in bench.SPACE_POINTS) + 'z'
        counts = {word: len(bench.SPACE_POINTS) for word in words}
        counts['z'] += 1
        expected = b''.join(word.encode() + b'\t' + str(count).encode() + b'\n'
                            for word, count in sorted(counts.items(), key=lambda p: p[0].encode()))
        self.check_all(text.encode(), expected, sum(counts.values()))

    def test_empty_and_chunk_boundary(self):
        self.check_all(b'', b'', 0)
        self.check_all('\ufeffa\u0085z'.encode(), b'z\t1\n' + '\ufeffa\t1\n'.encode(), 2)
        word = b'a' * 4095 + '🙂'.encode()
        self.check_all(word + b' ' + word, word + b'\t2\n', 2)

    def test_each_adapter_rejects_malformed_utf8_without_output(self):
        for data in (b'\x80', b'\xc0\x80', b'\xed\xa0\x80', b'\xf4\x90\x80\x80', b'\xf0\x9f\x99'):
            (self.out / 'input.txt').write_bytes(b'valid ' + data)
            for label, command in self.commands.items():
                with self.subTest(implementation=label, data=data):
                    env = {**self.env, 'AGENTLANG_FILES_ROOT': str(self.out), 'TMPDIR': str(self.out)}
                    result = subprocess.run([str(x) for x in bench.command_for(label, command, self.out)],
                                            env=env, capture_output=True, timeout=30)
                    self.assertNotEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout, b'')

    def test_digest_mismatch_fails_run(self):
        (self.out / 'input.txt').write_bytes(b'')
        with self.assertRaisesRegex(ValueError, 'output SHA-256 mismatch'):
            bench.sample('Python', [sys.executable, '-c', 'print("wrong")'], self.launcher,
                         self.out, self.env, hashlib.sha256(b'right\n').hexdigest())


if __name__ == '__main__':
    unittest.main()
