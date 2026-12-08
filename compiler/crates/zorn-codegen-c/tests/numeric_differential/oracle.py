"""Emit a .zorn program with TYPE, or verify its steps with TYPE HOST BUNDLE TOOLCHAIN."""
import json
import operator
import random
import subprocess
import sys

TYPES = ('i8', 'u8', 'i16', 'u16', 'i32', 'u32', 'i64', 'u64', 'usize')
SEED = 0xA148
ARITH = {'a + b': operator.add, 'a - b': operator.sub, 'a * b': operator.mul,
         '-a': lambda a, b: -a}
BITS = {'wrapping_add(a, b)': operator.add, 'wrapping_sub(a, b)': operator.sub,
        'wrapping_mul(a, b)': operator.mul, 'a & b': operator.and_,
        'a | b': operator.or_, 'a ^ b': operator.xor, '~a': lambda a, b: ~a}
CMP = {'a < b': operator.lt, 'a <= b': operator.le, 'a == b': operator.eq,
       'a != b': operator.ne, 'a >= b': operator.ge, 'a > b': operator.gt}
OR, AND = 'b == 0 || a / b == 0', 'b != 0 && a / b == 0'
NESTED = 'a / b + a % b'


def width(t):
    return 64 if t == 'usize' else int(t[1:])


