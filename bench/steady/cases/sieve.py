"""5,000-flag AWFY Sieve against reference.c, ns per full reset-and-mark step."""
import hashlib
import math
from pathlib import Path
import runpy

from steady import steady

BENCH = Path(steady.BENCH)
AWFY = BENCH / 'cross-language'
SWEEP = AWFY / 'sweep.py'
sieve_oracle = runpy.run_path(str(SWEEP))['sieve_oracle']
SIZE, SECOND, STEPS = 5000, 257, 2048


def expected(size):
    # Slot zero represents 1: the kernel fills it but never visits it.
    return bytes(all(n % d for d in range(2, math.isqrt(n) + 1)) for n in range(1, size + 1))


def verify(row, flags, count, marks):
    if row['result'] != count or row['result_final'] != count or flags != marks:
        raise ValueError('Sieve count or marked positions differ from oracle')


def prepare(ctx):
    source, control = AWFY / 'sieve.zorn', AWFY / 'reference.c'
    driver = Path(__file__).with_name('sieve_host.c')
    bundle, host, ref = (ctx.out / n for n in ('sieve.zornbundle', 'sieve_host', 'reference.so'))
    flags = [*steady.REF_FLAGS, '-DAWFY_SIEVE', '-I', BENCH / 'ref']
    host_cmd = steady.host_command(ctx.cc, host)
    host_cmd[host_cmd.index(str(BENCH / 'harness/bench_host.c'))] = driver
    ctx.run_all([(ctx.zorn_build_command(source, bundle), 'build verified Sieve'),
                 ([*ctx.cc, *flags, control, '-o', ref], 'build C17 Sieve')])
    ctx.run([*host_cmd, '-L', ctx.out, '-l:reference.so', '-Wl,-rpath,$ORIGIN'], 'build Sieve observer')
    _, manifest, cell = ctx.cell(source, bundle)
    ctx.fingerprint(control, SWEEP, driver, BENCH / 'harness/bench_host.c')
    output = ctx.out / 'flags'
    commands = {'c': [host, '-'], 'zorn': [host, cell]}
    for side, cmd in commands.items():
        row = ctx.run_json([*cmd, SECOND, 1, output], f'{side} second size')
        verify(row, output.read_bytes(), sieve_oracle(SECOND)[0], expected(SECOND))
    marks = expected(SIZE)
    return {'unit': 'step', 'units': STEPS, 'phase': 'complete reset, scan and strided marking',
            'setup': {'size': SIZE, 'second_size': SECOND, 'second_count': sieve_oracle(SECOND)[0],
                      'steps': STEPS, 'warmup': 4, 'build': manifest['build'],
                      'flags_sha256': hashlib.sha256(marks).hexdigest(),
                      'c_sha256': hashlib.sha256(ref.read_bytes()).hexdigest()},
            'commands': commands, 'output': output, 'marks': marks, 'count': sieve_oracle(SIZE)[0]}


def sample(ctx, prep, side):
    return ctx.run_json([*prep['commands'][side], SIZE, STEPS, prep['output']], f'{side} full steps')


def check(prep, side, sample):
    verify(sample, prep['output'].read_bytes(), prep['count'], prep['marks'])
