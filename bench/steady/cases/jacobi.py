"""Checked 32×32 Jacobi diffusion against physics/native.c, ns per interior-cell update."""
from array import array
import hashlib
import math
from pathlib import Path
import sys

from steady import steady

ROOT = Path(steady.REPO)
PHYSICS = ROOT / 'bench/cross-language/physics'
N, STEPS, RUNS = 32, 200, 48


def fixture():
    return array('d', (math.sin(math.pi*x/(N-1)) * math.sin(math.pi*y/(N-1))
                       if 0 < x < N-1 and 0 < y < N-1 else 0.0
                       for y in range(N) for x in range(N)))


def verify(payload, expected):
    if len(payload) != N*N*8:
        raise ValueError('wrong grid output length')
    values = memoryview(payload).cast('d')
    for i, (v, target) in enumerate(zip(values, expected)):
        if target == 0 and v != 0:
            raise ValueError(f'nonzero boundary at {i}')
        if not math.isfinite(v) or abs(v-target) > 2e-12 + 2e-10*abs(target):
            raise ValueError(f'grid mismatch at {i}: {v} != {target}')
    norm = (N-1)/2 * math.cos(math.pi/(N-1))**STEPS
    if abs(math.sqrt(math.fsum(v*v for v in values))-norm) > N*2e-12 + 2e-10*norm:
        raise ValueError('grid L2 norm mismatch')


def prepare(ctx):
    if sys.byteorder != 'little':
        raise ValueError('physics grid requires little-endian f64')
    flags = ['-std=c17', '-O2', '-ffp-contract=off', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
    host_flags = [*steady.HOST_FLAGS, '-ffp-contract=off']
    source = PHYSICS / 'workload.zorn'
    bundle, host, c = (ctx.out / n for n in ('physics.zornbundle', 'agent_host', 'native'))
    drivers = [PHYSICS / n for n in ('agent_host.c', 'native_host.c', 'native.c')]
    ctx.run_all([(ctx.zorn_build_command(source, bundle), 'build verified physics cell'),
                 ([*ctx.cc, *host_flags, '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref', drivers[0],
                   *(ROOT / 'runtime/src' / f'{s}.c' for s in steady.HOST_SOURCES),
                   *(ROOT / 'providers' / s for s in steady.PROVIDER_SOURCES),
                   '-o', host, '-pthread', '-ldl', '-lm'], 'build guarded host'),
                 ([*ctx.cc, *flags, *drivers[1:], '-lm', '-o', c], 'build C17 control')])
    _, manifest, cell = ctx.cell(source, bundle)
    if not {'-O2', '-ffp-contract=off'} <= set(manifest['build']['flags'].split()):
        raise ValueError('unexpected Zorn FP or optimization flags')
    ctx.fingerprint(*drivers, ROOT / 'bench/harness/bench_host.c')
    initial = fixture()
    path, output = ctx.out / 'input', ctx.out / 'output'
    path.write_bytes(initial.tobytes())
    tail = [0, N, path, output]
    decay = math.cos(math.pi/(N-1))**STEPS
    return {'unit': 'interior-cell update', 'units': RUNS*STEPS*(N-2)**2,
            'phase': '200 Jacobi steps per fresh grid; setup and inspection excluded',
            'setup': {'n': N, 'steps': STEPS, 'runs_per_sample': RUNS, 'c_flags': flags,
                      'host_flags': host_flags, 'fixture_sha256': hashlib.sha256(initial).hexdigest(),
                      'representation': 'guarded Zorn Seq<f64> fields vs C double arrays; alternating buffers'},
            'expected': [v*decay for v in initial], 'output': output,
            'commands': {'zorn': [host, cell, *tail], 'c': [c, *tail]}}


def sample(ctx, prep, side):
    total, previous = 0, None
    for _ in range(RUNS):
        prep['output'].unlink(missing_ok=True)
        elapsed = ctx.run_json(prep['commands'][side], f'{side} Jacobi')['elapsed_ns']
        if type(elapsed) is not int or elapsed <= 0:
            raise ValueError('invalid Jacobi elapsed_ns')
        payload = prep['output'].read_bytes()
        if previous is not None and previous != payload:
            raise ValueError('Jacobi output differs within sample')
        previous = payload
        total += elapsed
    return {'ns_per_unit': total / prep['units'], 'result': 'sha256:' + hashlib.sha256(previous).hexdigest()}


def check(prep, side, sample):
    verify(prep['output'].read_bytes(), prep['expected'])
