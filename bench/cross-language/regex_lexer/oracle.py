"""Independent oracle, fixture generators and the regex-to-NFA compiler.

The measured ports never import this module. They read the compiled program
file, the fixture file, and print their results; the runner compares those
results with the values computed here.
"""
import hashlib
import re
import struct

MATCH, RANGE, SPLIT, JMP = 0, 1, 2, 3
DFA_STATE_LIMIT = 10000
KEYWORDS = (b'fn', b'let', b'mut', b'if', b'else', b'while', b'for', b'in', b'return', b'struct',
            b'cell', b'true', b'false', b'null', b'match', b'inout')
IDENT, KEYWORD, INT, FLOAT, STRING, PUNCT, COMMENT = range(1, 8)
FNV_OFFSET, FNV_PRIME = 2166136261, 16777619

# Patterns use only syntax that POSIX ERE, ECMAScript, RE2, java.util.regex and
# Python re all read the same way: literals, '.', bracket classes, groups,
# alternation, * + ? and bounded repetition, and backslash before a metacharacter.
PATTERNS = {
    'literal': (b'timeout', 'log'),
    'alternation': (b'(GET|POST|DELETE) /api/v[0-9]+/(users|orders|items)/[0-9]+ ', 'log'),
    'email': (rb'[a-z0-9._]+@[a-z0-9]+\.(com|org|net)', 'log'),
    'uuid': (b'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'log'),
    'optional-24': (b'(a?){24}a{24}', 'pathological'),
    'nested-plus': (b'(a+)+b', 'pathological'),
}


# --- Regex compiler (Thompson construction) ---------------------------------

class _Parser:
    def __init__(self, pattern):
        self.p, self.i = pattern, 0

    def peek(self):
        return self.p[self.i] if self.i < len(self.p) else None

    def take(self):
        c = self.peek()
        if c is None:
            raise ValueError('unexpected end of pattern')
        self.i += 1
        return c

    def parse(self):
        node = self.alternation()
        if self.i != len(self.p):
            raise ValueError(f'unexpected {chr(self.p[self.i])!r} at {self.i}')
        return node

    def alternation(self):
        items = [self.concat()]
        while self.peek() == ord('|'):
            self.i += 1
            items.append(self.concat())
        return items[0] if len(items) == 1 else ('alt', items)

    def concat(self):
        items = []
        while self.peek() is not None and self.peek() not in b'|)':
            items.append(self.repeat())
        return ('cat', items)

    def number(self):
        start = self.i
        while self.peek() is not None and 48 <= self.peek() <= 57:
            self.i += 1
        if start == self.i:
            raise ValueError(f'expected a number at {start}')
        return int(self.p[start:self.i])

    def repeat(self):
        node = self.atom()
        while self.peek() is not None and self.peek() in b'*+?{':
            c = self.take()
            if c == ord('*'): node = ('rep', node, 0, None)
            elif c == ord('+'): node = ('rep', node, 1, None)
            elif c == ord('?'): node = ('rep', node, 0, 1)
            else:
                low = self.number()
                high = low
                if self.peek() == ord(','):
                    self.i += 1
                    high = None if self.peek() == ord('}') else self.number()
                if self.take() != ord('}') or (high is not None and high < low) or low > 1000:
                    raise ValueError('bad repetition')
                node = ('rep', node, low, high)
        return node

    def atom(self):
        c = self.take()
        if c == ord('('):
            node = self.alternation()
            if self.take() != ord(')'):
                raise ValueError('missing )')
            return node
        if c == ord('.'):
            return ('set', [(0, 9), (11, 255)])
        if c == ord('['):
            return self.bracket()
        if c == ord('\\'):
            c = self.take()
            if c not in b'\\.^$|()[]{}*+?-/':
                raise ValueError('unsupported escape')
            return ('set', [(c, c)])
        if c in b'*+?{)]^$':
            raise ValueError(f'unexpected {chr(c)!r}')
        return ('set', [(c, c)])

    def bracket(self):
        negate = self.peek() == ord('^')
        if negate:
            self.i += 1
        ranges, first = [], True
        while first or self.peek() != ord(']'):
            first = False
            low = self.take()
            if low == ord('\\'):
                raise ValueError('escapes inside brackets are not portable')
            high = low
            if self.peek() == ord('-') and self.i + 1 < len(self.p) and self.p[self.i + 1] != ord(']'):
                self.i += 1
                high = self.take()
                if high < low:
                    raise ValueError('bad range')
            ranges.append((low, high))
        self.i += 1
        ranges = _normalize(ranges)
        if negate:
            out, at = [], 0
            for low, high in ranges:
                if at < low: out.append((at, low - 1))
                at = high + 1
            if at <= 255: out.append((at, 255))
            ranges = _normalize(out)
        if not ranges:
            raise ValueError('empty class')
        return ('set', ranges)


def _normalize(ranges):
    out = []
    for low, high in sorted(ranges):
        if out and low <= out[-1][1] + 1:
            out[-1] = (out[-1][0], max(out[-1][1], high))
        else:
            out.append((low, high))
    return out


def compile_regex(pattern):
    """Thompson NFA as a list of (op, lo, hi, x, y) and a start index."""
    prog = []

    def emit(op, lo=0, hi=0, x=0, y=0):
        prog.append([op, lo, hi, x, y])
        return len(prog) - 1

    def patch(holes, target):
        for at, field in holes:
            prog[at][field] = target

    # A fragment is (entry, holes); a hole is (instruction, field 3=x or 4=y).
    def empty():
        at = emit(JMP)
        return at, [(at, 3)]

    def seq(frags):
        if not frags:
            return empty()
        entry, holes = frags[0]()
        for make in frags[1:]:
            e, h = make()
            patch(holes, e)
            holes = h
        return entry, holes

    def star(child):
        split = emit(SPLIT)
        e, h = gen(child)
        prog[split][3] = e
        patch(h, split)
        return split, [(split, 4)]

    def plus(child):
        e, h = gen(child)
        split = emit(SPLIT, x=e)
        patch(h, split)
        return e, [(split, 4)]

    def optional(child, more):
        # child followed by `more` optional copies, or nothing: (x(x(x)?)?)?
        e, h = gen(child)
        split = emit(SPLIT, x=e)
        holes = [(split, 4)]
        if more:
            e2, h2 = optional(child, more - 1)
            patch(h, e2)
            holes += h2
        else:
            holes += h
        return split, holes

    def gen(node):
        kind = node[0]
        if kind == 'set':
            entries = [emit(RANGE, low, high) for low, high in node[1]]
            entry = entries[-1]
            for at in reversed(entries[:-1]):
                entry = emit(SPLIT, x=at, y=entry)
            return entry, [(at, 3) for at in entries]
        if kind == 'cat':
            return seq([lambda item=item: gen(item) for item in node[1]])
        if kind == 'alt':
            frags = [gen(item) for item in node[1]]
            entry, holes = frags[-1]
            for e, h in reversed(frags[:-1]):
                entry = emit(SPLIT, x=e, y=entry)
                holes = h + holes
            return entry, holes
        _, child, low, high = node
        parts = [lambda: gen(child)] * low
        if high is None:
            if low == 0:
                parts = [lambda: star(child)]
            else:
                parts[-1] = lambda: plus(child)
        elif high > low:
            parts.append(lambda: optional(child, high - low - 1))
        return seq(parts)

    entry, holes = gen(_Parser(pattern).parse())
    done = emit(MATCH)
    patch(holes, done)
    if len(prog) > 65535:
        raise ValueError('program too large')
    return [tuple(x) for x in prog], entry


def encode_program(prog, start):
    out = bytearray(b'ZRX1') + struct.pack('<HH', len(prog), start)
    for op, lo, hi, x, y in prog:
        out += struct.pack('<BBBBHH', op, lo, hi, 0, x, y)
    return bytes(out)


def program(pattern):
    return encode_program(*compile_regex(pattern))


# --- Regex oracle: set-based simulation with memoized transitions -----------

class Automaton:
    def __init__(self, prog, start):
        self.prog, self.start = prog, start
        self.cache, self.trans = {}, {}
        self.initial = self.closure({start})

    def closure(self, seeds):
        seen, stack = set(), list(seeds)
        while stack:
            s = stack.pop()
            if s in seen: continue
            seen.add(s)
            op, _, _, x, y = self.prog[s]
            if op == SPLIT: stack += (x, y)
            elif op == JMP: stack.append(x)
        key = frozenset(s for s in seen if self.prog[s][0] in (MATCH, RANGE))
        if key not in self.cache:
            if len(self.cache) >= DFA_STATE_LIMIT:
                raise ValueError('DFA state limit exceeded')
            ranges = sum(1 for s in key if self.prog[s][0] == RANGE)
            self.cache[key] = (any(self.prog[s][0] == MATCH for s in key), ranges)
        return key

    def step(self, key, c):
        found = self.trans.get((key, c))
        if found is None:
            moved = {self.prog[s][3] for s in key if self.prog[s][0] == RANGE and self.prog[s][1] <= c <= self.prog[s][2]}
            moved.add(self.start)
            found = self.trans[(key, c)] = self.closure(moved)
        return found


def regex_expected(pattern, data):
    """(lines, matched, linesum, nfa_steps, dfa_states) for line-wise unanchored search."""
    auto = Automaton(*compile_regex(pattern))
    lines = matched = linesum = steps = 0
    for line in _lines(data):
        lines += 1
        state = auto.initial
        accepted, ranges = auto.cache[state]
        for c in line:
            if accepted: break
            steps += ranges
            state = auto.step(state, c)
            accepted, ranges = auto.cache[state]
        if accepted:
            matched += 1
            linesum += lines
    return lines, matched, linesum, steps, len(auto.cache)


def _lines(data):
    parts = data.split(b'\n')
    if parts and parts[-1] == b'':
        parts.pop()
    return parts


def regex_reference(pattern, data):
    """Python re as a check on the compiler and the simulation (non-pathological input)."""
    rx = re.compile(pattern)
    lines = matched = linesum = 0
    for line in _lines(data):
        lines += 1
        if rx.search(line):
            matched += 1
            linesum += lines
    return lines, matched, linesum


def range_states(pattern):
    return sum(1 for ins in compile_regex(pattern)[0] if ins[0] == RANGE)


# --- Lexer oracle: one master regular expression ----------------------------

_TOKEN = re.compile(rb'''
    (?P<ws>[ \t\r\n]+)
  | (?P<comment>//[^\n]*)
  | (?P<ident>[A-Za-z_][A-Za-z0-9_]*)
  | (?P<number>[0-9]+(?P<frac>\.[0-9]+)?(?P<exp>[eE][+-]?[0-9]+)?[A-Za-z0-9_]*)
  | (?P<string>"(?:[^"\\\n]|\\[^\n])*")
  | (?P<punct>->|==|!=|<=|>=|&&|\|\||\.\.|\+=|-=|\*=|/=|::|=>|[{}()\[\],;:.+\-*/%<>=!&|^~?@\#])
''', re.X)
_KEYWORDS = frozenset(KEYWORDS)


def lex_expected(data):
    """('ok', tokens, hash, counts[1..7]) or ('error', offset)."""
    pos, n, h, tokens = 0, len(data), FNV_OFFSET, 0
    counts = [0] * 8
    match = _TOKEN.match
    while pos < n:
        m = match(data, pos)
        if m is None:
            return ('error', pos)
        group = m.lastgroup
        end = m.end()
        if group == 'number':
            # A suffix that starts with a digit cannot occur: [0-9]+ is greedy.
            kind = FLOAT if m.group('frac') or m.group('exp') else INT
        elif group == 'ident':
            kind = KEYWORD if m.group(group) in _KEYWORDS else IDENT
        elif group == 'ws':
            pos = end
            continue
        else:
            kind = {'comment': COMMENT, 'string': STRING, 'punct': PUNCT}[group]
        tokens += 1
        counts[kind] += 1
        h = ((h ^ kind) * FNV_PRIME) & 0xFFFFFFFF
        h = ((h ^ pos) * FNV_PRIME) & 0xFFFFFFFF
        h = ((h ^ (end - pos)) * FNV_PRIME) & 0xFFFFFFFF
        pos = end
    return ('ok', tokens, h, counts[1:])


# --- Deterministic fixtures -------------------------------------------------

class _Lcg:
    def __init__(self, seed):
        self.state = seed

    def next(self, bound):
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
        return (self.state >> 33) % bound

    def pick(self, items):
        return items[self.next(len(items))]


_WORDS = [b'alpha', b'beta', b'gamma', b'delta', b'cache', b'shard', b'replica', b'queue', b'worker',
          b'session', b'token', b'upstream', b'latency', b'retry', b'commit', b'buffer']


def log_fixture(size):
    """ASCII request log lines; the last line may be cut to make the size exact."""
    rng = _Lcg(0x5EED)
    out = bytearray()
    hexd = b'0123456789abcdef'
    while len(out) < size:
        kind = rng.next(10)
        line = bytearray(b'2026-12-%02d %02d:%02d:%02d ' % (1 + rng.next(28), rng.next(24), rng.next(60), rng.next(60)))
        if kind < 4:
            method = rng.pick([b'GET', b'POST', b'DELETE', b'PATCH', b'PUT'])
            area = rng.pick([b'users', b'orders', b'items', b'carts'])
            line += b'%s /api/v%d/%s/%d HTTP/1.1 %d' % (method, rng.next(4), area, rng.next(100000),
                                                        rng.pick([200, 201, 404, 500]))
        elif kind < 6:
            user = b'.'.join(rng.pick(_WORDS) for _ in range(1 + rng.next(2)))
            line += b'mail from=%s%d@%s.%s size=%d' % (user, rng.next(100), rng.pick(_WORDS),
                                                       rng.pick([b'com', b'org', b'net', b'io', b'dev']), rng.next(9000))
        elif kind < 8:
            groups = [bytes(hexd[rng.next(16)] for _ in range(n)) for n in (8, 4, 4, 4, 12)]
            if rng.next(4) == 0:
                groups[rng.next(5)] = groups[0][:3]
            line += b'request id=%s %s' % (b'-'.join(groups), rng.pick(_WORDS))
        else:
            line += b'worker %s %s after %dms' % (rng.pick(_WORDS), rng.pick([b'timeout', b'tick', b'done', b'retry']),
                                                  rng.next(5000))
        while rng.next(3) == 0:
            line += b' ' + rng.pick(_WORDS)
        out += line + b'\n'
    return bytes(out[:size])


PATHOLOGICAL_BLOCK = (b'a' * 23 + b'\n') * 15 + b'a' * 24 + b'\n'


def pathological_fixture(size):
    """Whole identical 385-byte blocks (at most `size` bytes) of sixteen lines:
    fifteen of 23 'a's, which neither pattern matches, and one of 24."""
    return PATHOLOGICAL_BLOCK * (size // len(PATHOLOGICAL_BLOCK))


_TEXT = ['hello', 'naïve café', 'Ελληνικά', 'кириллица', 'العربية', '漢字かな', 'emoji 🚀✨', 'e\u0301']


def source_fixture(size):
    """Zorn-like declarations and JSON-like records, padded with spaces to the exact size."""
    rng = _Lcg(0x1E7)
    out = bytearray()
    names = [b'state', b'count', b'cursor', b'node', b'arena', b'limit', b'value', b'scale', b'index', b'total']

    def string():
        parts = []
        for _ in range(1 + rng.next(3)):
            parts.append(rng.pick(_TEXT).encode())
            if rng.next(4) == 0:
                parts.append(rng.pick([b'\\n', b'\\"', b'\\\\', b'\\t', b'\\u00e9']))
        return b'"' + b' '.join(parts) + b'"'

    def number():
        k = rng.next(6)
        if k == 0: return b'%d.%de%s%d' % (rng.next(1000), rng.next(1000), rng.pick([b'', b'-', b'+']), rng.next(40))
        if k == 1: return b'%d.%d' % (rng.next(100000), rng.next(1000))
        if k == 2: return b'%du%d' % (rng.next(65536), rng.pick([8, 16, 32, 64]))
        return b'%d' % rng.next(1 << 31)

    while len(out) < size:
        if rng.next(2):
            name = rng.pick(names)
            body = bytearray(b'// %s: %s\n' % (name, rng.pick(_TEXT).encode()))
            body += b'fn %s_%d(inout s: State, n: u32) -> u64 {\n' % (name, rng.next(1000))
            for _ in range(2 + rng.next(6)):
                a, b = rng.pick(names), rng.pick(names)
                stmt = rng.next(6)
                if stmt == 0: body += b'    let mut %s = %s;\n' % (a, number())
                elif stmt == 1: body += b'    if s.%s >= %s && %s != 0 { s.%s += 1; }\n' % (a, number(), b, b)
                elif stmt == 2: body += b'    for i in 0..%s { s.%s[i] = %s * i; }\n' % (number(), a, b)
                elif stmt == 3: body += b'    while %s <= n || !s.ok { %s -= 1; } // %s\n' % (a, a, rng.pick(_TEXT).encode())
                elif stmt == 4: body += b'    s.label = %s;\n' % string()
                else: body += b'    return cast<u64>(%s) %% %s;\n' % (a, number())
            body += b'}\n'
        else:
            fields = []
            for _ in range(2 + rng.next(5)):
                value = rng.pick([string, number, lambda: rng.pick([b'true', b'false', b'null']),
                                  lambda: b'[%s, %s]' % (number(), number())])()
                fields.append(b'"%s": %s' % (rng.pick(names), value))
            body = b'{' + b', '.join(fields) + b'},\n'
        out += body
    cut = out.rfind(b'\n', 0, size) + 1
    return bytes(out[:cut]) + b' ' * (size - cut)


def sha(data):
    return hashlib.sha256(data).hexdigest()
