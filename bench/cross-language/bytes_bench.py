#!/usr/bin/env python3
"""Measure validated SHA-256, CRC32, FNV-1a, and LZ4-style byte workloads."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BYTE = HERE / 'bytes'
sys.path.insert(0, str(BYTE))
import byte_smoke as smoke

MIB = 1024 * 1024


def version(*command):
    p = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
    return p.stdout.splitlines()[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--sizes', nargs='+', type=int, default=[1, 16, 64], metavar='MIB')
    parser.add_argument('--operations', nargs='+', choices=smoke.OPERATIONS, default=list(smoke.OPERATIONS))
    parser.add_argument('--warmup', type=int, default=1)
    parser.add_argument('--samples', type=int, default=3)
    parser.add_argument('--rounds', type=int, default=1)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        parser.error('CPU is outside the available affinity mask')
    if len(set(args.sizes)) != len(args.sizes) or any(n not in (1, 16, 64) for n in args.sizes):
        parser.error('sizes must be distinct values from 1, 16 and 64 MiB')
    if len(set(args.operations)) != len(args.operations):
        parser.error('operations must be distinct')
    if args.warmup < 0 or args.samples < 1 or args.rounds < 1:
        parser.error('warmup must be nonnegative and samples and rounds must be positive')
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(x for x in BYTE.iterdir() if x.is_file()) + [Path(__file__), ROOT / 'bench/harness/bench_host.c']
    status = subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal'], cwd=ROOT, text=True,
                                     env={**os.environ, 'GIT_OPTIONAL_LOCKS': '0'})
    report = {
        'revision': smoke.command('git', '-C', ROOT, 'rev-parse', 'HEAD').strip(),
        'worktree_dirty': bool(status), 'started_utc': datetime.now(timezone.utc).isoformat(),
        'cpu': args.cpu, 'platform': platform.platform(), 'sizes_mib': args.sizes,
        'operations': args.operations, 'warmup': args.warmup, 'samples': args.samples, 'rounds': args.rounds,
        'sources_sha256': {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
        'tool_versions': {name: version(*cmd) for name, cmd in {
            'gcc': ['gcc', '--version'], 'g++': ['g++', '--version'], 'rustc': ['rustc', '--version'],
            'java': ['java', '-version'], 'javac': ['javac', '-version'], 'go': ['go', 'version'],
            'zig': ['zig', 'version'], 'node': ['node', '--version'], 'luajit': ['luajit', '-v'],
            'python': [sys.executable, '--version'],
        }.items()},
        'cases': [],
    }
    with tempfile.TemporaryDirectory(prefix='zorn-bytes-') as tmp:
        out = Path(tmp)
        commands, report['bundle'] = smoke.build(out)
        fixture, compressed = out / 'input', out / 'compressed'
        case_no = 0
        for size in args.sizes:
            data = smoke.corpus(size * MIB)
            fixture.write_bytes(data)
            input_hash = hashlib.sha256(data).hexdigest()
            for operation in args.operations:
                expected = smoke.oracle(operation, data)
                case = {'size_bytes': len(data), 'operation': operation, 'input_sha256': input_hash,
                        'expected_digest': expected, 'order': [], 'implementations': {name: [] for name in commands}}
                names = list(commands)
                for round_no in range(args.rounds):
                    offset = (case_no + round_no) % len(names)
                    order = names[offset:] + names[:offset]
                    if (case_no + round_no) // len(names) % 2:
                        order.reverse()
                    case['order'].append(order)
                    for label in order:
                        print(f'bytes: {size} MiB {operation} round {round_no+1} {label}', file=sys.stderr, flush=True)
                        result = smoke.sample(commands[label], fixture, operation, expected, args.warmup, args.samples,
                                              compressed if operation == 'lz4' else None)
                        median = statistics.median(result['ns_per_step'])
                        case['implementations'][label].append({
                            'ns_per_step': result['ns_per_step'],
                            'mib_per_second_at_median': len(data) * 1e9 / median / MIB,
                            **({'compressed_bytes': compressed.stat().st_size} if operation == 'lz4' else {}),
                        })
                report['cases'].append(case)
                case_no += 1
    json.dump(report, sys.stdout, separators=(',', ':'))
    print()


if __name__ == '__main__':
    main()
