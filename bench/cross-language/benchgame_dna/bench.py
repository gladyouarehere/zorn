"""CPython implementation: fresh objects, then scalar Bytes-like DNA buffers."""
import sys


class Node:
    __slots__ = ('left', 'right')

    def __init__(self, left, right):
        self.left = left
        self.right = right

    def check(self):
        return 1 if self.left is None else 1 + self.left.check() + self.right.check()


def make_tree(depth):
    return Node(None, None) if depth == 0 else Node(make_tree(depth - 1), make_tree(depth - 1))


def fasta(size, table):
    n = size // 10
    lengths = (2 * n, 3 * n, size - 5 * n)
    out = bytearray()
    seed = 42
    iub, homo = [], []
    total = 0.0
    for probability in (.27,.12,.12,.27,.02,.02,.02,.02,.02,.02,.02,.02,.02,.02,.02):
        total += probability
        iub.append(total)
    total = 0.0
    for probability in (.3029549426680,.1979883004921,.1975473066391,.3015094502008):
        total += probability
        homo.append(total)
    for record, (length, offset, header_len) in enumerate(zip(lengths, (543, 565, 590), (22, 25, 30))):
        out.extend(table[offset:offset + header_len])
        for i in range(length):
            if record == 0:
                base = table[i % 287]
            else:
                seed = (seed * 3877 + 29573) % 139968
                random = seed / 139968.0
                probabilities = iub if record == 1 else homo
                bases = b"acgtBDHKMNRSVWY" if record == 1 else b"acgt"
                index = 0
                while index < len(probabilities) - 1 and random >= probabilities[index]:
                    index += 1
                base = bases[index]
            out.append(base)
            if i % 60 == 59:
                out.append(10)
        if length % 60:
            out.append(10)
    return out


def reverse(data, table):
    out = bytearray()
    pos = 0
    while pos < len(data):
        if data[pos] != 62:
            raise ValueError('invalid FASTA')
        while pos < len(data):
            c = data[pos]
            pos += 1
            out.append(c)
            if c == 10:
                break
        start = pos
        while pos < len(data) and data[pos] != 62:
            pos += 1
        cursor, line = pos, 0
        while cursor > start:
            cursor -= 1
            c = data[cursor]
            if c != 10 and c != 13:
                other = table[287 + c]
                if not other:
                    raise ValueError('invalid base')
                out.append(other)
                line += 1
                if line == 60:
                    out.append(10)
                    line = 0
        if line:
            out.append(10)
    return out


def read(path):
    data = bytearray()
    with open(path, 'rb') as stream:
        while block := stream.read(65536):
            data.extend(block)
    return data


def main():
    if len(sys.argv) != 6:
        raise ValueError('usage: op size tables input')
    op, size = map(int, sys.argv[1:3])
    iterations = int(sys.argv[5])
    if iterations < 1:
        raise ValueError('invalid iterations')
    if op == 0:
        print(make_tree(size + 1).check())
        retained = make_tree(size)
        print(retained.check())
        for _ in range(iterations):
            print(make_tree(size).check())
        print(retained.check())
        return
    table = read(sys.argv[3])
    if len(table) != 620:
        raise ValueError('bad tables')
    if op == 1:
        result = fasta(size, table)
    elif op == 2:
        result = reverse(read(sys.argv[4]), table)
    else:
        raise ValueError('invalid operation')
    sys.stdout.buffer.write(result)


if __name__ == '__main__':
    main()
