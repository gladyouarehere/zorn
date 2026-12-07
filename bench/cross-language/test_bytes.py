"""Standard digest vectors and LZ4 roundtrips for every byte benchmark port."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / 'bytes'))
import byte_smoke as smoke


class ByteOracleTests(unittest.TestCase):
    def test_published_vectors(self):
        vectors = (
            ('sha256', b'', 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'),
            ('sha256', b'abc', 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'),
            ('sha256', b'abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq',
             '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1'),
            ('sha256', b'a' * 1000000, 'cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0'),
            ('crc32', b'123456789', 'cbf43926'),
            ('fnv1a', b'', '811c9dc5'), ('fnv1a', b'a', 'e40c292c'), ('fnv1a', b'foobar', 'bf9cf968'),
        )
        for op, data, expected in vectors:
            with self.subTest(operation=op, length=len(data)):
                self.assertEqual(smoke.oracle(op, data), expected)

    def test_independent_lz4_decoder_handles_overlap_and_rejects_bad_blocks(self):
        self.assertEqual(smoke.decode_lz4(b'\x10A\x01\x00\x50BBBBB', 10), b'AAAAABBBBB')
        self.assertEqual(smoke.decode_lz4(b'\x00', 0), b'')
        for encoded, size in ((b'', 0), (b'\xf0', 0), (b'\x10A\x00\x00', 5),
                              (b'\x10A\x02\x00', 5), (b'\x20A', 2),
                              (b'\x10A\x01\x00\x00', 3)):
            with self.subTest(encoded=encoded), self.assertRaises(ValueError):
                smoke.decode_lz4(encoded, size)

    def test_corpus_is_deterministic_exact_and_mixed(self):
        data = smoke.corpus(8193)
        self.assertEqual(len(data), 8193)
        self.assertEqual(data, smoke.corpus(8193))
        self.assertEqual(data[:4096], data[4096:8192])
        self.assertGreater(len(set(data[:2048])), 200)
        self.assertEqual(data[2048:2112], bytes([19]) * 64)


@unittest.skipUnless(os.environ.get('AGENTLANG'), 'requires the shared benchmark container')
class ByteImplementationsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix='al-byte-test-')
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.commands, _ = smoke.build(cls.out)
        cls.path = cls.out / 'input'
        cls.encoded = cls.out / 'encoded'

    def check_all(self, operation, data, expected=None):
        self.path.write_bytes(data)
        if expected is None:
            expected = smoke.oracle(operation, data)
        reference_block = None
        for label, command in self.commands.items():
            with self.subTest(implementation=label, operation=operation, length=len(data)):
                smoke.sample(command, self.path, operation, expected, warmup=1, samples=2,
                             compressed=self.encoded if operation == 'lz4' else None, timeout=60)
                if operation == 'lz4':
                    block = self.encoded.read_bytes()
                    if reference_block is None:
                        reference_block = block
                    else:
                        self.assertEqual(block, reference_block)
                    if len(data) >= 4000 and (len(set(data)) == 1 or data == b'abcdef' * 1000):
                        self.assertLess(len(block), len(data) // 10)

    def test_all_ports_match_published_vectors(self):
        for op, data, digest in (
            ('sha256', b'', 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'),
            ('sha256', b'abc', 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'),
            ('sha256', b'abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq',
             '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1'),
            ('sha256', b'a' * 1000000, 'cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0'),
            ('crc32', b'123456789', 'cbf43926'),
            ('fnv1a', b'', '811c9dc5'), ('fnv1a', b'foobar', 'bf9cf968'),
        ):
            self.check_all(op, data, digest)

    def test_padding_and_bit_boundaries(self):
        for n in (55, 56, 63, 64, 65, 127, 128, 129, 1024):
            self.check_all('sha256', smoke.corpus(n))
        for op in ('crc32', 'fnv1a'):
            self.check_all(op, bytes(range(256)) * 4)

    def test_lz4_roundtrips_and_independent_decoder(self):
        for data in (b'', b'X', b'x' * 5, b'x' * 16, b'x' * 4000, bytes(range(256)),
                     b'a' * 19 + b'xyz' + b'b' * 271 + bytes(range(256)), b'abcdef' * 1000, smoke.corpus(8193)):
            self.check_all('lz4', data)

    def test_all_ports_reject_wrong_digest(self):
        self.path.write_bytes(b'abc')
        for label, command in self.commands.items():
            with self.subTest(implementation=label):
                with self.assertRaises(RuntimeError):
                    smoke.sample(command, self.path, 'sha256', '0' * 64, warmup=1, samples=2, timeout=30)


if __name__ == '__main__':
    unittest.main()
