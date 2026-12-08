"""CPython implementation of the structured-document benchmark."""
import ctypes
import json
import os
import sys
import time


class Parser:
    def __init__(self, data, fmt):
        self.data, self.fmt, self.pos = data, fmt, 0

    def ws(self):
        while self.pos < len(self.data) and self.data[self.pos] in ' \t\r\n':
            self.pos += 1

    def eat(self, token):
        if not self.data.startswith(token, self.pos):
            raise ValueError(f"expected {token!r} at {self.pos}")
        self.pos += len(token)

    def text(self):
        xml = self.fmt == 2
        self.eat('<string>' if xml else '"')
        pieces = []
        while True:
            if self.pos >= len(self.data):
                raise ValueError('unterminated string')
            c = self.data[self.pos]
            self.pos += 1
            if xml and c == '<':
                self.pos -= 1
                self.eat('</string>')
                break
            if not xml and c == '"':
                break
            if xml and c == '&':
                for entity, decoded in (('amp;', '&'), ('lt;', '<'), ('gt;', '>'),
                                        ('quot;', '"'), ('apos;', "'")):
                    if self.data.startswith(entity, self.pos):
                        self.pos += len(entity)
                        c = decoded
                        break
                else:
                    raise ValueError('bad entity')
            elif not xml and c == '\\':
                if self.pos >= len(self.data):
                    raise ValueError('bad escape')
                e = self.data[self.pos]
                self.pos += 1
                escapes = {'n': '\n', 't': '\t', 'r': '\r', '"': '"', '\\': '\\'}
                if e not in escapes:
                    raise ValueError('bad escape')
                c = escapes[e]
            elif not (32 <= ord(c) < 127 or xml and c in '\t\r\n'):
                raise ValueError('invalid character')
            pieces.append(c)
        return ''.join(pieces)

    def value(self):
        self.ws()
        if self.pos >= len(self.data):
            raise ValueError('missing value')
        xml, sexp = self.fmt == 2, self.fmt == 3
        opening = '<array>' if xml else '(' if sexp else '['
        closing = '</array>' if xml else ')' if sexp else ']'
        if not self.data.startswith(opening, self.pos):
            return self.text()
        self.eat(opening)
        result = []
        while True:
            before = self.pos
            self.ws()
            if self.data.startswith(closing, self.pos):
                self.eat(closing)
                return result
            if result and sexp and self.pos == before:
                raise ValueError('missing separator')
            if result and not (xml or sexp):
                self.eat(',')
            result.append(self.value())

    def parse(self):
        self.ws()
        if self.fmt == 0:
            self.eat('value')
            self.ws()
            self.eat('=')
        root = self.value()
        self.ws()
        if self.pos != len(self.data):
            raise ValueError('trailing input')
        return root


def parse(data, fmt):
    return Parser(data, fmt).parse()


def serialize(root, fmt):
    pieces = []
    if fmt == 0:
        pieces.append('value=')

    def value(node):
        if isinstance(node, str):
            if fmt == 2:
                encoded = node.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')
                pieces.extend(('<string>', encoded, '</string>'))
            else:
                encoded = (node.replace('\\', '\\\\').replace('"', '\\"')
                           .replace('\n', '\\n').replace('\t', '\\t').replace('\r', '\\r'))
                pieces.extend(('"', encoded, '"'))
        else:
            pieces.append('<array>' if fmt == 2 else '(' if fmt == 3 else '[')
            for i, child in enumerate(node):
                if i:
                    pieces.append('' if fmt == 2 else ' ' if fmt == 3 else ',')
                value(child)
            pieces.append('</array>' if fmt == 2 else ')' if fmt == 3 else ']')

    value(root)
    pieces.append('\n')
    return ''.join(pieces).encode('ascii')


def main():
    if len(sys.argv) != 5:
        raise ValueError('usage: structured.py INPUT FORMAT OUTPUT AST')
    path, fmt, output, ast = sys.argv[1:]
    fmt = int(fmt)
    if fmt not in range(4):
        raise ValueError('format')
    with open(path, 'rb') as f:
        # Preserve every byte so syntax and character checks run in parse().
        data = f.read().decode('latin-1')
    counter = None
    if os.environ.get('STRUCT_PROFILE') == '1':
        counter = ctypes.CDLL(os.environ['STRUCT_PY_COUNTER'])
        counter.text_alloc_install()
        counter.text_alloc_stop.argtypes = [ctypes.c_uint]
        counter.text_alloc_stop.restype = ctypes.c_uint64
        counter.text_alloc_read.argtypes = [ctypes.c_uint]
        counter.text_alloc_read.restype = ctypes.c_uint64

    def run(fn):
        if counter:
            counter.text_alloc_start()
        start = time.perf_counter_ns()
        result = fn()
        elapsed = time.perf_counter_ns() - start
        alloc = None
        if counter:
            alloc = {'raw': counter.text_alloc_stop(0), 'mem': counter.text_alloc_read(1),
                     'object': counter.text_alloc_read(2)}
        return result, elapsed, alloc

    tree, parse_ns, parse_allocations = run(lambda: parse(data, fmt))
    result, serialize_ns, serialize_allocations = run(lambda: serialize(tree, fmt))
    with open(output, 'wb') as f:
        f.write(result)
    with open(ast, 'wb') as f:
        f.write(serialize(tree, 3))
    print(json.dumps({'parse_ns': parse_ns, 'serialize_ns': serialize_ns,
                      'parse_allocations': parse_allocations, 'serialize_allocations': serialize_allocations}))


if __name__ == '__main__':
    main()
