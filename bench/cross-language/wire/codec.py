"""Strict, deliberately bounded wire-codec profile used by the benchmark.

This is a benchmark codec, not a general-purpose protocol implementation.
See README.md for the profile and record layout.
"""
from __future__ import annotations

import struct

FORMATS = ('protobuf', 'msgpack', 'cbor', 'websocket')
MAX_U32 = 0xffffffff
MASK = b'\x12\x34\x56\x78'


class Invalid(ValueError):
    """The input does not match the benchmark's documented wire profile."""


class Reader:
    def __init__(self, data):
        self.data = memoryview(data)
        self.pos = 0

    def take(self, n):
        if n < 0 or n > len(self.data) - self.pos:
            raise Invalid('truncated input')
        start = self.pos
        self.pos += n
        return self.data[start:self.pos]

    def byte(self):
        return self.take(1)[0]

    def be(self, n):
        return int.from_bytes(self.take(n), 'big')

    def done(self):
        return self.pos == len(self.data)

    def expect(self, data):
        if self.take(len(data)) != data:
            raise Invalid('unexpected tag')

    def varint(self):
        value = 0
        for i in range(5):
            b = self.byte()
            if i == 4 and b > 15:
                raise Invalid('varint overflow')
            value |= (b & 127) << (7 * i)
            if b < 128:
                if i and b == 0:
                    raise Invalid('non-minimal varint')
                return value
        raise Invalid('unterminated varint')


def varint(value):
    if not 0 <= value <= MAX_U32:
        raise Invalid('integer out of range')
    out = bytearray()
    while value >= 128:
        out.append((value & 127) | 128)
        value >>= 7
    out.append(value)
    return out


def check_text(text):
    try:
        bytes(text).decode('utf-8', 'strict')
    except UnicodeDecodeError as exc:
        raise Invalid('invalid UTF-8') from exc


def read_record(r):
    ident = r.be(4)
    length = r.be(4)
    text = r.take(length)
    check_text(text)
    numbers = [r.be(4) for _ in range(3)]
    return ident, text, numbers


def raw_record(ident, text, numbers):
    return (struct.pack('>II', ident, len(text)) + bytes(text)
            + struct.pack('>III', *numbers))


def mp_uint(x):
    if x < 128:
        return bytes((x,))
    if x < 256:
        return b'\xcc' + x.to_bytes(1, 'big')
    if x < 65536:
        return b'\xcd' + x.to_bytes(2, 'big')
    return b'\xce' + x.to_bytes(4, 'big')


def mp_text_header(n):
    if n < 32:
        return bytes((0xa0 | n,))
    if n < 256:
        return b'\xd9' + n.to_bytes(1, 'big')
    if n < 65536:
        return b'\xda' + n.to_bytes(2, 'big')
    return b'\xdb' + n.to_bytes(4, 'big')


def cb_head(major, value):
    if value < 24:
        return bytes((major * 32 + value,))
    if value < 256:
        return bytes((major * 32 + 24, value))
    if value < 65536:
        return bytes((major * 32 + 25,)) + value.to_bytes(2, 'big')
    return bytes((major * 32 + 26,)) + value.to_bytes(4, 'big')


def encode(fmt, source):
    r = Reader(source)
    out = bytearray()
    while not r.done():
        ident, text, numbers = read_record(r)
        if fmt == 'protobuf':
            packed = b''.join(varint(n) for n in numbers)
            body = b'\x08' + varint(ident) + b'\x12' + varint(len(text)) + text.tobytes() + b'\x1a' + varint(len(packed)) + packed
            out.extend(varint(len(body)))
            out.extend(body)
        elif fmt == 'msgpack':
            out.extend(b'\x83\xa2id')
            out.extend(mp_uint(ident))
            out.extend(b'\xa4text')
            out.extend(mp_text_header(len(text)))
            out.extend(text)
            out.extend(b'\xa6values\x93')
            for n in numbers:
                out.extend(mp_uint(n))
        elif fmt == 'cbor':
            out.extend(b'\xa3\x62id')
            out.extend(cb_head(0, ident))
            out.extend(b'\x64text')
            out.extend(cb_head(3, len(text)))
            out.extend(text)
            out.extend(b'\x66values\x83')
            for n in numbers:
                out.extend(cb_head(0, n))
        elif fmt == 'websocket':
            payload = raw_record(ident, text, numbers)
            n = len(payload)
            out.append(0x82)
            if n < 126:
                out.append(0x80 | n)
            elif n <= 0xffff:
                out.extend(b'\xfe' + n.to_bytes(2, 'big'))
            else:
                out.extend(b'\xff' + n.to_bytes(8, 'big'))
            out.extend(MASK)
            out.extend(b ^ MASK[i & 3] for i, b in enumerate(payload))
        else:
            raise ValueError(fmt)
    return bytes(out)


