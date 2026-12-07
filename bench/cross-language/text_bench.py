#!/usr/bin/env python3
"""Compare strict UTF-8, string operations, CSV and access logs across languages."""
import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TEXT = HERE / 'text'
sys.path.insert(0, str(TEXT))
import fixtures
import smoke

OPERATIONS = ('validate', 'find', 'slice', 'codepoints', 'csv', 'log')
PROFILED = {'Python', 'Node.js', 'Java String', 'Java bytes'}
ALLOCATION_FIELDS = {
    'agentlang': ('domain_growths', 'agentlang Bytes/String domain growth calls'),
    'C++': ('allocation_calls', 'C++ operator new/new[] calls'),
    'Rust': ('allocation_calls', 'Rust global allocator alloc/zeroed/realloc calls'),
    'Go': ('allocation_calls', 'Go runtime MemStats.Mallocs delta'),
    'Zig': ('allocation_calls', 'Zig workload allocator calls'),
    'Python': ('python_allocator_calls', 'CPython allocator API calls by domain, including realloc'),
    'Node.js': ('allocation_calls', 'V8 traced heap object allocations with kernel on the stack'),
    'Java String': ('allocation_calls', 'JFR object allocations on the benchmark thread, -XX:-UseTLAB'),
    'Java bytes': ('allocation_calls', 'JFR object allocations on the benchmark thread, -XX:-UseTLAB'),
}
RSS_MARKER = '__AL_PEAK_RSS_KIB__='


def sample(command, launcher, fixture, op, warmup, samples, profile, expected):
    env = {**os.environ, 'TEXT_ALLOC_PROFILE': '1' if profile else '0'}
    if profile and str(command[0]) == 'java':
        command = [command[0], '-XX:-UseTLAB', *command[1:]]
    args = [str(x) for x in (launcher, *command, fixture, op, warmup, samples)]
    process = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    if process.returncode:
        raise RuntimeError(f"benchmark failed ({process.returncode}): {args}\n{process.stderr}")
    try:
        result = json.loads(process.stdout)
        peak = int(process.stderr.rsplit(RSS_MARKER, 1)[1].strip())
    except (ValueError, KeyError, IndexError) as e:
        raise ValueError(f"invalid benchmark output: {args}: {process.stdout} {process.stderr}") from e
    if (result.get('accepted'), result.get('checksum')) != expected:
        raise ValueError(f"oracle mismatch for {args}: expected {expected}, got {result}")
    times = result.get('ns_per_step')
    if not isinstance(times, list) or len(times) != samples or any(not isinstance(x, (int, float)) or x <= 0 for x in times):
        raise ValueError(f"invalid timings: {args}: {result}")
    if peak <= 0:
        raise ValueError(f"invalid peak RSS: {peak}")
    result['peak_rss_kib'] = peak
    return result


def allocation_data(label, timed, profiled):
    field, meaning = ALLOCATION_FIELDS[label]
    result = profiled if profiled is not None else timed
    counts = result.get(field)
    if not isinstance(counts, list) or not counts:
        raise ValueError(f"missing {meaning} for {label}: {result}")
    if label == 'Python':
        if any(set(x) != {'raw', 'mem', 'object'} or any(not isinstance(v, int) or v < 0 for v in x.values()) for x in counts):
            raise ValueError(f"invalid Python allocation counts: {counts}")
    elif any(not isinstance(x, int) or x < 0 for x in counts):
        raise ValueError(f"invalid allocation counts: {counts}")
    data = {'scope': meaning, 'counts': counts,
            'measurement': 'separate profiled pass' if profiled is not None else 'timed pass'}
    if label.startswith('Java '):
        allocated = timed.get('allocated_bytes')
        if not isinstance(allocated, list) or len(allocated) != len(timed['ns_per_step']) or any(x < 0 for x in allocated):
            raise ValueError(f"invalid Java allocated bytes: {timed}")
        data['thread_allocated_bytes'] = allocated
    return data


def build_launcher(out):
    launcher = out / 'rss'
    subprocess.run(['gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
                    str(HERE / 'storage_rss.c'), '-o', str(launcher)], check=True)
    return launcher


