from collections import Counter
import re
import sys
import time

SPACE = re.compile('[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+')
TOKEN = rb"[!#$%&'*+.\x60^_|~0-9A-Za-z-]+"
REQUEST = re.compile(rb'(' + TOKEN + rb') (/[!-~]*) HTTP/1\.([01])')
HEADER = re.compile(rb'(' + TOKEN + rb'):([\t -~]*)')


def words(data):
    counts = Counter(filter(None, SPACE.split(data.decode('utf-8', errors='strict'))))
    return b''.join(word.encode() + b'\t%d\n' % counts[word] for word in sorted(counts))


def request(data):
    lines = data.split(b'\r\n')
    match = REQUEST.fullmatch(lines[0])
    if not match or lines[-2:] != [b'', b'']:
        return b'I\n'
    method, target, version = match.groups()
    host = False
    for line in lines[1:-2]:
        match = HEADER.fullmatch(line)
        if not match:
            return b'I\n'
        name, value = match.groups()
        name = name.lower()
        if name in (b'content-length', b'transfer-encoding'):
            return b'I\n'
        if name == b'host':
            if host or not value.strip(b' \t'):
                return b'I\n'
            host = True
    if version == b'1' and not host:
        return b'I\n'
    return (b'G' if method == b'GET' else b'O') + b'\t' + target + b'\n'


def http(data):
    out = bytearray()
    at = 0
    while at < len(data):
        if len(data) - at < 2:
            raise ValueError('truncated frame length')
        width = data[at] | data[at + 1] << 8
        at += 2
        if width > len(data) - at:
            raise ValueError('truncated frame payload')
        out.extend(b'L\n' if width > 8192 else request(data[at:at + width]))
        at += width
    return out


if __name__ == '__main__':
    _, operation, path, iterations = sys.argv
    with open(path, 'rb') as source:
        data = source.read()
    process = {'words': words, 'http': http}[operation]
    for _ in range(int(iterations)):
        start = time.perf_counter_ns()
        try:
            output = process(data)
        except ValueError:
            sys.exit(3)
        elapsed = time.perf_counter_ns() - start
        sys.stdout.buffer.write(output)
        print(elapsed, file=sys.stderr)