def read_mp_uint(r):
    b = r.byte()
    if b < 128:
        return b
    widths = {0xcc: (1, 128), 0xcd: (2, 256), 0xce: (4, 65536)}
    if b not in widths:
        raise Invalid('invalid MessagePack integer')
    width, minimum = widths[b]
    result = r.be(width)
    if result < minimum:
        raise Invalid('non-minimal MessagePack integer')
    return result


def read_mp_text(r):
    tag = r.byte()
    if 0xa0 <= tag <= 0xbf:
        n = tag & 31
    elif tag in (0xd9, 0xda, 0xdb):
        width, minimum = {0xd9: (1, 32), 0xda: (2, 256), 0xdb: (4, 65536)}[tag]
        n = r.be(width)
        if n < minimum:
            raise Invalid('non-minimal MessagePack text')
    else:
        raise Invalid('invalid MessagePack text')
    text = r.take(n)
    check_text(text)
    return text


def read_cb_head(r, major):
    b = r.byte()
    if b >> 5 != major:
        raise Invalid('invalid CBOR major type')
    additional = b & 31
    if additional < 24:
        return additional
    widths = {24: (1, 24), 25: (2, 256), 26: (4, 65536)}
    if additional not in widths:
        raise Invalid('unsupported CBOR length')
    width, minimum = widths[additional]
    result = r.be(width)
    if result < minimum:
        raise Invalid('non-minimal CBOR argument')
    return result


def decode(fmt, wire):
    r = Reader(wire)
    out = bytearray()
    while not r.done():
        if fmt == 'protobuf':
            body = Reader(r.take(r.varint()))
            body.expect(b'\x08')
            ident = body.varint()
            body.expect(b'\x12')
            text = body.take(body.varint())
            check_text(text)
            body.expect(b'\x1a')
            packed = Reader(body.take(body.varint()))
            numbers = [packed.varint() for _ in range(3)]
            if not body.done() or not packed.done():
                raise Invalid('trailing protobuf fields')
        elif fmt == 'msgpack':
            r.expect(b'\x83\xa2id')
            ident = read_mp_uint(r)
            r.expect(b'\xa4text')
            text = read_mp_text(r)
            r.expect(b'\xa6values\x93')
            numbers = [read_mp_uint(r) for _ in range(3)]
        elif fmt == 'cbor':
            r.expect(b'\xa3\x62id')
            ident = read_cb_head(r, 0)
            r.expect(b'\x64text')
            text = r.take(read_cb_head(r, 3))
            check_text(text)
            r.expect(b'\x66values\x83')
            numbers = [read_cb_head(r, 0) for _ in range(3)]
        elif fmt == 'websocket':
            r.expect(b'\x82')
            tag = r.byte()
            if not tag & 0x80:
                raise Invalid('unmasked client frame')
            n = tag & 127
            if n == 126:
                n = r.be(2)
                if n < 126:
                    raise Invalid('non-minimal WebSocket length')
            elif n == 127:
                n = r.be(8)
                if n < 65536 or n >= 1 << 63:
                    raise Invalid('invalid WebSocket length')
            mask = r.take(4)
            data = r.take(n)
            body = Reader(bytes(b ^ mask[i & 3] for i, b in enumerate(data)))
            ident, text, numbers = read_record(body)
            if not body.done():
                raise Invalid('extra WebSocket payload')
        else:
            raise ValueError(fmt)
        out.extend(raw_record(ident, text, numbers))
    return bytes(out)
