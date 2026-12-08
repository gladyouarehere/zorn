#!/usr/bin/env python3
"""Correctness checks for text benchmark inputs and independent oracles."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("text_fixtures", HERE / "text/fixtures.py")
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
sys.path.insert(0, str(HERE))
import text_bench
import text_attribution


class TextFixtureTests(unittest.TestCase):
    def test_exact_lengths_utf8_and_rejection(self):
        for kind in ("text", "csv", "log"):
            for multilingual in (False, True):
                for size in (127, 128, 129, 1024, fixtures.MIB):
                    with self.subTest(kind=kind, multilingual=multilingual, size=size):
                        data = fixtures.corpus(kind, size, multilingual)
                        self.assertEqual(len(data), size)
                        self.assertEqual(fixtures.oracle("validate", data), (True, size))
                        operation = {"text": "codepoints", "csv": "csv", "log": "log"}[kind]
                        accepted, checksum = fixtures.oracle(operation, data)
                        self.assertTrue(accepted)
                        self.assertGreater(checksum, 0)
                        self.assertEqual(fixtures.oracle(operation, fixtures.malformed(data)), (False, 0))

    def test_unicode_fixture_contains_every_requested_script(self):
        data = fixtures.corpus("text", 1024, True).decode()
        for part in ("é", "Ε", "Р", "ع", "日", "🙂", "e\u0301"):
            self.assertIn(part, data)

    def test_text_oracles_are_byte_based_and_slice_at_boundaries(self):
        data = "needle-🙂-needle".encode()
        self.assertEqual(fixtures.oracle("find", data), (True, 12 + 2 * 257))
        self.assertEqual(fixtures.oracle("codepoints", data), (True, sum(map(ord, "needle-🙂-needle"))))
        self.assertEqual(fixtures.oracle("slice", data), (True, len(data) + ord('n')))
        data = b'a' * 4095 + '🙂'.encode() + b'z'
        self.assertEqual(fixtures.oracle("slice", data), (True, len(data) + ord('a') + ord('z')))
        self.assertEqual(fixtures.oracle("find", b"needleneedle"), (True, 6 + 2 * 257))

    def test_csv_quotes_newlines_and_semantic_checksum(self):
        data = b'a,"b,c","d""e","f\r\ng"\r\n'
        payload = b'ab,cd"ef\r\ng'
        self.assertEqual(fixtures.oracle("csv", data), (True, sum(payload) + 4 * 13 + 257))
        self.assertEqual(fixtures.oracle("csv", b'a,b,c,'), (True, sum(b'abc') + 4 * 13 + 257))
        self.assertEqual(fixtures.oracle("csv", b''), (True, 0))
        for bad in (b'a,b,c"d,e\r\n', b'a,b,"c"z,d\r\n', b'a,b,"c,d\r\n',
                    b'a,b,c,d\n', b'a,b,c\r\n', b'a,b,c,d\r\nx,y\r\n'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                fixtures.oracle("csv", bad)

    def test_log_parses_fields_and_rejects_bad_records(self):
        line = b'127.0.0.1 - user [date] "GET / HTTP/1.1" 200 4\n'
        self.assertEqual(fixtures.oracle("log", line), (True, sum(line) + 257 + 200 * 13 + 4))
        for bad in (line[:-1], line.replace(b'127.', b'999.'), line.replace(b' 200 ', b' 999 '),
                    line.replace(b'GET', b'get'), line.replace(b' 4\n', b' 4294967296\n')):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                fixtures.oracle("log", bad)

        # Unicode line-separator code points inside a path are ordinary data.
        unicode_path = line.replace(b'GET / ', 'GET /\u2028\u0085 '.encode())
        self.assertEqual(fixtures.oracle("log", unicode_path),
                         (True, sum(unicode_path) + 257 + 200 * 13 + 4))

    def test_all_utf8_error_classes_reject_before_parsing(self):
        invalid = (b'\x80', b'\xc0\x80', b'\xe0\x80\x80', b'\xed\xa0\x80',
                   b'\xf4\x90\x80\x80', b'\xf0\x9f\x99', b'\xff')
        for operation in ("validate", "find", "slice", "codepoints", "csv", "log"):
            for data in invalid:
                with self.subTest(operation=operation, data=data):
                    self.assertEqual(fixtures.oracle(operation, data), (False, 0))


@unittest.skipUnless(os.environ.get("ZORN"), "requires the shared benchmark container")
class TextImplementationsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="zorn-text-test-")
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.commands = text_bench.smoke.build(cls.out)
        cls.launcher = text_bench.build_launcher(cls.out)
        cls.fixture = cls.out / 'test-input'

    def check_all(self, operation, data, expected):
        self.fixture.write_bytes(data)
        op = text_bench.OPERATIONS.index(operation)
        for label, command in self.commands.items():
            with self.subTest(operation=operation, implementation=label, data=data[:40]):
                result = text_bench.sample(command, self.launcher, self.fixture, op, 0, 1, False, expected)
                if label not in text_bench.PROFILED:
                    text_bench.allocation_data(label, result, None)

    def test_all_implementations_agree_on_valid_and_malformed_inputs(self):
        for operation in text_bench.OPERATIONS:
            kind = operation if operation in ('csv', 'log') else 'text'
            valid = fixtures.corpus(kind, 8193, True)
            for data in (valid, fixtures.malformed(valid)):
                self.check_all(operation, data, fixtures.oracle(operation, data))

    def test_boundaries_and_parser_rejection_agree(self):
        for operation, data in (
            ('validate', b''),
            ('find', '🙂needle-needle'.encode()),
            ('slice', b'a' * 4095 + '🙂'.encode() + b'z'),
            ('codepoints', 'A\0🙂e\u0301'.encode()),
            ('csv', b'a,"b,c","d""e","f\r\ng"\r\n'),
            ('log', '127.0.0.1 - u [t] "GET /\u2028\u0085 HTTP/1.1" 200 4\n'.encode()),
        ):
            self.check_all(operation, data, fixtures.oracle(operation, data))
        for operation, data in (
            ('csv', b'a,b,c"d,e\r\n'), ('csv', b'a,b,c,d\n'),
            ('log', b'999.0.0.1 - u [t] "GET / HTTP/1.1" 200 1\n'),
            ('log', b'127.0.0.1 - u [t] "GET / HTTP/1.1" 200 4294967296\n'),
        ):
            self.check_all(operation, data, (False, 0))
        for data in (b'\x80', b'\xc0\x80', b'\xed\xa0\x80', b'\xf4\x90\x80\x80', b'\xf0\x9f\x99'):
            self.check_all('validate', data, (False, 0))

    def test_profiled_allocation_results_have_explicit_scopes(self):
        data = fixtures.corpus('text', 8193, True)
        self.fixture.write_bytes(data)
        expected = fixtures.oracle('slice', data)
        for label in text_bench.PROFILED:
            with self.subTest(implementation=label):
                command = self.commands[label]
                timed = text_bench.sample(command, self.launcher, self.fixture, 2, 0, 1, False, expected)
                profiled = text_bench.sample(command, self.launcher, self.fixture, 2, 0, 1, True, expected)
                allocation = text_bench.allocation_data(label, timed, profiled)
                self.assertEqual(allocation['measurement'], 'separate profiled pass')
                self.assertTrue(allocation['scope'])
                if label == 'Python':
                    self.assertGreater(allocation['counts'][0]['object'], 0)
                else:
                    self.assertGreater(allocation['counts'][0], 0)

    def test_bad_checksum_and_bad_allocation_metrics_are_rejected(self):
        fake = ('import json; print(json.dumps({"accepted": True, "checksum": 99, '
                '"ns_per_step": [10], "allocation_calls": [1]}))')
        with self.assertRaisesRegex(ValueError, 'oracle mismatch'):
            text_bench.sample([sys.executable, '-c', fake], self.launcher, self.fixture,
                              0, 0, 1, False, (True, 100))
        with self.assertRaisesRegex(ValueError, 'invalid allocation counts'):
            text_bench.allocation_data('Rust', {'allocation_calls': [-1]}, None)
        with self.assertRaisesRegex(ValueError, 'missing'):
            text_bench.allocation_data('Rust', {'allocation_calls': []}, None)


class TextAttributionCheckTests(unittest.TestCase):
    """The attribution run rejects inconsistent results without the container."""

    def result(self, kind, **changes):
        result = {"accepted": True, "checksum": 4096, "ns_per_step": [10, 11], "mode": kind,
                  "domain_growths": [9, 9], "destroys": [1, 1], "minor_faults": [3, 3],
                  "grow_ns": [4, 4], "destroy_ns": [1, 1]}
        if kind not in text_attribution.TIMED:
            del result["grow_ns"], result["destroy_ns"]
        if kind in ("retained", "validate-only", "copy-only"):
            result["domain_growths"] = [0, 0]
        if kind == "copy-fresh":
            result["domain_growths"] = [1, 1]
        result.update(changes)
        return result

    def test_consistent_results_pass(self):
        for mode in text_attribution.ZORN_MODES:
            text_attribution.check(self.result(mode), 2, (True, 4096), mode)
        text_attribution.check({"accepted": True, "checksum": 4096, "ns_per_step": [5, 6]}, 2, (True, 4096), "C++")

    def test_inconsistent_results_are_rejected(self):
        for mode, changes, message in (
            ("fresh", {"checksum": 4095}, "oracle mismatch"),
            ("fresh", {"accepted": False, "checksum": 0}, "oracle mismatch"),
            ("fresh", {"domain_growths": [9, 8]}, "vary"),
            ("fresh", {"domain_growths": [0, 0]}, "construction"),
            ("fresh", {"ns_per_step": [10]}, "invalid timings"),
            ("fresh", {"mode": "retained"}, "host ran mode"),
            ("fresh-timed", {"grow_ns": [20, 4]}, "exceed"),
            ("fresh-timed", {"destroy_ns": [1]}, "invalid destroy_ns"),
            ("retained", {"domain_growths": [1, 1]}, "grew the domain"),
            ("retained", {"destroys": [0, 0]}, "one retained String"),
            ("validate-only", {"minor_faults": [-1, 0]}, "invalid minor_faults"),
            ("copy-fresh", {"domain_growths": [2, 2]}, "one exact allocation"),
            ("copy-fresh", {"grow_ns": None}, "invalid grow_ns"),
        ):
            with self.subTest(mode=mode, changes=changes), self.assertRaisesRegex(ValueError, message):
                text_attribution.check(self.result(mode, **changes), 2, (True, 4096), mode)

    def test_cases_cover_both_sizes_alphabets_and_conditions(self):
        seen = set()
        for case, data in text_attribution.cases():
            self.assertEqual(len(data), case["size_bytes"])
            expected = fixtures.oracle("validate", data)
            self.assertEqual(expected, (True, len(data)) if case["input"] == "valid" else (False, 0))
            seen.add((case["size_bytes"], case["alphabet"], case["input"]))
        self.assertEqual(len(seen), 8)
        for mode in text_attribution.UNVALIDATED:
            self.assertNotIn(mode, text_attribution.variants("malformed"))
            self.assertIn(mode, text_attribution.variants("valid"))


@unittest.skipUnless(os.environ.get("ZORN"), "requires the shared benchmark container")
class TextAttributionTests(unittest.TestCase):
    """Every attribution variant matches the oracle on small and boundary inputs."""

    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="zorn-text-attribution-test-")
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.host, cls.binary, cls.cpp = text_attribution.build(cls.out, Path(os.environ["ZORN"]))
        cls.fixture = cls.out / "input"

    def check_variants(self, data, condition):
        self.fixture.write_bytes(data)
        expected = fixtures.oracle("validate", data)
        for mode in text_attribution.variants(condition):
            command = [self.cpp] if mode == text_attribution.NATIVE else [self.host, self.binary]
            with self.subTest(mode=mode, data=data[:24], size=len(data)):
                result = text_attribution.run(command, self.fixture, 1, 2, expected, mode)
                if mode in text_attribution.TIMED and expected[1]:
                    self.assertGreater(min(result["grow_ns"]), 0)

    def test_fixture_cases_at_4_kib(self):
        for case, data in text_attribution.cases():
            if case["size_bytes"] == 4096:
                self.check_variants(data, case["input"])

    def test_empty_and_malformed_sequences(self):
        self.check_variants(b"", "valid")
        self.check_variants("A\0🙂e\u0301".encode(), "valid")
        for data in (b"\x80", b"\xc0\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xf0\x9f\x99", b"a" * 4095 + b"\xff"):
            self.check_variants(data, "malformed")

    def test_host_rejects_diagnostic_modes_outside_validate(self):
        self.fixture.write_bytes(b"abc")
        for args in (("1", "1", "1", "fresh-timed"), ("0", "0", "1", "retained"), ("0", "1", "1", "unknown")):
            with self.subTest(args=args):
                process = subprocess.run([str(self.host), str(self.binary), str(self.fixture), *args],
                                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                self.assertEqual(process.returncode, 2)


if __name__ == "__main__":
    unittest.main()
