"""Thompson NFA simulation, lazily built DFA, and source lexer (README.md).

usage: python3 -IB bench.py OP PROGRAM INPUT, where OP is nfa, dfa or lex (lex ignores PROGRAM).
"""
import sys
import time

OP_MATCH, OP_RANGE, OP_SPLIT, OP_JMP = 0, 1, 2, 3
DFA_LIMIT = 10000
TABLE_SIZE = 2 * DFA_LIMIT
MASK32 = 0xFFFFFFFF


class Nfa:
    def __init__(self, p):
        self.ok = False
        if len(p) < 8 or p[:4] != b'ZRX1':
            return
        n = p[4] | p[5] << 8
        start = p[6] | p[7] << 8
        if not n or start >= n or len(p) != 8 + n * 8:
            return
        self.n = n
        self.start = start
        self.op = bytearray(n)
        self.lo = bytearray(n)
        self.hi = bytearray(n)
        self.x = [0] * n
        self.y = [0] * n
        self.mark = [0] * n  # visited marks of the current closure
        self.gen = 0
        self.stack = [0] * n
        for i in range(n):
            q = 8 + i * 8
            self.op[i] = p[q]
            self.lo[i] = p[q + 1]
            self.hi[i] = p[q + 2]
            self.x[i] = p[q + 4] | p[q + 5] << 8
            self.y[i] = p[q + 6] | p[q + 7] << 8
            if self.op[i] > OP_JMP or self.x[i] >= n or self.y[i] >= n:
                return
        self.ok = True

    def next_gen(self):
        self.gen += 1
        if self.gen > MASK32:
            self.mark = [0] * self.n
            self.gen = 1

    def add(self, s, lst, length):
        """Add the closure of s to lst (RANGE and MATCH states only); returns the new length."""
        # Marking on push keeps every state on the stack at most once.
        mark, stack, op, x, y, gen = self.mark, self.stack, self.op, self.x, self.y, self.gen
        if mark[s] == gen:
            return length
        mark[s] = gen
        stack[0] = s
        top = 1
        while top:
            top -= 1
            s = stack[top]
            o = op[s]
            if o == OP_SPLIT:
                a = x[s]
                if mark[a] != gen:
                    mark[a] = gen
                    stack[top] = a
                    top += 1
                b = y[s]
                if mark[b] != gen:
                    mark[b] = gen
                    stack[top] = b
                    top += 1
            elif o == OP_JMP:
                a = x[s]
                if mark[a] != gen:
                    mark[a] = gen
                    stack[top] = a
                    top += 1
            else:
                lst[length] = s
                length += 1
        return length


def rx_nfa(prog, data):
    m = Nfa(prog)
    if not m.ok:
        return None
    op, lo, hi, x, add, next_gen, start = m.op, m.lo, m.hi, m.x, m.add, m.next_gen, m.start
    cur, nxt = [0] * m.n, [0] * m.n
    n = len(data)
    lines = matched = linesum = steps = 0
    pos = 0
    while pos < n:
        lines += 1
        next_gen()
        length = add(start, cur, 0)
        accept = False
        for i in range(length):
            if op[cur[i]] == OP_MATCH:
                accept = True
        while pos < n and data[pos] != 10 and not accept:
            c = data[pos]
            pos += 1
            next_gen()
            next_len = 0
            for i in range(length):
                s = cur[i]
                if op[s] != OP_RANGE:
                    continue
                steps += 1
                if lo[s] <= c <= hi[s]:
                    next_len = add(x[s], nxt, next_len)
            next_len = add(start, nxt, next_len)
            for i in range(next_len):
                if op[nxt[i]] == OP_MATCH:
                    accept = True
            cur, nxt = nxt, cur
            length = next_len
        if accept:
            matched += 1
            linesum += lines
        nl = data.find(b'\n', pos) if pos < n else -1
        pos = nl + 1 if nl >= 0 else n
    return lines, matched, linesum, steps


class Dfa:
    def __init__(self, m):
        self.m = m
        self.trans = []          # states * 256, -1 = not built yet
        self.offset = [0]        # states + 1 offsets into members
        self.members = []
        self.accept = bytearray(DFA_LIMIT)
        self.table = [-1] * TABLE_SIZE  # open addressing, 2 * DFA_LIMIT slots
        self.count = 0

    def intern(self, lst, length):
        """Intern the sorted set; returns its state id or -1 at the limit."""
        s = sorted(lst[:length])
        h = 2166136261
        for v in s:
            h = ((h ^ v) * 16777619) & MASK32
        members, offset, table = self.members, self.offset, self.table
        slot = h % TABLE_SIZE
        while True:
            ident = table[slot]
            if ident < 0:
                if self.count == DFA_LIMIT:
                    return -1
                ident = self.count
                self.count += 1
                table[slot] = ident
                members.extend(s)
                offset.append(len(members))
                op = self.m.op
                acc = 0
                for v in s:
                    if op[v] == OP_MATCH:
                        acc = 1
                self.accept[ident] = acc
                self.trans.extend(NOT_BUILT)
                return ident
            a, b = offset[ident], offset[ident + 1]
            if b - a == length and members[a:b] == s:
                return ident
            slot = (slot + 1) % TABLE_SIZE


NOT_BUILT = [-1] * 256


