"""Generate exact-size corpora and expected outputs by construction."""
from collections import Counter
import random

SEED = 0x89EB7D
SIZES = (64 * 1024, 4 * 1024**2, 64 * 1024**2)
LIMIT = 8192
SPACES = [chr(c).encode() for c in (
    *range(9, 14), 32, 0x85, 0xA0, 0x1680, *range(0x2000, 0x200B),
    0x2028, 0x2029, 0x202F, 0x205F, 0x3000
)]


def words(size):
    rng = random.Random(SEED)
    stems = ['café', 'κόσμος', 'мир', '漢字', '🌍', 'e\u0301', '\ufeffBOM',
             'nul\0byte', 'not\x1cspace', '\ue000', '\U0010ffff']
    vocab = [f'{stem}-{i}'.encode() for i in range(41) for stem in stems]
    records = [(word, word + space) for word, space in zip(vocab, SPACES * 20)]
    records += [(rng.choice(vocab), b'') for _ in range(1024)]
    records = [(word, line or word + rng.choice(SPACES)) for word, line in records]
    # The first UTF-8 scalar straddles the example's 4096-byte read boundary.
    prefix_word = '🌍'.encode()
    prefix = b'\n' * 4095 + prefix_word + b'\n\n'
    block = b''.join(line for _, line in records)
    repeats, _ = divmod(size - len(prefix), len(block))
    data = bytearray(prefix)
    data.extend(block * repeats)
    counts = Counter({prefix_word: 1})
    for word, _ in records:
        counts[word] += repeats
    for word, line in records:
        if len(data) + len(line) > size:
            break
        data.extend(line)
        counts[word] += 1
    data.extend(b' ' * (size - len(data)))
    output = b''.join(word + b'\t%d\n' % counts[word] for word in sorted(counts) if counts[word])
    return bytes(data), output


def frame(request):
    return len(request).to_bytes(2, 'little') + request


def http(size):
    rng = random.Random(SEED)
    data, output = bytearray(), bytearray()
    while len(data) < size:
        remaining = size - len(data)
        target = b'/path/%08x?q=%04x' % (rng.getrandbits(32), rng.getrandbits(16))
        method = rng.choice((b'GET', b'POST', b'M-SEARCH'))
        start = method + b' ' + target + b' HTTP/1.1\r\nhOsT:\t example.test \r\nX-Trace: '
        width = rng.randrange(128, 4097)
        if remaining - width < 128:
            width = remaining
        request = start + b'x' * (width - len(start) - 6) + b'\r\n\r\n'
        data.extend(frame(request))
        output.extend((b'G' if method == b'GET' else b'O') + b'\t' + target + b'\n')
    assert len(data) == size
    return bytes(data), bytes(output)


def vectors():
    # A nonempty valid prefix ensures a rejection leaks no partial counts.
    bad_utf8 = {
        'continuation': b'\x80', 'two-byte-overlong': b'\xc0\xaf',
        'three-byte-overlong': b'\xe0\x80\xaf', 'surrogate': b'\xed\xa0\x80',
        'too-high': b'\xf4\x90\x80\x80', 'lead-byte': b'\xff',
        'truncated': b'\xf0\x9f\x8c', 'continuation-ascii': b'\xc3A',
    }
    for name, value in bad_utf8.items():
        yield 'words', name, b'hello \n' + value, b'', 3
    yield 'words', 'empty', b'', b'', 0
    yield 'words', 'eof-token-and-bom', b'\xef\xbb\xbfword\0', b'\xef\xbb\xbfword\0\t1\n', 0
    base = b'GET / HTTP/1.1\r\nHost: x\r\n'
    pad = base + b'X: '
    cases = [
        (base + b'\r\n', b'G\t/\n'),
        (b'M-SEARCH /x HTTP/1.0\r\nX-!_Num:\t\r\n\r\n', b'O\t/x\n'),
        (b'get / HTTP/1.1\r\nhOsT:\t example \r\n\r\n', b'O\t/\n'),
        (pad + b'x' * (LIMIT - len(pad) - 4) + b'\r\n\r\n', b'G\t/\n'),
        (pad + b'x' * (LIMIT - len(pad) - 3) + b'\r\n\r\n', b'L\n'),
        (pad + b'x' * (LIMIT - len(pad)), b'I\n'),
        (base + b'Host: y\r\n\r\n', b'I\n'),
        (base + b'CoNtEnT-LeNgTh: 0\r\n\r\n', b'I\n'),
        (base + b'Transfer-Encoding: chunked\r\n\r\n', b'I\n'),
        (base + b'\r\nx', b'I\n'), (base + b'\n', b'I\n'), (base, b'I\n'),
        (base + b' Fold: x\r\n\r\n', b'I\n'),
        (base + b'X : x\r\n\r\n', b'I\n'),
        (base + b'X: \xff\r\n\r\n', b'I\n'),
        (base + b'X: x\x00\r\n\r\n', b'I\n'),
        (b'GET / HTTP/1.1\r\nHost: \t\r\n\r\n', b'I\n'),
        (b'GET / HTTP/1.1\r\n\r\n', b'I\n'),
        (b'GET  / HTTP/1.1\r\nHost: x\r\n\r\n', b'I\n'),
        (b'GET x HTTP/1.1\r\nHost: x\r\n\r\n', b'I\n'),
        (b'GET / HTTP/2.0\r\nHost: x\r\n\r\n', b'I\n'),
        (b'', b'I\n'),
    ]
    yield 'http', 'grammar-and-limit', b''.join(frame(x) for x, _ in cases), b''.join(y for _, y in cases), 0
    yield 'http', 'truncated-frame-length', b'\x01', b'', 3
    yield 'http', 'truncated-frame-payload', frame(base)[:-1], b'', 3
