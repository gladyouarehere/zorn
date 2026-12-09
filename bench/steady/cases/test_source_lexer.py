import hashlib
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from steady.focus import load_case

case = load_case('source-lexer')


class SourceLexerOracle(unittest.TestCase):
    def test_pinned_input_and_all_token_outputs(self):
        data = case.oracle['source_fixture'](case.SIZE)
        self.assertEqual(hashlib.sha256(data).hexdigest(), '78ff7c7690c2441aaa927a397929ef213b9e4b8bb46d4f59f349300dd08313b8')
        self.assertEqual(case.expected(data), ('ok', 7860, 3471826322, 1866, 674, 607, 153, 449, 3975, 136))

    def test_error_offset_and_same_size_misclassification(self):
        self.assertEqual(case.expected(b'let x="bad'), ('error', 6))
        want = case.expected(b'fn(x)->"a\\\"b"//end')
        wrong = case.expected(b'xx(x)->"a\\\"b"//end')
        self.assertEqual(want[1], wrong[1])
        with self.assertRaisesRegex(ValueError, 'oracle'):
            case.check({'expected': want}, 'c', {'result': wrong})
