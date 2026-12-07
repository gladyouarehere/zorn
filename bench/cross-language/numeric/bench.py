#!/usr/bin/env python3
"""Compare checked numeric kernels and independently verify every sample."""
from array import array
import argparse
import hashlib
import json
import math
import os
import platform
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
import run as common

IMPLEMENTATIONS = ('agentlang (gcc)', 'agentlang (clang)', 'C', 'C++', 'Rust', 'Go', 'Zig', 'Java', 'Node.js', 'Python')
MODES = {'gemm': 0, 'fft': 1, 'ray': 2, 'raster': 3}
# Complete RGBA framebuffers, calculated independently from the published scene.
FRAME_SHA256 = {
    ('ray', 32): '442efe1bd240bed91280a79d9d46f75d2de0e85b6f1be505628cb9dba5a265e3',
    ('ray', 512): '12637e9f346ff66d57ce9cf26416b1a7d9c0b62f3b976720a6e550ca6cfd8cb1',
    ('raster', 32): 'ae3a1ee5a51db3e876be3524b33a9a6de7568d25be2d5c342dec90e12bae866c',
    ('raster', 512): '187c1675ede5754f1061500b01f7f7467e906ccf4268564449df2f32ac18b16e',
}
CFLAGS = ['-O2', '-ffp-contract=off', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
RUSTFLAGS = ['--edition=2024', '-C', 'opt-level=2', '-C', 'target-feature=-fma',
             '-C', 'llvm-args=--fp-contract=off', '--crate-type=staticlib']
ZIGFLAGS = ['-O', 'ReleaseFast', '-mcpu', 'baseline']


def command(*args, **kwargs):
    stderr = kwargs.pop('stderr', subprocess.PIPE)
    p = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE, stderr=stderr, text=True, **kwargs)
    if p.returncode:
        raise RuntimeError(f"command failed ({p.returncode}): {p.args}\n{p.stdout}\n{p.stderr}")
    return p.stdout.strip()


def build(out, cli):
    steady = common.steady
    sources = [ROOT / 'runtime/src' / f'{name}.c' for name in steady.HOST_SOURCES]
    providers = [ROOT / 'providers' / name for name in steady.PROVIDER_SOURCES]
    host = out / 'agent_host'
    command('gcc', *steady.HOST_FLAGS, '-ffp-contract=off', '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref',
            HERE / 'agent_host.c', *sources, *providers, '-o', host, '-pthread', '-ldl', '-lm')
    commands, bundles = {}, {}
    for cc in ('gcc', 'clang'):
        bundle = out / (cc + '.albundle')
        command(cli, '--json', 'build', HERE / 'workload.al', '-o', bundle, env={**os.environ, 'CC': cc})
        manifest = json.loads((bundle / 'manifest.json').read_text())
        if '-ffp-contract=off' not in manifest['build']['flags'].split():
            raise ValueError(f'{cc} agentlang bundle permits floating-point contraction')
        bundles[cc] = {k: manifest[k] for k in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}
        commands[f'agentlang ({cc})'] = [host, bundle / manifest['binary']]
    launcher = out / 'native_host.o'
    command('gcc', '-std=c17', *CFLAGS, '-c', HERE / 'native_host.c', '-o', launcher)
    for name, cc, std in (('C', 'gcc', 'c17'), ('C++', 'g++', 'c++17')):
        obj, binary = out / (name.replace('+', 'p') + '.o'), out / name.replace('+', 'p')
        command(cc, '-std='+std, *CFLAGS, '-c', HERE / 'native.c', '-o', obj)
        command(cc, launcher, obj, '-o', binary, '-lm')
        commands[name] = [binary]
    rustlib = out / 'rust.a'
    command('rustc', *RUSTFLAGS, HERE / 'native.rs', '-o', rustlib)
    rust = out / 'rust'
    command('gcc', launcher, rustlib, '-o', rust, '-ldl', '-lpthread', '-lm')
    commands['Rust'] = [rust]
    go = out / 'go'
    command('go', 'build', '-o', go, HERE / 'native.go', env={**os.environ, 'GOAMD64': 'v1'})
    commands['Go'] = [go]
    zigobj, zig = out / 'zig.o', out / 'zig'
    command('zig', 'build-obj', *ZIGFLAGS, f'-femit-bin={zigobj}', HERE / 'native.zig')
    command('gcc', launcher, zigobj, '-o', zig, '-lm')
    commands['Zig'] = [zig]
    classes = out / 'classes'; classes.mkdir()
    command('javac', '-d', classes, HERE / 'NumericJava.java')
    commands['Java'] = ['java', '-cp', classes, 'NumericJava']
    commands['Node.js'] = ['node', HERE / 'native.js']
    commands['Python'] = [sys.executable, '-IB', HERE / 'native.py']
    if tuple(commands) != IMPLEMENTATIONS:
        raise AssertionError('missing or reordered benchmark implementation')
    return commands, bundles