def bounds(t):
    modulus = 1 << width(t)
    lo = -(modulus // 2) if t.startswith('i') else 0
    return lo, lo + modulus - 1


def modular(n, t):
    # Keep the low w bits, interpreted in the destination's two's-complement range.
    lo, _ = bounds(t)
    return (n - lo) % (1 << width(t)) + lo


def operations(t):
    for expr in [*ARITH, *BITS, 'a / b', 'a % b', 'a << k', 'a >> k', NESTED]:
        if expr != '-a' or t.startswith('i'):
            yield expr, t
    for expr in [*CMP, OR, AND]:
        yield expr, 'bool'
    for dest in TYPES:
        for op in ('cast', 'truncate'):
            yield f'{op}<{dest}>(a)', dest


def expected(t, expr, dest, a, b, k):
    lo, hi = bounds(dest) if dest != 'bool' else (0, 1)
    if expr in CMP:
        return CMP[expr](a, b)
    if expr.startswith('cast<'):
        return a if lo <= a <= hi else ('TRAP_CAST_RANGE', expr)
    if expr.startswith('truncate<'):
        return modular(a, dest)
    if expr in ARITH:
        n = ARITH[expr](a, b)
    elif expr in BITS:
        return modular(BITS[expr](a, b), dest)
    elif expr in ('a << k', 'a >> k'):
        if k >= width(dest):
            return 'TRAP_SHIFT_RANGE', expr
        return modular(a << k if expr == 'a << k' else a >> k, dest)
    else:
        if not b:
            if expr in (OR, AND):
                return expr == OR
            return 'TRAP_DIV_ZERO', 'a / b' if expr == NESTED else expr
        # Integer division truncates toward zero (not Python // on negatives).
        # r = a - q*b thus has the dividend's sign, including MIN % -1 == 0.
        q = abs(a) // abs(b) * (-1 if (a < 0) != (b < 0) else 1)
        r = a - q * b
        if expr != 'a % b' and q > bounds(t)[1]:
            return 'TRAP_INT_OVERFLOW', 'a / b'
        if expr in (OR, AND):
            return q == 0
        n = {'a / b': q, 'a % b': r, NESTED: q + r}[expr]
    return n if lo <= n <= hi else ('TRAP_INT_OVERFLOW', expr)


def inputs(t):
    lo, hi = bounds(t)
    w = width(t)
    rows = [(0, 0, 0), (1, 0, 1), (hi, 1, w - 1), (hi - 1, 2, w),
            (hi, hi, w + 1), (lo, 1, 0), (lo + 1, hi, 1), (7, 3, 2)]
    if lo < 0:
        rows += [(lo, -1, w - 1), (-7, 3, 1), (7, -3, 2), (-7, -3, 0)]
    else:
        rows += [(0, 1, 1), (hi // 2 + 1, 2, 1)]
    # Both sides of narrower cast boundaries when the source can represent them.
    edges = {x for d in TYPES for low, high in [bounds(d)]
             for x in (low - 1, low, high, high + 1) if lo < x < hi}
    rows += [(x, 1, 0) for x in sorted(edges - {a for a, _, _ in rows})]
    rng = random.Random(SEED)
    rows += [(rng.randint(lo, hi), rng.randint(lo, hi), rng.randrange(w)) for _ in range(3)]
    return rows


def source(t, rows, ops):
    n = len(rows)
    fields = ['next: u32'] + [f'v_{d}: [{d}; {n}]' for d in (*TYPES, 'bool')]
    init = ['next: 0'] + [f'v_{d}: [{"false" if d == "bool" else "0"}; {n}]'
                          for d in (*TYPES, 'bool')]
    print('struct S {', ', '.join(fields), '}\ncell numeric { state: S; caps: []; }')
    print('fn numeric.init() -> S { return S {', ', '.join(init), '}; }')
    print('fn numeric.step(inout s: S, dt: f64) -> void {')
    for name, d, values in zip(('xs', 'ys', 'ks'), (t, t, 'u32'), zip(*rows)):
        print(f'    let {name}: [{d}; {n}] = [{", ".join(map(str, values))}];')
    print(f'    for i in cast<usize>(s.next)..{n}usize {{')
    print('        let a = xs[i];\n        let b = ys[i];\n        let k = ks[i];')
    for idx, (expr, dest) in enumerate(ops):
        print(f'        if dt == {idx}.0 {{ s.v_{dest}[i] = {expr}; }}')
    print('        s.next += 1;\n    }\n}')


def verify(t, host, bundle, toolchain, rows, ops, wrong_first=False):
    for idx, (expr, dest) in enumerate(ops):
        start = 0
        while start < len(rows):
            # One entry per uninterrupted batch. Restart *after* a trap with a valid
            # first-field u32 index; the mini host never injects an arithmetic operand.
            args = [host, bundle, '--dt', str(idx), '--poke', f'0={start}']
            run = subprocess.run(args, capture_output=True, text=True, check=False)
            context = f'{toolchain} {t} seed={SEED} {expr}, start={start}, input={rows[start]}'
            assert run.returncode == 0, (context, run.returncode, run.stdout, run.stderr)
            report = json.loads(run.stdout)
            state, trap = report['state'], report['trap']
            end = state['next']
            assert start <= end <= len(rows), (context, report)
            for i in range(start, min(end + 1, len(rows))):
                want = expected(t, expr, dest, *rows[i])
                if wrong_first and idx == 0 and i == 0:
                    want += 1
                if i < end:
                    got = state['v_' + dest][i]
                else:
                    assert (report['status'] == 'parked' and trap and trap['fn'] == 'numeric.step'
                            and trap['phase'] == 'step' and not trap['signal']), (context, want, report)
                    got = trap['code'], trap['what']
                assert type(want) is type(got) and want == got, (
                    f'{toolchain} {t} seed={SEED} {expr}, row={i}, input={rows[i]}: '
                    f'expected {want!r}, actual {got!r}')
            if end == len(rows):
                assert report['status'] == 'running' and trap is None, (context, report)
            start = end + 1


if __name__ == '__main__':
    ty = sys.argv[1]
    rows, ops = inputs(ty), list(operations(ty))
    if len(sys.argv) == 2:
        source(ty, rows, ops)
    else:
        host, bundle, toolchain, *options = sys.argv[2:]
        assert options in ([], ['--wrong-first']), options
        verify(ty, host, bundle, toolchain, rows, ops, wrong_first=bool(options))
