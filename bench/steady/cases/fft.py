"""64-point checked radix-2 FFT against numeric/native.c; ns per complex transform."""
from array import array
import hashlib
import math
from pathlib import Path
import sys

from steady import steady
from steady.focus import load_case

ROOT = Path(steady.REPO)
NUMERIC = ROOT / 'bench/cross-language/numeric'
NUM = load_case('gemm-ikj').NUM  # Shared numeric fixture, flags and published tolerances.
N, TRANSFORMS = 64, 8192


def expected(signal):
    n = len(signal)
    bins = {}
    for k in range(n):
        terms = [v * complex(math.cos(t), -math.sin(t))
                 for i, v in enumerate(signal) for t in [math.tau * ((k*i) % n) / n]]
        bins[k] = (math.fsum(t.real for t in terms), math.fsum(t.imag for t in terms))
    return {'bins': bins, 'energy': n * math.fsum(v.real*v.real + v.imag*v.imag for v in signal)}


def prepare(ctx):
    if sys.byteorder != 'little':
        raise ValueError('FFT driver requires little-endian f64')
    source, control = NUMERIC / 'workload.zorn', NUMERIC / 'native.c'
    driver = Path(__file__).with_name('fft_host.c')
    bundle, host = ctx.out / 'numeric.zornbundle', ctx.out / 'fft_host'
    flags = ['-std=c17', *NUM['CFLAGS']]
    ctx.run_all([(ctx.zorn_build_command(source, bundle), 'build verified numeric cell'),
                 ([*ctx.cc, *flags, '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref', driver, control,
                   *(ROOT / 'runtime/src' / f'{s}.c' for s in steady.HOST_SOURCES),
                   *(ROOT / 'providers' / s for s in steady.PROVIDER_SOURCES),
                   '-o', host, '-pthread', '-ldl', '-lm'], 'build guarded host and C control')])
    _, manifest, cell = ctx.cell(source, bundle)
    if not {'-O2', '-ffp-contract=off'} <= set(manifest['build']['flags'].split()):
        raise ValueError('unexpected Zorn FP or optimization flags')
    ctx.fingerprint(driver, control, NUMERIC / 'bench.py', ROOT / 'bench/harness/bench_host.c')
    fixture, output = ctx.out / 'input', ctx.out / 'output'
    data = NUM['input_data']('fft', N)
    fixture.write_bytes(data)
    vals = memoryview(data).cast('d')
    oracle = expected([complex(vals[i], vals[N+i]) for i in range(N)])
    # The common runner requires equal result keys. Identify the independently validated
    # spectrum, not a byte-identical FFT rounding; check every distinct output below.
    spectrum = array('d', (component for pair in oracle['bins'].values() for component in pair))
    return {'unit': 'transform', 'units': TRANSFORMS, 'phase': '512 batches of 16 restored independent FFTs',
            'setup': {'n': N, 'c_flags': flags, 'fixture_sha256': hashlib.sha256(data).hexdigest(),
                      'representation': 'guarded Seq<f64> fields vs restrict double arrays; identical input layout'},
            'oracle': oracle, 'output': output, 'key': 'dft-sha256:' + hashlib.sha256(spectrum).hexdigest(),
            'commands': {'zorn': [host, cell, fixture, output], 'c': [host, '-', fixture, output]}}


def sample(ctx, prep, side):
    prep['output'].unlink(missing_ok=True)
    row = ctx.run_json(prep['commands'][side], side + ' FFT batch')
    ns = row['elapsed_ns']
    if type(ns) is not int or ns <= 0 or row['transforms'] != TRANSFORMS:
        raise ValueError('invalid FFT batch count or duration')
    return {'ns_per_unit': ns / TRANSFORMS, 'result': prep['key']}


def check(prep, side, sample):
    payload = prep['output'].read_bytes()
    stride = 2*N*8
    if len(payload) != stride*TRANSFORMS or sample['result'] != prep['key']:
        raise ValueError(f'{side}: incomplete or mismatched FFT batch')
    for spectrum in {payload[i:i+stride] for i in range(0, len(payload), stride)}:
        NUM['verify']('fft', N, spectrum, prep['oracle'])