def input_data(mode, n):
    values = array('d')
    if mode == 'gemm':
        values.extend((((i*17+k*13)%31)-15)/16.0 for i in range(n) for k in range(n))
        values.extend((((j*19+k*7)%29)-14)/16.0 for k in range(n) for j in range(n))
    elif mode == 'fft':
        values.extend((((i*17)%251)-125)/128.0 for i in range(n))
        values.extend((((i*29)%241)-120)/128.0 for i in range(n))
        for stage in range(1, 17):
            angle = -2.0 * math.pi / (2**stage)
            values.extend((math.cos(angle), math.sin(angle)))
    if sys.byteorder != 'little':
        values.byteswap()
    return values.tobytes()


def gemm_expected(n):
    # Both matrices repeat in their row/column coordinates: evaluate no more
    # than 31*29 distinct exact integer dot products, then expand the result.
    return [[sum((((i*17+k*13)%31)-15)*(((j*19+k*7)%29)-14) for k in range(n))/256.0
             for j in range(min(n, 29))] for i in range(min(n, 31))]


def fft_expected(n):
    real = [(((i*17)%251)-125)/128.0 for i in range(n)]
    imag = [(((i*29)%241)-120)/128.0 for i in range(n)]
    bins = sorted({0, 1, 3, n//7, n//4, n//2, n-1})
    selected = {}
    for k in bins:
        # Direct DFT, with bounded angles and compensated sums, independent of the FFT.
        terms = [(2.0*math.pi*((k*i)%n)/n, real[i], imag[i]) for i in range(n)]
        re = math.fsum(r*math.cos(theta) + im*math.sin(theta) for theta, r, im in terms)
        im = math.fsum(im*math.cos(theta) - r*math.sin(theta) for theta, r, im in terms)
        selected[k] = (re, im)
    return {'energy': n*math.fsum(r*r+im*im for r, im in zip(real, imag)), 'bins': selected}


def expected_for(mode, n):
    if mode == 'gemm': return gemm_expected(n)
    if mode == 'fft': return fft_expected(n)
    try: return FRAME_SHA256[(mode, n)]
    except KeyError as error: raise ValueError(f'no fixed framebuffer oracle for {mode}/{n}') from error


def verify(mode, n, payload, expected):
    if mode in ('ray', 'raster'):
        if len(payload) != n*n*4:
            raise ValueError('framebuffer length mismatch')
        digest = hashlib.sha256(payload).hexdigest()
        if digest != expected:
            raise ValueError(f'framebuffer SHA-256 mismatch: {digest} != {expected}')
        return {'sha256': digest}
    count = n*n if mode == 'gemm' else n*2
    if len(payload) != count*8:
        raise ValueError('numeric output length mismatch')
    values = array('d'); values.frombytes(payload)
    if sys.byteorder != 'little': values.byteswap()
    if not all(math.isfinite(x) for x in values):
        raise ValueError('nonfinite output')
    if mode == 'gemm':
        rows, cols = len(expected), len(expected[0]); square_error = 0.0; norm = 0.0; actual_norm = 0.0; max_error = 0.0
        for i in range(n):
            for j in range(n):
                target = expected[i%rows][j%cols]; actual = values[i*n+j]
                diff = actual-target; square_error += diff*diff; norm += target*target; actual_norm += actual*actual
                max_error = max(max_error, abs(diff))
        if max_error > 1e-12:
            raise ValueError(f'GEMM element error {max_error}')
        return {'frobenius_norm': math.sqrt(actual_norm), 'expected_norm': math.sqrt(norm),
                'error_norm': math.sqrt(square_error), 'max_abs_error': max_error}
    energy = math.fsum(x*x for x in values)
    if abs(energy-expected['energy']) > 2e-9*max(1.0,expected['energy']):
        raise ValueError(f'FFT Parseval energy mismatch: {energy} != {expected["energy"]}')
    max_error = 0.0
    for k, (re, im) in expected['bins'].items():
        error = math.hypot(values[k]-re, values[n+k]-im)
        max_error = max(max_error, error)
        if error > 5e-7 + 1e-8*math.hypot(re, im):
            raise ValueError(f'FFT direct DFT mismatch at bin {k}: {error}')
    return {'energy': energy, 'l2_norm': math.sqrt(energy),
            'expected_l2_norm': math.sqrt(expected['energy']), 'max_selected_bin_error': max_error}


def sample(command_line, mode, n, input_path, output_path, expected):
    # A successful but broken port must not reuse the previous port's result.
    output_path.unlink(missing_ok=True)
    result = json.loads(command(*command_line, MODES[mode], n, input_path, output_path))
    if type(result.get('elapsed_ns')) is not int or result['elapsed_ns'] <= 0:
        raise ValueError('invalid timing')
    result['verification'] = verify(mode, n, output_path.read_bytes(), expected)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--agentlang', type=Path, default=Path(os.environ.get('AGENTLANG', ROOT / 'compiler/target/release/agentlang')))
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--rounds', type=int, default=2)
    parser.add_argument('--modes', nargs='+', choices=MODES, default=list(MODES))
    parser.add_argument('--gemm-sizes', nargs='+', type=int, choices=[16,64,128,256,512], default=[64,128,256,512])
    parser.add_argument('--fft-size', type=int, choices=[16,64,65536], default=65536)
    parser.add_argument('--image-size', type=int, choices=[32,512], default=512)
    args = parser.parse_args()
    if args.rounds < 1 or args.cpu not in os.sched_getaffinity(0): parser.error('positive rounds and an available CPU are required')
    if sys.byteorder != 'little': parser.error('this suite requires a little-endian benchmark container')
    os.sched_setaffinity(0, {args.cpu})
    tools = {}
    for tool in ('gcc','g++','clang','rustc','go','zig','java','javac','node'):
        flag = '-version' if tool in ('java','javac') else ('version' if tool in ('go','zig') else '--version')
        tools[tool] = command(tool, flag, stderr=subprocess.STDOUT).splitlines()[0]
    tools['python'] = platform.python_implementation()+' '+platform.python_version()
    sources = sorted(p for p in HERE.iterdir() if p.is_file()) + [
        ROOT/'bench/harness/bench_host.c', ROOT/'bench/cross-language/run.py', ROOT/'bench/steady/steady.py']
    report = {'schema_version': 1, 'revision': command('git','-C',ROOT,'rev-parse','HEAD'),
              'started_utc': datetime.now(timezone.utc).isoformat(), 'cpu': args.cpu, 'rounds': args.rounds,
              'tools': tools, 'flags': {'c_cpp': CFLAGS, 'rust': RUSTFLAGS, 'zig': ZIGFLAGS+['strict float mode'], 'go': ['GOAMD64=v1', 'explicit product rounding']},
              'source_sha256': {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources}, 'cases': {}}
    cases = [(mode,n) for mode in args.modes for n in (args.gemm_sizes if mode=='gemm' else [args.fft_size] if mode=='fft' else [args.image_size])]
    with tempfile.TemporaryDirectory(prefix='al-numeric-') as tmp:
        out = Path(tmp); commands, report['bundles'] = build(out, args.agentlang.resolve())
        before = common.conditions(args.cpu)
        for mode, n in cases:
            print(f'numeric: {mode}/{n} ({args.rounds} rounds)', file=sys.stderr, flush=True)
            fixture = out/'input'; fixture.write_bytes(input_data(mode,n)); output = out/'output'
            expected = expected_for(mode,n); samples = {name: [] for name in IMPLEMENTATIONS}; orders = []
            for round_number in range(args.rounds):
                order = common.rotation(list(IMPLEMENTATIONS), round_number); orders.append(order)
                for name in order:
                    samples[name].append(sample(commands[name],mode,n,fixture,output,expected))
            c_median = statistics.median(s['elapsed_ns'] for s in samples['C'])
            report['cases'][f'{mode}/{n}'] = {'input_sha256': hashlib.sha256(fixture.read_bytes()).hexdigest(),
                'order': orders, 'implementations': {name: {'median_ns': statistics.median(s['elapsed_ns'] for s in runs),
                    'ratio_to_c': statistics.median(s['elapsed_ns'] for s in runs)/c_median, 'runs': runs} for name,runs in samples.items()}}
        report['conditions_before'] = before; report['conditions_after'] = common.conditions(args.cpu)
        if before != report['conditions_after']: raise RuntimeError('machine settings changed during benchmark')
    print(json.dumps(report,indent=2,sort_keys=True,allow_nan=False))

if __name__ == '__main__': main()
