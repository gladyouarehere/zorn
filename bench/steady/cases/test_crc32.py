from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from steady.focus import load_case

case = load_case('crc32')


class CRC32Oracle(unittest.TestCase):
    def test_known_answers_and_corrupted_tail(self):
        oracle = case.fixtures['oracle']
        self.assertEqual(oracle('crc32', b''), '00000000')
        self.assertEqual(oracle('crc32', b'123456789'), 'cbf43926')
        data = bytearray(case.fixtures['corpus'](case.SIZE))
        prep = {'digest': oracle('crc32', data)}
        data[-1] ^= 1
        with self.assertRaisesRegex(ValueError, 'digest'):
            case.check(prep, 'zorn', {'result': oracle('crc32', data)})
