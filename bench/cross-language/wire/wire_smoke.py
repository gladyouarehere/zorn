"""Build and check every implementation of the wire benchmark."""
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
LANGUAGES = ('zorn', 'C', 'C++', 'Rust', 'Java', 'Go', 'Zig', 'Node.js', 'Python')
FORMATS = ('protobuf', 'msgpack', 'cbor', 'websocket')


def command(*args, timeout=3600):
    try:
        p = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           text=True, timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f'command timed out after {timeout}s: {args}') from exc
    if p.returncode:
        raise RuntimeError(f'command failed ({p.returncode}): {args}\n{p.stdout}\n{p.stderr}')
    return p.stdout


def build(out):
    cli = os.environ.get('ZORN')
    if not cli:
        raise RuntimeError('ZORN must be the compiler built in the shared benchmark image')
    runtime = ROOT / 'runtime'
    host = out / 'wire-host'
    sources = [runtime / 'src' / (x + '.c') for x in
               ('guard', 'domain', 'arena', 'bytes', 'capture', 'reflect', 'json', 'platform', 'resource', 'host')]
    flags = ['-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
    command('gcc', '-std=c17', *flags, '-I', runtime / 'include', '-I', ROOT / 'bench/ref',
            HERE / 'agent_host.c', *sources, ROOT / 'providers/event/event.c', '-pthread', '-ldl', '-lm', '-o', host)
    bundle = out / 'wire.zornbundle'
    command(cli, '--json', 'build', HERE / 'workload.zorn', '-o', bundle)
    manifest = json.loads((bundle / 'manifest.json').read_text())
    c, cpp, rust, go, zigobj, zig = (out / n for n in ('native-c', 'native-cpp', 'native-rust', 'native-go', 'native-zig.a', 'native-zig'))
    command('gcc', '-std=c17', *flags, HERE / 'native.c', '-o', c)
    command('g++', '-std=c++17', *flags, '-x', 'c++', HERE / 'native.c', '-o', cpp)
    command('rustc', '--edition=2024', '-C', 'opt-level=2', HERE / 'native.rs', '-o', rust)
    command('go', 'build', '-o', go, HERE / 'native.go')
    command('zig', 'build-lib', '-target', 'native', '-mcpu', 'baseline', '-O', 'ReleaseSafe',
            '-fPIC', '-fcompiler-rt', '-lc', f'-femit-bin={zigobj}', HERE / 'native.zig')
    command('gcc', '-std=c17', *flags, '-DWIRE_ZIG', HERE / 'native.c', zigobj, '-o', zig, '-ldl', '-lpthread', '-lm')
    classes = out / 'classes'
    classes.mkdir()
    command('javac', '-d', classes, HERE / 'WireJava.java')
    commands = {
        'zorn': [host, bundle / manifest['binary']], 'C': [c], 'C++': [cpp], 'Rust': [rust],
        'Java': ['java', '-cp', classes, 'WireJava'], 'Go': [go], 'Zig': [zig],
        'Node.js': ['node', HERE / 'native.js'], 'Python': [sys.executable, '-IB', HERE / 'native.py'],
    }
    if tuple(commands) != LANGUAGES:
        raise AssertionError('language matrix changed')
    return commands, {name: manifest[name] for name in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}


def sample(command_line, fmt, mode, source, expected, warmup=0, samples=1, timeout=3600):
    if fmt not in FORMATS or mode not in ('encode', 'decode'):
        raise ValueError('unsupported benchmark operation')
    expected_arg = '-' if expected is None else expected
    result = json.loads(command(*command_line, fmt, mode, source, expected_arg, samples, warmup, timeout=timeout))
    if expected is None:
        if result != {'rejected': True}:
            raise ValueError(f'failed rejection: {command_line}, {fmt}, {result}')
    else:
        times = result.get('ns_per_step')
        if not isinstance(times, list) or len(times) != samples or any(type(n) is not int or n <= 0 for n in times):
            raise ValueError(f'invalid timing samples from {command_line}: {result}')
    return result
