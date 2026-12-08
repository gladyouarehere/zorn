#!/usr/bin/env python3
"""Compare strict binary record codecs across all benchmark implementations."""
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
WIRE = HERE / 'wire'
sys.path.insert(0, str(WIRE))
import wire_fixtures as fixtures
import wire_smoke as smoke

MIB = 1024 * 1024


def version(*command):
    p = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
    return p.stdout.splitlines()[0]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--sizes', nargs='+', type=int, default=[1, 16, 64], metavar='MIB')
    parser.add_argument('--formats', nargs='+', choices=smoke.FORMATS, default=list(smoke.FORMATS))
    parser.add_argument('--modes', nargs='+', choices=('encode', 'decode'), default=['encode', 'decode'])
    parser.add_argument('--warmup', type=int, default=1)
    parser.add_argument('--samples', type=int, default=3)
    parser.add_argument('--rounds', type=int, default=1)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        parser.error('CPU is outside the available affinity mask')
    if len(set(args.sizes)) != len(args.sizes) or any(x not in (1, 16, 64) for x in args.sizes):
        parser.error('sizes must be distinct values from 1, 16 and 64 MiB')
    if len(set(args.formats)) != len(args.formats) or len(set(args.modes)) != len(args.modes):
        parser.error('formats and modes must be distinct')
    if args.warmup < 0 or args.samples < 1 or args.rounds < 1:
        parser.error('warmup must be nonnegative and samples and rounds must be positive')
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(x for x in WIRE.iterdir() if x.is_file()) + [Path(__file__), ROOT / 'bench/harness/bench_host.c']
    status = subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal'], cwd=ROOT, text=True,
                                     env={**os.environ, 'GIT_OPTIONAL_LOCKS': '0'})
    report = {
        'revision': smoke.command('git', '-C', ROOT, 'rev-parse', 'HEAD').strip(),
        'worktree_dirty': bool(status), 'started_utc': datetime.now(timezone.utc).isoformat(),
        'cpu': args.cpu, 'platform': platform.platform(), 'sizes_mib': args.sizes, 'formats': args.formats,
        'modes': args.modes, 'warmup': args.warmup, 'samples': args.samples, 'rounds': args.rounds,
        'sources_sha256': {str(f.relative_to(ROOT)): sha(f.read_bytes()) for f in files},
        'tool_versions': {name: version(*cmd) for name, cmd in {
            'gcc': ['gcc', '--version'], 'g++': ['g++', '--version'], 'rustc': ['rustc', '--version'],
            'java': ['java', '-version'], 'javac': ['javac', '-version'], 'go': ['go', 'version'],
            'zig': ['zig', 'version'], 'node': ['node', '--version'], 'python': [sys.executable, '--version'],
        }.items()},
        'cases': [],
    }
    with tempfile.TemporaryDirectory(prefix='zorn-wire-') as tmp:
        out = Path(tmp)
        commands, report['bundle'] = smoke.build(out)
        source_path, wire_path = out / 'source', out / 'wire'
        case_no = 0
        for size in args.sizes:
            source = fixtures.fixture(size * MIB)
            source_path.write_bytes(source)
            source_hash = sha(source)
            for fmt in args.formats:
                expected_wire = fixtures.wire(fmt, source)
                wire_path.write_bytes(expected_wire)
                wire_hash = sha(expected_wire)
                for mode in args.modes:
                    input_path, expected_path = (source_path, wire_path) if mode == 'encode' else (wire_path, source_path)
                    input_size = len(source) if mode == 'encode' else len(expected_wire)
                    case = {'format': fmt, 'mode': mode, 'fixture_bytes': len(source), 'wire_bytes': len(expected_wire),
                            'input_sha256': source_hash if mode == 'encode' else wire_hash,
                            'output_sha256': wire_hash if mode == 'encode' else source_hash,
                            'order': [], 'implementations': {name: [] for name in commands}}
                    names = list(commands)
                    for round_no in range(args.rounds):
                        offset = (case_no + round_no) % len(names)
                        order = names[offset:] + names[:offset]
                        if (case_no + round_no) // len(names) % 2:
                            order.reverse()
                        case['order'].append(order)
                        for label in order:
                            print(f'wire: {size} MiB {fmt} {mode} round {round_no+1} {label}', file=sys.stderr, flush=True)
                            result = smoke.sample(commands[label], fmt, mode, input_path, expected_path,
                                                  warmup=args.warmup, samples=args.samples)
                            median = statistics.median(result['ns_per_step'])
                            case['implementations'][label].append({
                                'ns_per_step': result['ns_per_step'],
                                'mib_per_second_at_median': input_size * 1e9 / median / MIB,
                                'verified_output_sha256': case['output_sha256'],
                            })
                    report['cases'].append(case)
                    case_no += 1
    json.dump(report, sys.stdout, separators=(',', ':'))
    print()


if __name__ == '__main__':
    main()
