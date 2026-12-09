"""Source lexer over 32 KiB against regex_lexer/kernels.c, ns per input byte."""
from pathlib import Path
import os
import runpy

from steady import steady
from steady.focus import sha256

BENCH = Path(steady.BENCH)
SRC = BENCH / 'cross-language/regex_lexer'
oracle = runpy.run_path(str(SRC / 'oracle.py'))
SIZE, SCANS, WARM_PAIRS = 32768, 16, 4


def expected(data):
    row = oracle['lex_expected'](data)
    return [*row[:3], *row[3]] if row[0] == 'ok' else list(row)


def check(prep, side, sample):
    if sample['result'] != prep['expected']:
        raise ValueError(f"{side} lexer result {sample['result']} != oracle {prep['expected']}")


def scan(ctx, cmd):
    status, *fields, elapsed = ctx.run(cmd).split()
    ns = int(elapsed)
    if ns <= 0:
        raise ValueError('invalid lexer duration')
    return [status, *map(int, fields)], ns


def prepare(ctx):
    source, control, native, driver = (SRC / f for f in ('workload.zorn', 'kernels.c', 'native.c', 'agent_host.c'))
    bundle, host, ref, data = (ctx.out / f for f in ('lexer.zornbundle', 'lexer-host', 'native', 'input'))
    host_cmd = steady.host_command(ctx.cc, host)
    host_cmd[host_cmd.index(str(BENCH / 'harness/bench_host.c'))] = driver
    flags = [*steady.HOST_FLAGS, '-fno-strict-aliasing', '-ffp-contract=off']
    ctx.run_all([(ctx.zorn_build_command(source, bundle), 'build verified lexer'),
                 (host_cmd, 'build guarded lexer host'),
                 ([*ctx.cc, *flags, native, control, '-o', ref], 'build C17 lexer')])
    _, _, cell = ctx.cell(source, bundle)
    ctx.fingerprint(control, native, driver, SRC / 'native.h', SRC / 'oracle.py', BENCH / 'harness/bench_host.c')
    commands = {'c': [ref, 'lex', '-', data], 'zorn': [host, cell, 'lex', '-', data]}
    for vector in (b'', b'let x="bad', b'fn(x)->"a\\\"b"//end'):
        data.write_bytes(vector)
        want = expected(vector)
        for side, cmd in commands.items():
            row, _ = scan(ctx, cmd)
            check({'expected': want}, side, {'result': row})
    fixture = oracle['source_fixture'](SIZE)
    data.write_bytes(fixture)
    want = expected(fixture)
    prep = {'unit': 'byte', 'units': SIZE * SCANS, 'phase': 'complete in-memory tokenization, one guarded step or C lex call per scan',
            'setup': {'bytes_per_scan': SIZE, 'tokens_per_scan': want[1], 'fresh_processes_per_sample': SCANS,
                      'warmup_pairs': WARM_PAIRS, 'fixture_sha256': sha256(data), 'c_sha256': sha256(ref), 'c_flags': flags},
            'expected': want, 'commands': commands}
    if ctx.cpu is not None:
        os.sched_setaffinity(0, {ctx.cpu})
        for i in range(WARM_PAIRS):
            for side in (('c', 'zorn') if i % 2 else ('zorn', 'c')):
                sample(ctx, prep, side)
    return prep


def sample(ctx, prep, side):
    cmd = prep['commands'][side]
    elapsed = 0
    for _ in range(SCANS):
        row, ns = scan(ctx, cmd)
        check(prep, side, {'result': row})
        elapsed += ns
    return {'result': row, 'ns_per_unit': elapsed / prep['units']}
