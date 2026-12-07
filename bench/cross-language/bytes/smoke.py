"""Build and validate the byte-workload implementations in the shared image."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import zlib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
LANGUAGES = ('agentlang', 'C', 'C++', 'Rust', 'Java', 'Go', 'Zig', 'Node.js', 'LuaJIT', 'Python')
OPERATIONS = ('sha256', 'crc32', 'fnv1a', 'lz4')


def command(*args, timeout=3600):
    try:
        p = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                           timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f"command timed out after {timeout}s: {args}") from exc
    if p.returncode:
        raise RuntimeError(f"command failed ({p.returncode}): {args}\n{p.stdout}\n{p.stderr}")
    return p.stdout


def build(out):
    cli = os.environ.get('AGENTLANG')
    if not cli:
        raise RuntimeError('AGENTLANG must be the compiler built in the shared benchmark image')
    runtime = ROOT / 'runtime'
    host = out / 'agent-host'
    sources = [runtime / 'src' / (x + '.c') for x in
               ('guard', 'domain', 'arena', 'bytes', 'reflect', 'json', 'platform', 'resource', 'host')]
    command('gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
            '-I', runtime / 'include', '-I', ROOT / 'bench/ref', HERE / 'agent_host.c', *sources,
            ROOT / 'providers/event/event.c', '-pthread', '-ldl', '-lm', '-o', host)
    bundle = out / 'bytes.albundle'
    command(cli, '--json', 'build', HERE / 'workload.al', '-o', bundle)
    manifest = json.loads((bundle / 'manifest.json').read_text())
    native = HERE / 'native.c'
    c, cpp, rust, go, zigobj, zig = (out / n for n in ('native-c', 'native-cpp', 'native-rust', 'native-go', 'native-zig.a', 'native-zig'))
    flags = ['-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
    command('gcc', '-std=c17', *flags, native, '-o', c)
    command('g++', '-std=c++17', *flags, '-x', 'c++', native, '-o', cpp)
    command('rustc', '--edition=2024', '-C', 'opt-level=2', HERE / 'native.rs', '-o', rust)
    command('go', 'build', '-o', go, HERE / 'native.go')
    command('zig', 'build-lib', '-target', 'native', '-mcpu', 'baseline', '-O', 'ReleaseSafe',
            '-fPIC', '-fcompiler-rt', '-lc', f'-femit-bin={zigobj}', HERE / 'native.zig')
    command('gcc', '-std=c17', *flags, '-DBYTE_ZIG', native, zigobj, '-o', zig, '-ldl', '-lpthread', '-lm')
    classes = out / 'classes'
    classes.mkdir()
    command('javac', '-d', classes, HERE / 'BytesJava.java')
    commands = {
        'agentlang': [host, bundle / manifest['binary']], 'C': [c], 'C++': [cpp], 'Rust': [rust],
        'Java': ['java', '-cp', classes, 'BytesJava'], 'Go': [go], 'Zig': [zig],
        'Node.js': ['node', HERE / 'native.js'], 'LuaJIT': ['luajit', HERE / 'native.lua'],
        'Python': [sys.executable, '-IB', HERE / 'native.py'],
    }
    if tuple(commands) != LANGUAGES:
        raise AssertionError('language matrix changed')
    return commands, {name: manifest[name] for name in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}


def oracle(operation, data):
    if operation == 'sha256':
        return hashlib.sha256(data).hexdigest()
    if operation == 'crc32':
        return f'{zlib.crc32(data):08x}'
    if operation == 'fnv1a':
        h = 2166136261
        for byte in data:
            h = ((h ^ byte) * 16777619) & 0xffffffff
        return f'{h:08x}'
    if operation == 'lz4':
        return ''
    raise ValueError(operation)


def decode_lz4(source, expected_length):
    """Independent LZ4 raw-block decoder, bounded by the known input length."""
    out = bytearray()
    pos = 0
    def length(base):
        nonlocal pos
        if base == 15:
            while True:
                if pos == len(source):
                    raise ValueError('truncated length')
                b = source[pos]
                pos += 1
                base += b
                if b != 255:
                    break
        return base
    while pos < len(source):
        token = source[pos]
        pos += 1
        lit = length(token >> 4)
        if lit > len(source) - pos or lit > expected_length - len(out):
            raise ValueError('invalid literals')
        out.extend(source[pos:pos + lit])
        pos += lit
        if pos == len(source):
            if len(out) != expected_length:
                raise ValueError('wrong decompressed length')
            return bytes(out)
        if len(source) - pos < 2:
            raise ValueError('truncated offset')
        offset = source[pos] | (source[pos + 1] << 8)
        pos += 2
        if offset == 0 or offset > len(out):
            raise ValueError('invalid offset')
        match = length(token & 15) + 4
        if match > expected_length - len(out):
            raise ValueError('oversized match')
        for _ in range(match):
            out.append(out[-offset])
    raise ValueError('missing final sequence')


def sample(command_line, path, operation, expected, warmup=0, samples=1, compressed=None, timeout=3600):
    args = [*command_line, path, OPERATIONS.index(operation), warmup, samples, expected]
    if compressed is not None:
        args.append(compressed)
    try:
        result = json.loads(command(*args, timeout=timeout))
    except (TypeError, json.JSONDecodeError) as exc:
        raise ValueError(f'invalid response from {command_line}') from exc
    if result.get('digest') != expected:
        raise ValueError(f'digest mismatch from {command_line}')
    times = result.get('ns_per_step')
    if not isinstance(times, list) or len(times) != samples or any(type(n) is not int or n <= 0 for n in times):
        raise ValueError(f'invalid timing samples from {command_line}: {result}')
    if compressed is not None:
        original = path.read_bytes()
        if decode_lz4(compressed.read_bytes(), len(original)) != original:
            raise ValueError(f'invalid compressed stream from {command_line}')
    return result


def corpus(size):
    """Repeat a deterministic 4 KiB block mixing pseudorandom bytes and runs."""
    seed = 0x12345678
    block = bytearray()
    for _ in range(2048):
        seed = (1664525 * seed + 1013904223) & 0xffffffff
        block.append(seed >> 24)
    for i in range(32):
        block.extend(bytes(((i * 73 + 19) & 255,)) * 64)
    return bytes(block) * (size // len(block)) + bytes(block[:size % len(block)])
