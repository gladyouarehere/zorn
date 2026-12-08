"""Independent fixture and expected-wire generator for the benchmark profile."""
import struct

MASK = bytes.fromhex('12345678')
U32 = struct.Struct('>I')


def record(ident, text, values):
    return struct.pack('>II', ident, len(text)) + text + struct.pack('>III', *values)


def fixture(size):
    if size < 0 or size % 1024:
        raise ValueError('size must be a nonnegative multiple of 1024')
    phrase = 'café 世界 🙂 Δ | '.encode('utf-8')
    text = (phrase * (1004 // len(phrase) + 1))[:1004]
    while True:
        try:
            text.decode('utf-8')
            break
        except UnicodeDecodeError:
            text = text[:-1]
    text += b'.' * (1004 - len(text))
    out = bytearray()
    for i in range(size // 1024):
        out.extend(record(i, text, (i, (i * 127 + 128) & 0xffffffff, 0xffffffff - i)))
    return bytes(out)


def _var(x):
    out = []
    while x > 127:
        out.append((x % 128) + 128)
        x //= 128
    out.append(x)
    return bytes(out)


def _arg(major, value):
    if value < 24:
        return bytes((major * 32 + value,))
    if value <= 255:
        return bytes((major * 32 + 24, value))
    if value <= 65535:
        return bytes((major * 32 + 25,)) + struct.pack('>H', value)
    return bytes((major * 32 + 26,)) + U32.pack(value)


def _integer(value):
    if value < 128:
        return bytes((value,))
    if value < 256:
        return b'\xcc' + bytes((value,))
    if value < 65536:
        return b'\xcd' + struct.pack('>H', value)
    return b'\xce' + U32.pack(value)


def _text_header(length):
    if length < 32:
        return bytes((0xa0 + length,))
    if length < 256:
        return b'\xd9' + bytes((length,))
    if length < 65536:
        return b'\xda' + struct.pack('>H', length)
    return b'\xdb' + U32.pack(length)


def wire(format_name, source):
    """Encode fixture records independently of the measured Python codec."""
    out = bytearray()
    pos = 0
    while pos < len(source):
        start = pos
        if len(source) - pos < 8:
            raise ValueError('short fixture header')
        ident, length = struct.unpack_from('>II', source, pos)
        pos += 8
        if length > len(source) - pos - 12:
            raise ValueError('short fixture record')
        text = source[pos:pos + length]
        text.decode('utf-8')
        pos += length
        values = struct.unpack_from('>III', source, pos)
        pos += 12
        if format_name == 'protobuf':
            packed = b''.join(map(_var, values))
            body = b'\x08' + _var(ident) + b'\x12' + _var(length) + text + b'\x1a' + _var(len(packed)) + packed
            out.extend(_var(len(body)) + body)
        elif format_name == 'msgpack':
            out.extend(b'\x83\xa2id' + _integer(ident) + b'\xa4text' + _text_header(length) + text
                       + b'\xa6values\x93' + b''.join(map(_integer, values)))
        elif format_name == 'cbor':
            out.extend(b'\xa3\x62id' + _arg(0, ident) + b'\x64text' + _arg(3, length) + text
                       + b'\x66values\x83' + b''.join(_arg(0, x) for x in values))
        elif format_name == 'websocket':
            payload = source[start:pos]
            n = len(payload)
            if n < 126:
                header = bytes((0x82, 0x80 + n))
            elif n <= 65535:
                header = b'\x82\xfe' + struct.pack('>H', n)
            else:
                header = b'\x82\xff' + struct.pack('>Q', n)
            out.extend(header + MASK)
            out.extend(x ^ MASK[i % 4] for i, x in enumerate(payload))
        else:
            raise ValueError(format_name)
    return bytes(out)
