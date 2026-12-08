"""Known wire vectors, strict frame validation and cross-language agreement."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / 'wire'))
import codec
import wire_fixtures as fixtures
import wire_smoke as smoke

GOLDEN = {
    'protobuf': '0b08011201411a0400018001',
    'msgpack': '83a2696401a474657874a141a676616c756573930001cc80',
    'cbor': 'a362696401647465787461416676616c7565738300011880',
    'websocket': '829512345678123456791234567953345678123456781334567892',
}


def invalid_text_frame(fmt, invalid):
    raw = fixtures.record(7, b'a' * len(invalid), [0, 128, 0xffffffff])
    wire = bytearray(fixtures.wire(fmt, raw))
    if fmt == 'websocket':
        # The test payload is small: two-byte frame header, four-byte mask,
        # and eight bytes of record header precede the text.
        for i, b in enumerate(invalid):
            wire[6 + 8 + i] = b ^ fixtures.MASK[(8 + i) % 4]
    else:
        start = wire.index(b'a' * len(invalid))
        wire[start:start + len(invalid)] = invalid
    return bytes(wire)


def malformed(fmt):
    valid = fixtures.wire(fmt, fixtures.record(7, b'aaaa', [0, 128, 0xffffffff]))
    # Each nonempty prefix below is a partial frame, never an empty stream.
    cases = [valid[:1], valid[:2], valid[:len(valid)//2], valid[:-1],
             valid + valid[:-1],
             invalid_text_frame(fmt, b'\xf0\x80\x80\x80'),
             invalid_text_frame(fmt, b'\xc0\x80'),
             invalid_text_frame(fmt, b'\x80'),
             invalid_text_frame(fmt, b'\xed\xa0\x80'),
             invalid_text_frame(fmt, b'\xf4\x90\x80\x80'),
             invalid_text_frame(fmt, b'\xe2\x82')]
    if fmt == 'protobuf':
        cases += [b'\x80', b'\xff\xff\xff\xff\x10', b'\x81\x00\x00', b'\x7f']
    elif fmt == 'msgpack':
        cases += [bytes((valid[0] ^ 1,)) + valid[1:], b'\x83\xa2id\x00\xa4text\xdb\xff\xff\xff\xff']
        at = valid.index(b'\xa6values\x93') + 7
        cases.append(valid[:at] + b'\x92' + valid[at + 1:])
    elif fmt == 'cbor':
        cases += [bytes((valid[0] ^ 1,)) + valid[1:], b'\xa3\x62id\x00\x64text\x7a\xff\xff\xff\xff']
        at = valid.index(b'\x66values\x83') + 7
        cases.append(valid[:at] + b'\x82' + valid[at + 1:])
    elif fmt == 'websocket':
        cases += [b'\x82\x00', bytes((0x92,)) + valid[1:], bytes((0x81,)) + valid[1:],
                  b'\x82\xfe\x00\x7d' + b'\0' * 4,
                  b'\x82\xff\x80' + b'\0' * 7 + b'\0' * 4]
    return list(dict.fromkeys(cases))


class WireOracleTests(unittest.TestCase):
    def test_published_format_layouts_and_roundtrip(self):
        raw = fixtures.record(1, b'A', [0, 1, 128])
        for fmt, expected in GOLDEN.items():
            with self.subTest(format=fmt):
                self.assertEqual(fixtures.wire(fmt, raw).hex(), expected)
                self.assertEqual(codec.encode(fmt, raw).hex(), expected)
                self.assertEqual(codec.decode(fmt, bytes.fromhex(expected)), raw)

    def test_full_frame_prefixes_and_malformed_inputs(self):
        raw = fixtures.record(7, b'multilingual \xc3\xa9', [0, 128, 0xffffffff])
        for fmt in smoke.FORMATS:
            wire = fixtures.wire(fmt, raw)
            for i in range(1, len(wire)):
                with self.subTest(format=fmt, prefix=i), self.assertRaises(codec.Invalid):
                    codec.decode(fmt, wire[:i])
            for case in malformed(fmt):
                with self.subTest(format=fmt, case=case.hex()), self.assertRaises(codec.Invalid):
                    codec.decode(fmt, case)

    def test_fixture_and_boundary_lengths(self):
        data = fixtures.fixture(1024 * 3)
        self.assertEqual(len(data), 3072)
        self.assertEqual(data, fixtures.fixture(3072))
        raw = b''.join(fixtures.record(n, b'x' * n, [0, 128, 0xffffffff])
                       for n in (0, 11, 12, 23, 24, 31, 32, 105, 106, 255, 256, 65515, 65516, 65535, 65536))
        for fmt in smoke.FORMATS:
            expected = fixtures.wire(fmt, raw)
            self.assertEqual(codec.encode(fmt, raw), expected)
            self.assertEqual(codec.decode(fmt, expected), raw)


@unittest.skipUnless(os.environ.get('ZORN'), 'requires the shared benchmark container')
class WireImplementationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix='zorn-wire-test-')
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.out = Path(cls.temporary.name)
        cls.commands, _ = smoke.build(cls.out)
        cls.input = cls.out / 'input'
        cls.expected = cls.out / 'expected'

    def check_all(self, fmt, mode, source, expected):
        self.input.write_bytes(source)
        target = None
        if expected is not None:
            self.expected.write_bytes(expected)
            target = self.expected
        for label, command in self.commands.items():
            with self.subTest(implementation=label, format=fmt, mode=mode, length=len(source)):
                smoke.sample(command, fmt, mode, self.input, target, timeout=120)

    def test_encoding_and_decoding_boundaries(self):
        raw = b''.join(fixtures.record(i, text, [i, 128, 0xffffffff - i]) for i, text in enumerate(
            [b'', b'A', b'\0\xf4\x8f\xbf\xbf', 'café 世界 🙂'.encode(), b'x' * 31, b'x' * 32, b'x' * 105, b'x' * 106,
             b'x' * 255, b'x' * 256, b'x' * 65515, b'x' * 65516, b'x' * 65535, b'x' * 65536]))
        for fmt in smoke.FORMATS:
            wire = fixtures.wire(fmt, raw)
            self.check_all(fmt, 'encode', raw, wire)
            self.check_all(fmt, 'decode', wire, raw)
            self.check_all(fmt, 'encode', b'', b'')
            self.check_all(fmt, 'decode', b'', b'')

    def test_all_ports_reject_malformed_frames(self):
        for fmt in smoke.FORMATS:
            for case in malformed(fmt):
                self.check_all(fmt, 'decode', case, None)

    def test_all_ports_reject_malformed_source_records(self):
        valid = fixtures.record(1, b'A', [0, 1, 128])
        for fmt in smoke.FORMATS:
            for source in (valid[:-1], fixtures.record(1, b'\xc0\x80', [0, 1, 2])):
                self.check_all(fmt, 'encode', source, None)

    def test_websocket_decoder_accepts_arbitrary_mask(self):
        raw = fixtures.record(7, 'café'.encode(), [0, 128, 0xffffffff])
        frame = bytearray(fixtures.wire('websocket', raw))
        new_mask = b'\xde\xad\xbe\xef'
        for i in range(len(raw)):
            frame[6 + i] ^= fixtures.MASK[i % 4] ^ new_mask[i % 4]
        frame[2:6] = new_mask
        self.check_all('websocket', 'decode', frame, raw)

    def test_wrong_expected_bytes_fail(self):
        self.input.write_bytes(fixtures.record(1, b'A', [0, 1, 128]))
        self.expected.write_bytes(b'wrong')
        for label, command in self.commands.items():
            with self.subTest(implementation=label), self.assertRaises(RuntimeError):
                smoke.sample(command, 'protobuf', 'encode', self.input, self.expected, timeout=120)


if __name__ == '__main__':
    unittest.main()
