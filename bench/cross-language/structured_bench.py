#!/usr/bin/env python3
"""Parse and serialize structured documents in seven languages."""
import argparse
import hashlib
import importlib.util
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / 'structured'
spec = importlib.util.spec_from_file_location('structured_fixtures', SRC / 'fixtures.py')
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
PROFILED = {'Python', 'Node.js', 'Java'}
SCOPES = {
    'Zorn': 'Bytes/String and Seq domain growth calls',
    'C++': 'operator new and new[] calls',
    'Rust': 'global allocator alloc, alloc_zeroed and realloc calls',
    'Go': 'process-wide runtime.MemStats.Mallocs delta',
    'Python': 'CPython allocator API calls by RAW, MEM and OBJ domain (not additive)',
    'Node.js': 'V8 traced heap-object allocations with the kernel on the stack',
    'Java': 'JFR thread object-allocation events with the kernel on the stack, -XX:-UseTLAB',
}
MARKER = '__ZORN_PEAK_RSS_KIB__='


def command(args, **kwargs):
    return subprocess.run([str(x) for x in args], check=True, **kwargs)


def build(out):
    cli = os.environ.get('ZORN')
    if not cli:
        raise ValueError('ZORN must name the compiler built in the benchmark container')
    sources = ('guard', 'domain', 'arena', 'bytes', 'capture', 'reflect', 'json', 'platform', 'resource', 'host')
    host = out / 'structured-host'
    command(['gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
             '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref', SRC / 'host.c',
             *(ROOT / 'runtime/src' / (name + '.c') for name in sources),
             ROOT / 'providers/event/event.c', '-o', host, '-pthread', '-ldl', '-lm'])
    bundle = out / 'structured.zornbundle'
    command([cli, '--json', 'build', SRC / 'workload.zorn', '-o', bundle],
            stdout=subprocess.PIPE, text=True, env={**os.environ, 'CC': 'gcc'})
    manifest = json.loads((bundle / 'manifest.json').read_text())
    commands = {'Zorn': [host, bundle / manifest['binary']]}
    for label, tool, flags, source in (
        ('C++', 'g++', ['-std=c++17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror'], 'structured.cpp'),
        ('Rust', 'rustc', ['--edition=2024', '-C', 'opt-level=2'], 'structured.rs'),
        ('Go', 'go', ['build'], 'structured.go'),
    ):
        exe = out / label.lower().replace('+', 'p')
        command([tool, *flags, '-o', exe, SRC / source])
        commands[label] = [exe]
    classes = out / 'java'; classes.mkdir()
    command(['javac', '-d', classes, SRC / 'Structured.java'])
    commands['Java'] = ['java', '-cp', classes, 'Structured']
    commands['Node.js'] = ['node', SRC / 'structured.js']
    commands['Python'] = [sys.executable, '-IB', SRC / 'structured.py']
    includes = subprocess.check_output(['python3-config', '--includes'], text=True).split()
    counter = out / 'python_alloc.so'
    command(['gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror', '-shared', '-fPIC',
             *includes, HERE / 'text/python_alloc.c', '-o', counter])
    launcher = out / 'rss'
    command(['gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
             HERE / 'storage_rss.c', '-o', launcher])
    return commands, launcher, counter


