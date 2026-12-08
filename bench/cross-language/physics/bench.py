#!/usr/bin/env python3
"""Benchmark and independently verify Jacobi diffusion and Barnes-Hut gravity."""
from array import array
import argparse
import hashlib
import importlib.util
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


def load_oracle():
    # Other suites also have an oracle.py and share a unittest process.
    spec = importlib.util.spec_from_file_location('physics_oracle', HERE/'oracle.py')
    if spec is None or spec.loader is None:
        raise ImportError('cannot load the physics oracle')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


oracle = load_oracle()

IMPLEMENTATIONS = ('zorn (gcc)', 'zorn (clang)', 'C', 'C++', 'Rust', 'Go', 'Zig', 'Java', 'Node.js', 'Python')
MODES = {'grid': 0, 'tree': 1}
CFLAGS = ['-O2', '-ffp-contract=off', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
RUSTFLAGS = ['--edition=2024', '-C', 'opt-level=2', '-C', 'target-feature=-fma',
             '-C', 'llvm-args=--fp-contract=off', '--crate-type=staticlib']
ZIGFLAGS = ['-O', 'ReleaseFast', '-mcpu', 'baseline', '-lc']
ABS_TOL = 2e-12
REL_TOL = 2e-10


def command(*args, **kwargs):
    stderr = kwargs.pop('stderr', subprocess.PIPE)
    p = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE, stderr=stderr, text=True, **kwargs)
    if p.returncode:
        raise RuntimeError(f'command failed ({p.returncode}): {p.args}\n{p.stdout}\n{p.stderr}')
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
        bundle = out / (cc + '.zornbundle')
        command(cli, '--json', 'build', HERE / 'workload.zorn', '-o', bundle, env={**os.environ, 'CC': cc})
        manifest = json.loads((bundle / 'manifest.json').read_text())
        if '-ffp-contract=off' not in manifest['build']['flags'].split():
            raise ValueError(f'{cc} zorn bundle permits floating-point contraction')
        bundles[cc] = {k: manifest[k] for k in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}
        commands[f'zorn ({cc})'] = [host, bundle / manifest['binary']]
    launcher = out / 'native_host.o'
    command('gcc', '-std=c17', *CFLAGS, '-c', HERE / 'native_host.c', '-o', launcher)
    for name, cc, std in (('C', 'gcc', 'c17'), ('C++', 'g++', 'c++17')):
        obj, binary = out / (name.replace('+', 'p') + '.o'), out / name.replace('+', 'p')
        command(cc, '-std='+std, *CFLAGS, '-c', HERE / 'native.c', '-o', obj)
        command(cc, launcher, obj, '-o', binary, '-lm')
        commands[name] = [binary]
    rustlib = out / 'rust.a'; rust = out / 'rust'
    command('rustc', *RUSTFLAGS, HERE / 'native.rs', '-o', rustlib)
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
    command('javac', '-d', classes, HERE / 'PhysicsJava.java')
    commands['Java'] = ['java', '-cp', classes, 'PhysicsJava']
    commands['Node.js'] = ['node', HERE / 'native.js']
    commands['Python'] = [sys.executable, '-IB', HERE / 'native.py']
    if tuple(commands) != IMPLEMENTATIONS:
        raise AssertionError('missing or reordered benchmark implementation')
    return commands, bundles


def fixture(mode, n):
    if mode == 'grid':
        return [array('d', (math.sin(math.pi*x/(n-1))*math.sin(math.pi*y/(n-1))
                            if 0 < x < n-1 and 0 < y < n-1 else 0.0
                            for y in range(n) for x in range(n)))]
    return [array('d', (((i*73+19)%10007+0.5)/10007.0 for i in range(n))),
            array('d', (((i*7919+127)%10009+0.5)/10009.0 for i in range(n))),
            array('d', [0.0])*n, array('d', [0.0])*n,
            array('d', ((8+i%7)/(8.0*n) for i in range(n)))]


def pack(values):
    result = array('d', values)
    if sys.byteorder != 'little': result.byteswap()
    return result.tobytes()


def expected_for(mode, n, inputs):
    if mode == 'tree':
        return oracle.simulate(inputs)
    factor = math.cos(math.pi/(n-1)) ** 200
    return [value * factor for value in inputs[0]]