def rx_dfa(prog, data):
    m = Nfa(prog)
    if not m.ok:
        return None
    op, lo, hi, x, add, next_gen, start = m.op, m.lo, m.hi, m.x, m.add, m.next_gen, m.start
    lst = [0] * m.n
    d = Dfa(m)
    trans, offset, members, accept, intern = d.trans, d.offset, d.members, d.accept, d.intern
    next_gen()
    initial = intern(lst, add(start, lst, 0))
    n = len(data)
    lines = matched = linesum = 0
    pos = 0
    while pos < n:
        lines += 1
        s = initial
        while pos < n and data[pos] != 10 and not accept[s]:
            c = data[pos]
            pos += 1
            t = trans[s * 256 + c]
            if t < 0:
                next_gen()
                length = 0
                for i in range(offset[s], offset[s + 1]):
                    q = members[i]
                    if op[q] == OP_RANGE and lo[q] <= c <= hi[q]:
                        length = add(x[q], lst, length)
                length = add(start, lst, length)
                t = intern(lst, length)
                if t < 0:
                    return None
                trans[s * 256 + c] = t
            s = t
        if accept[s]:
            matched += 1
            linesum += lines
        nl = data.find(b'\n', pos) if pos < n else -1
        pos = nl + 1 if nl >= 0 else n
    return lines, matched, linesum, d.count


# --- Lexer ---------------------------------------------------------------

K_IDENT, K_KEYWORD, K_INT, K_FLOAT, K_STRING, K_PUNCT, K_COMMENT = range(1, 8)
# Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
C_ALPHA, C_DIGIT, C_SPACE, C_PUNCT = 1, 2, 4, 8
C_WORD = C_ALPHA | C_DIGIT


def classes():
    t = bytearray(256)
    for c in range(ord('A'), ord('Z') + 1):
        t[c] = t[c + 32] = C_ALPHA
    t[ord('_')] = C_ALPHA
    for c in range(ord('0'), ord('9') + 1):
        t[c] = C_DIGIT
    for c in b' \t\r\n':
        t[c] = C_SPACE
    for c in b'{}()[],;:.+-*/%<>=!&|^~?@#':
        t[c] = C_PUNCT
    return t


# Keywords packed little-endian into an integer (all are at most 6 bytes).
KEYWORDS = frozenset((28262, 7628140, 7632237, 26217, 1702063205, 435610544247, 7499622, 28265,
                      121437875889522, 127970521019507, 1819043171, 1702195828, 435728179558,
                      1819047278, 448345170285, 500186443369))
# Two-byte operators as first + 256 * second.
PUNCT2 = frozenset((15917, 15677, 15649, 15676, 15678, 9766, 31868, 11822, 15659, 15661, 15658,
                    15663, 14906, 15933))


def keyword(s, start, length):
    if length > 6:
        return False
    w = 0
    for i in range(start + length - 1, start - 1, -1):
        w = w * 256 + s[i]
    return w in KEYWORDS


def lex(data):
    """Returns ('ok', tokens, hash, c1..c7) or ('error', offset)."""
    t = classes()
    n = len(data)
    h = 2166136261
    tokens = 0
    counts = [0] * 8
    pos = 0
    while pos < n:
        c = data[pos]
        cls = t[c]
        start = pos
        if cls == C_SPACE:
            pos += 1
            continue
        if c == 47 and pos + 1 < n and data[pos + 1] == 47:
            while pos < n and data[pos] != 10:
                pos += 1
            kind = K_COMMENT
        elif cls == C_ALPHA:
            pos += 1
            while pos < n and t[data[pos]] & C_WORD:
                pos += 1
            kind = K_KEYWORD if keyword(data, start, pos - start) else K_IDENT
        elif cls == C_DIGIT:
            kind = K_INT
            while pos < n and t[data[pos]] == C_DIGIT:
                pos += 1
            if pos + 1 < n and data[pos] == 46 and t[data[pos + 1]] == C_DIGIT:
                pos += 2
                while pos < n and t[data[pos]] == C_DIGIT:
                    pos += 1
                kind = K_FLOAT
            if pos < n and data[pos] | 32 == 101:
                q = pos + 1
                if q < n and (data[q] == 43 or data[q] == 45):
                    q += 1
                if q < n and t[data[q]] == C_DIGIT:
                    pos = q
                    while pos < n and t[data[pos]] == C_DIGIT:
                        pos += 1
                    kind = K_FLOAT
            while pos < n and t[data[pos]] & C_WORD:
                pos += 1
        elif c == 34:
            pos += 1
            while True:
                if pos >= n or data[pos] == 10:
                    return ('error', start)
                d = data[pos]
                pos += 1
                if d == 34:
                    break
                if d == 92:
                    if pos >= n or data[pos] == 10:
                        return ('error', start)
                    pos += 1
            kind = K_STRING
        else:
            if pos + 1 < n and c + 256 * data[pos + 1] in PUNCT2:
                pos += 2
            elif cls == C_PUNCT:
                pos += 1
            else:
                return ('error', start)
            kind = K_PUNCT
        tokens += 1
        counts[kind] += 1
        h = ((h ^ kind) * 16777619) & MASK32
        h = ((h ^ start) * 16777619) & MASK32
        h = ((h ^ (pos - start)) * 16777619) & MASK32
    return ('ok', tokens, h, *counts[1:])


def main():
    if len(sys.argv) != 4:
        sys.exit(2)
    op = {'nfa': 0, 'dfa': 1, 'lex': 2}.get(sys.argv[1], -1)
    if op < 0:
        sys.exit(2)
    try:
        prog = None
        if op != 2:
            with open(sys.argv[2], 'rb') as f:
                prog = f.read()
        with open(sys.argv[3], 'rb') as f:
            data = f.read()
    except OSError:
        sys.exit(2)
    start = time.perf_counter_ns()
    out = rx_nfa(prog, data) if op == 0 else rx_dfa(prog, data) if op == 1 else lex(data)
    elapsed = time.perf_counter_ns() - start
    if out is None:
        sys.stderr.write('invalid program or DFA state limit\n')
        sys.exit(1)
    sys.stdout.write(' '.join(str(v) for v in out) + f' {elapsed}\n')


if __name__ == '__main__':
    main()
