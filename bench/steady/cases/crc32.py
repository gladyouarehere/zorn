"""IEEE CRC32 over 64 KiB, including table construction, ns per input byte."""
from pathlib import Path
import runpy

from steady import steady
from steady.focus import sha256

BENCH = Path(steady.BENCH)
BYTES = BENCH / 'cross-language/bytes'
SMOKE = BYTES / 'byte_smoke.py'
fixtures = runpy.run_path(str(SMOKE))
SIZE, WARMUP, SCANS = 65536, 4, 64


def prepare(ctx):
    source, control, driver = (BYTES / n for n in ('workload.zorn', 'native.c', 'agent_host.c'))
    bundle, host, ref, data = (ctx.out / n for n in ('bytes.zornbundle', 'byte-host', 'native', 'input'))
    host_cmd = steady.host_command(ctx.cc, host)
    host_cmd[host_cmd.index(str(BENCH / 'harness/bench_host.c'))] = driver
    ctx.run_all([(ctx.zorn_build_command(source, bundle), 'build verified bytes workload'),
                 (host_cmd, 'build guarded byte host'),
                 ([*ctx.cc, '-std=c17', '-O2', '-fno-strict-aliasing', '-ffp-contract=off', control, '-o', ref], 'build C17 control')])
    _, manifest, cell = ctx.cell(source, bundle)
    ctx.fingerprint(control, driver, BENCH / 'harness/bench_host.c', SMOKE)
    commands = {'c': [ref], 'zorn': [host, cell]}
    for vector, digest in [(b'', '00000000'), (b'123456789', 'cbf43926')]:
        data.write_bytes(vector)
        for cmd in commands.values():
            check({'digest': digest}, None, {'result': ctx.run_json([*cmd, data, 1, 0, 1, digest])['digest']})
    corpus = fixtures['corpus'](SIZE)
    data.write_bytes(corpus)
    return {'unit': 'byte', 'units': SIZE * SCANS, 'phase': 'table construction and complete CRC32 scan',
            'setup': {'bytes': SIZE, 'scans': SCANS, 'warmup': WARMUP, 'input_sha256': sha256(data),
                      'c_sha256': sha256(ref), 'build': manifest['build']},
            'commands': commands, 'data': data, 'digest': fixtures['oracle']('crc32', corpus)}


def sample(ctx, prep, side):
    row = ctx.run_json([*prep['commands'][side], prep['data'], 1, WARMUP, SCANS, prep['digest']])
    times = row['ns_per_step']
    if len(times) != SCANS or any(type(t) != int or t <= 0 for t in times):
        raise ValueError('incomplete CRC32 timing batch')
    return {'result': row['digest'], 'ns_per_unit': sum(times) / prep['units']}


def check(prep, side, sample):
    if sample['result'] != prep['digest']:
        raise ValueError('CRC32 digest differs from oracle')