def verify(mode, n, payload, expected, inputs):
    count = n*n if mode == 'grid' else n*4
    if len(payload) != count*8: raise ValueError('numeric output length mismatch')
    values = array('d'); values.frombytes(payload)
    if sys.byteorder != 'little': values.byteswap()
    if not all(math.isfinite(x) for x in values): raise ValueError('nonfinite output')
    max_error = 0.0
    for i, (actual, target) in enumerate(zip(values, expected)):
        error = abs(actual-target)
        max_error = max(max_error, error)
        if error > ABS_TOL + REL_TOL*abs(target):
            raise ValueError(f'{mode} value mismatch at {i}: {actual} != {target} (error {error})')
    if mode == 'grid':
        norm = math.sqrt(math.fsum(value*value for value in values))
        expected_norm = (n-1)*0.5*math.cos(math.pi/(n-1))**200
        if abs(norm-expected_norm) > ABS_TOL*n + REL_TOL*expected_norm:
            raise ValueError('grid L2 norm mismatch')
        return {'l2_norm': norm, 'expected_l2_norm': expected_norm, 'max_abs_error': max_error}
    kinetic = 0.5*math.fsum(inputs[4][i]*(values[2*n+i]**2+values[3*n+i]**2) for i in range(n))
    expected_kinetic = 0.5*math.fsum(inputs[4][i]*(expected[2*n+i]**2+expected[3*n+i]**2) for i in range(n))
    if abs(kinetic-expected_kinetic) > ABS_TOL + REL_TOL*abs(expected_kinetic):
        raise ValueError('tree kinetic energy mismatch')
    return {'kinetic_energy': kinetic, 'expected_kinetic_energy': expected_kinetic, 'max_abs_error': max_error}


def sample(command_line, mode, n, input_path, output_path, expected, inputs):
    output_path.unlink(missing_ok=True)
    result = json.loads(command(*command_line, MODES[mode], n, input_path, output_path))
    if type(result.get('elapsed_ns')) is not int or result['elapsed_ns'] <= 0:
        raise ValueError('invalid timing')
    result['verification'] = verify(mode, n, output_path.read_bytes(), expected, inputs)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--zorn', type=Path, default=Path(os.environ.get('ZORN', ROOT/'compiler/target/release/zorn')))
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--rounds', type=int, default=10,
                        help='number of samples per implementation (10 gives a full order rotation)')
    parser.add_argument('--workloads', nargs='+', choices=MODES, default=list(MODES))
    parser.add_argument('--grid-size', type=int, choices=[16, 32, 512], default=512)
    parser.add_argument('--bodies', type=int, choices=[2, 64, 10000], default=10000)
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
              'tools': tools, 'flags': {'c_cpp': CFLAGS, 'rust': RUSTFLAGS, 'zig': ZIGFLAGS+['strict float mode'],
                                        'go': ['GOAMD64=v1', 'explicit product rounding']},
              'source_sha256': {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources}, 'cases': {}}
    with tempfile.TemporaryDirectory(prefix='zorn-physics-') as tmp:
        out = Path(tmp); commands, report['bundles'] = build(out, args.zorn.resolve())
        before = common.conditions(args.cpu)
        for mode in args.workloads:
            n = args.grid_size if mode == 'grid' else args.bodies
            print(f'physics: {mode}/{n}: calculating independent oracle', file=sys.stderr, flush=True)
            inputs = fixture(mode,n); expected = expected_for(mode,n,inputs)
            path = out/'input'; path.write_bytes(b''.join(pack(part) for part in inputs)); output = out/'output'
            samples = {name: [] for name in IMPLEMENTATIONS}; orders = []
            for round_number in range(args.rounds):
                order = common.rotation(list(IMPLEMENTATIONS),round_number); orders.append(order)
                for name in order:
                    print(f'physics: {mode}/{n}: {name}', file=sys.stderr, flush=True)
                    samples[name].append(sample(commands[name],mode,n,path,output,expected,inputs))
            c_median = statistics.median(s['elapsed_ns'] for s in samples['C'])
            report['cases'][f'{mode}/{n}'] = {'input_sha256': hashlib.sha256(path.read_bytes()).hexdigest(), 'order': orders,
                'implementations': {name: {'median_ns': statistics.median(s['elapsed_ns'] for s in runs),
                    'ratio_to_c': statistics.median(s['elapsed_ns'] for s in runs)/c_median, 'runs': runs} for name,runs in samples.items()}}
        report['conditions_before'] = before; report['conditions_after'] = common.conditions(args.cpu)
        if before != report['conditions_after']: raise RuntimeError('machine settings changed during benchmark')
    print(json.dumps(report,indent=2,sort_keys=True,allow_nan=False))

if __name__ == '__main__': main()