def version(command):
    process = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
    return process.stdout.splitlines()[0]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    p.add_argument('--sizes', type=int, nargs='+', default=[1, 16, 64], metavar='MIB')
    p.add_argument('--operations', nargs='+', choices=OPERATIONS, default=list(OPERATIONS))
    p.add_argument('--alphabets', nargs='+', choices=('ascii', 'multilingual'), default=['ascii', 'multilingual'])
    p.add_argument('--input-cases', nargs='+', choices=('valid', 'malformed'), default=['valid', 'malformed'])
    p.add_argument('--rounds', type=int, default=1)
    p.add_argument('--samples', type=int, default=3)
    p.add_argument('--warmup', type=int, default=1)
    args = p.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        p.error('CPU is outside the available affinity mask')
    if not args.sizes or len(set(args.sizes)) != len(args.sizes) or any(x not in (1, 16, 64) for x in args.sizes):
        p.error('sizes must be distinct values from 1, 16 and 64 MiB')
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        p.error('rounds and samples must be positive; warmup must be nonnegative')
    for value in (args.operations, args.alphabets, args.input_cases):
        if len(set(value)) != len(value):
            p.error('duplicate selections are not allowed')
    if not os.environ.get('AGENTLANG'):
        p.error('AGENTLANG must name the compiler built in the benchmark container')
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(path for path in TEXT.iterdir() if path.is_file()) + [Path(__file__), HERE / 'storage_rss.c']
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    status = subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal'],
                                     cwd=ROOT, text=True, env={**os.environ, 'GIT_OPTIONAL_LOCKS': '0'})
    report = {
        'revision': revision, 'worktree_dirty': bool(status), 'started_utc': datetime.now(timezone.utc).isoformat(),
        'cpu': args.cpu, 'platform': platform.platform(), 'python': platform.python_version(),
        'sizes_mib': args.sizes, 'operations': args.operations, 'alphabets': args.alphabets,
        'input_cases': args.input_cases, 'rounds': args.rounds, 'samples': args.samples, 'warmup': args.warmup,
        'files_sha256': {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
        'tool_versions': {name: version(command) for name, command in {
            'gcc': ['gcc', '--version'], 'g++': ['g++', '--version'], 'rustc': ['rustc', '--version'],
            'go': ['go', 'version'], 'zig': ['zig', 'version'], 'java': ['java', '-version'],
            'javac': ['javac', '-version'], 'node': ['node', '--version'], 'python': [sys.executable, '--version'],
        }.items()},
        'cases': [],
    }
    with tempfile.TemporaryDirectory(prefix='al-text-bench-') as tmp:
        out = Path(tmp)
        commands = smoke.build(out)
        launcher = build_launcher(out)
        names = list(commands)
        index = 0
        for size in args.sizes:
            for alphabet in args.alphabets:
                for name in args.operations:
                    op = OPERATIONS.index(name)
                    kind = name if name in ('csv', 'log') else 'text'
                    original = fixtures.corpus(kind, size * fixtures.MIB, alphabet == 'multilingual')
                    for condition in args.input_cases:
                        data = original if condition == 'valid' else fixtures.malformed(original)
                        path = out / 'fixture'
                        path.write_bytes(data)
                        expected = fixtures.oracle(name, data)
                        case = {'size_bytes': len(data), 'alphabet': alphabet, 'operation': name,
                                'input': condition, 'sha256': hashlib.sha256(data).hexdigest(),
                                'expected': {'accepted': expected[0], 'checksum': expected[1]},
                                'order': [], 'implementations': {label: [] for label in names}}
                        for round_no in range(args.rounds):
                            offset = (index + round_no) % len(names)
                            order = names[offset:] + names[:offset]
                            if (index + round_no) // len(names) % 2:
                                order.reverse()
                            case['order'].append(order)
                            for label in order:
                                print(f'text: {size} MiB {alphabet} {name} {condition} round {round_no+1} {label}', file=sys.stderr, flush=True)
                                timed = sample(commands[label], launcher, path, op, args.warmup, args.samples, False, expected)
                                profiled = sample(commands[label], launcher, path, op, 0, 1, True, expected) if label in PROFILED else None
                                ns = statistics.median(timed['ns_per_step'])
                                case['implementations'][label].append({
                                    'ns_per_step': timed['ns_per_step'],
                                    'mib_per_second_at_median': len(data) * 1e9 / ns / fixtures.MIB,
                                    'peak_rss_kib': timed['peak_rss_kib'],
                                    'allocations': allocation_data(label, timed, profiled),
                                })
                        report['cases'].append(case)
                        index += 1
    json.dump(report, sys.stdout, separators=(',', ':'))
    print()


if __name__ == '__main__':
    main()