def sha(path):
    with open(path, 'rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def sample(label, implementation, launcher, counter, fixture, fmt, out, expected, profile=False):
    output, ast = out / 'output', out / 'ast'
    output.unlink(missing_ok=True); ast.unlink(missing_ok=True)
    if profile and label == 'Java':
        implementation = [implementation[0], '-XX:-UseTLAB', *implementation[1:]]
    args = [str(x) for x in (launcher, *implementation, fixture, fmt, output, ast)]
    env = {**os.environ, 'STRUCT_PROFILE': '1' if profile else '0', 'STRUCT_PY_COUNTER': str(counter)}
    process = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    if process.returncode:
        raise RuntimeError(f'{label} failed ({process.returncode}): {process.stderr}')
    try:
        result = json.loads(process.stdout)
        rss = int(process.stderr.rsplit(MARKER, 1)[1].strip())
        actual = sha(output), sha(ast)
    except (ValueError, KeyError, IndexError, OSError) as exc:
        raise ValueError(f'{label}: malformed result: {process.stdout} {process.stderr}') from exc
    if actual != expected:
        raise ValueError(f'{label}: canonical SHA-256 mismatch: expected {expected}, got {actual}')
    if rss <= 0 or any(not isinstance(result.get(key), int) or result[key] <= 0
                       for key in ('parse_ns', 'serialize_ns')):
        raise ValueError(f'{label}: invalid timings or RSS: {result}')
    result['peak_rss_kib'] = rss
    return result


def allocation_data(label, result):
    values = {}
    for stage in ('parse', 'serialize'):
        count = result.get(stage + '_allocations')
        if label == 'Python':
            if not isinstance(count, dict) or set(count) != {'raw', 'mem', 'object'} or any(
                    not isinstance(v, int) or v < 0 for v in count.values()):
                raise ValueError(f'{label}: invalid allocation counts: {count}')
        elif not isinstance(count, int) or count < 0:
            raise ValueError(f'{label}: invalid allocation count: {count}')
        values[stage] = count
    return {'scope': SCOPES[label], 'measurement': 'separate profiled pass' if label in PROFILED else 'timed pass', **values}


def version(args):
    return command(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.splitlines()[0]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    p.add_argument('--sizes', type=int, nargs='+', default=[1, 16], metavar='MIB')
    p.add_argument('--formats', nargs='+', choices=fixtures.FORMATS, default=list(fixtures.FORMATS))
    p.add_argument('--rounds', type=int, default=1)
    args = p.parse_args()
    if args.cpu not in os.sched_getaffinity(0): p.error('CPU is outside the affinity mask')
    if not args.sizes or len(set(args.sizes)) != len(args.sizes) or any(x not in (1, 16) for x in args.sizes):
        p.error('sizes must be distinct values from 1 and 16 MiB')
    if len(set(args.formats)) != len(args.formats) or args.rounds < 1: p.error('duplicate formats or invalid rounds')
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(x for x in SRC.iterdir() if x.is_file()) + [Path(__file__), HERE / 'storage_rss.c', HERE / 'text/python_alloc.c']
    report = {
        'format': 'zorn.structured-benchmark/v1',
        'revision': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
        'worktree_dirty': bool(subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal'],
                                                       cwd=ROOT, text=True, env={**os.environ, 'GIT_OPTIONAL_LOCKS': '0'})),
        'started_utc': datetime.now(timezone.utc).isoformat(), 'cpu': args.cpu, 'platform': platform.platform(),
        'sizes_mib': args.sizes, 'formats': args.formats, 'rounds': args.rounds,
        'files_sha256': {str(f.relative_to(ROOT)): sha(f) for f in files},
        'tool_versions': {name: version(cmd) for name, cmd in {
            'gcc': ['gcc', '--version'], 'g++': ['g++', '--version'], 'rustc': ['rustc', '--version'],
            'go': ['go', 'version'], 'java': ['java', '-version'], 'javac': ['javac', '-version'],
            'node': ['node', '--version'], 'python': [sys.executable, '--version'],
        }.items()},
        'cases': [],
    }
    with tempfile.TemporaryDirectory(prefix='zorn-structured-') as tmp:
        out = Path(tmp); commands, launcher, counter = build(out); names = list(commands)
        index = 0
        for size in args.sizes:
            for name in args.formats:
                fmt = fixtures.FORMATS.index(name)
                data, serial, ast = fixtures.corpus(name, size * fixtures.MIB)
                fixture = out / 'fixture'; fixture.write_bytes(data)
                expected = hashlib.sha256(serial).hexdigest(), hashlib.sha256(ast).hexdigest()
                case = {'format': name, 'size_bytes': len(data), 'serialized_bytes': len(serial),
                        'input_sha256': hashlib.sha256(data).hexdigest(), 'serialized_sha256': expected[0],
                        'ast_sha256': expected[1], 'order': [], 'implementations': {n: [] for n in names}}
                for round_no in range(args.rounds):
                    offset = (index + round_no) % len(names)
                    order = names[offset:] + names[:offset]
                    if (index + round_no) // len(names) % 2: order.reverse()
                    case['order'].append(order)
                    for label in order:
                        print(f'structured: {size} MiB {name} round {round_no + 1} {label}', file=sys.stderr, flush=True)
                        timed = sample(label, commands[label], launcher, counter, fixture, fmt, out, expected)
                        canonical = out / 'canonical'; canonical.write_bytes((out / 'output').read_bytes())
                        sample(label, commands[label], launcher, counter, canonical, fmt, out, expected)
                        profile = (sample(label, commands[label], launcher, counter, fixture, fmt, out, expected, True)
                                   if label in PROFILED else timed)
                        result = {'parse_ns': timed['parse_ns'], 'serialize_ns': timed['serialize_ns'],
                                  'parse_mib_per_second': len(data) * 1e9 / timed['parse_ns'] / fixtures.MIB,
                                  'serialize_mib_per_second': len(serial) * 1e9 / timed['serialize_ns'] / fixtures.MIB,
                                  'peak_rss_kib': timed['peak_rss_kib'], 'allocations': allocation_data(label, profile)}
                        if label == 'Java':
                            result['thread_allocated_bytes'] = {'parse': timed['parse_allocated_bytes'],
                                                                'serialize': timed['serialize_allocated_bytes']}
                        case['implementations'][label].append(result)
                report['cases'].append(case); index += 1
    json.dump(report, sys.stdout, separators=(',', ':')); print()


if __name__ == '__main__':
    main()
