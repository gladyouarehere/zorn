#!/usr/bin/env python3
"""Compare fresh binary trees and deterministic FASTA/reverse-complement ports."""
import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / 'benchgame_dna'
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(SRC))
import oracle
import run as common

RSS_MARKER = '__AL_PEAK_RSS_KIB__='
MIB = 1024 * 1024
TOOLS = ('gcc', 'g++', 'rustc', 'zig', 'go', 'java', 'javac', 'node', 'python3')
REFERENCE_SHA256 = {
    1: {'fasta': '0d3fe5001badd550086b9db03e3a85e02d760f0ebad369dd05a7069cd60fc5a7',
        'revcomp': '55b5fc0ff783b2de4e6bd5918384437027254e3070130526214255f826636fd8'},
    25: {'fasta': '0dfb314ce6cb2685ceb02dc3dc386b3cc2ff00198aaba90a925c3c6b4aac8a72',
         'revcomp': 'da568d7edd5d20395582ca6c870730b094aca7c5f2a321600676e2eeb6784a12'},
}


def command(*args, **kwargs):
    proc = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, **kwargs)
    if proc.returncode:
        raise RuntimeError(f"command failed ({proc.returncode}): {args}\n{proc.stdout}\n{proc.stderr}")
    return proc.stdout


def build(out, cli):
    """Compile every required implementation; failures are not skipped."""
    steady = common.steady
    host = out / 'agent-host'
    sources = [ROOT / 'runtime/src' / (name + '.c') for name in steady.HOST_SOURCES]
    providers = [ROOT / 'providers' / name for name in steady.PROVIDER_SOURCES]
    command('gcc', *steady.HOST_FLAGS, '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref',
            SRC / 'agent_host.c', *sources, *providers, '-o', host, '-pthread', '-ldl', '-lm')
    bundle = out / 'dna.albundle'
    command(cli, '--json', 'build', SRC / 'workload.al', '-o', bundle, env={**os.environ, 'CC': 'gcc'})
    manifest = json.loads((bundle / 'manifest.json').read_text())
    driver = out / 'driver.o'
    command('gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
            '-c', SRC / 'native.c', '-o', driver)
    results = {'agentlang': [host, bundle / manifest['binary']]}
    for label, compiler, source in [('C', 'gcc', 'kernels.c'), ('C++', 'g++', 'kernels.cpp')]:
        binary = out / ('native-' + label.replace('+', 'p'))
        standard = '-std=c17' if label == 'C' else '-std=c++17'
        command(compiler, standard, '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
                SRC / source, driver, '-o', binary)
        results[label] = [binary]
    rustlib = out / 'rust.a'
    command('rustc', *common.RUST_FLAGS, SRC / 'kernels.rs', '-o', rustlib)
    rust = out / 'rust'
    command('gcc', driver, rustlib, '-o', rust, '-ldl', '-lpthread', '-lm')
    results['Rust'] = [rust]
    ziglib = out / 'zig.a'
    command('zig', 'build-lib', *common.ZIG_FLAGS, '-O', 'ReleaseSafe', '-lc', '--cache-dir', out / 'zig-cache',
            f'-femit-bin={ziglib}', SRC / 'kernels.zig')
    zig = out / 'zig'
    command('gcc', driver, ziglib, '-o', zig, '-ldl', '-lpthread', '-lm')
    results['Zig'] = [zig]
    go = out / 'go'
    command('go', 'build', '-trimpath', '-buildvcs=false', '-o', go, SRC / 'bench.go',
            env={**os.environ, 'GOENV': 'off', 'GOFLAGS': '', 'GOEXPERIMENT': '', 'GOTOOLCHAIN': 'local', 'CGO_ENABLED': '0'})
    results['Go'] = [go]
    classes = out / 'classes'
    classes.mkdir()
    command('javac', '-d', classes, SRC / 'BenchDNA.java')
    for gc in ('G1GC', 'ZGC', 'SerialGC'):
        results['Java ' + gc] = ['java', '-XX:+Use' + gc, '-cp', classes, 'BenchDNA']
    results['Node.js (V8)'] = ['node', SRC / 'bench.js']
    results['Python'] = [sys.executable, '-IB', SRC / 'bench.py']
    launcher = out / 'rss'
    command('gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
            HERE / 'storage_rss.c', '-o', launcher)
    return launcher, results, {key: manifest[key] for key in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}


def file_sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def sample(launcher, cmd, operation, size, tables, fixture, iterations, expected, output):
    """Measure one process; verify every result outside the timed interval."""
    args = [str(x) for x in (launcher, *cmd, operation, size, tables, fixture, iterations)]
    start = time.perf_counter_ns()
    with output.open('wb') as sink:
        proc = subprocess.run(args, stdout=sink, stderr=subprocess.PIPE, text=True)
    wall_ns = time.perf_counter_ns() - start
    if proc.returncode:
        raise RuntimeError(f'benchmark failed ({proc.returncode}): {args}\n{proc.stderr}')
    try:
        rss = int(proc.stderr.rsplit(RSS_MARKER, 1)[1].strip())
    except (ValueError, IndexError) as error:
        raise ValueError(f'bad RSS report for {args}: {proc.stderr}') from error
    if rss <= 0 or wall_ns <= 0:
        raise ValueError(f'invalid timing/RSS for {args}')
    if operation == 0:
        checksums = output.read_text().splitlines()
        stretch = expected * 2 + 1
        expected_checksums = [str(stretch)] + [str(expected)] * (iterations + 2)
        if checksums != expected_checksums:
            raise ValueError(f'tree checksum mismatch for {args}: expected {expected_checksums[:8]}, got {checksums[:8]}')
        nodes = stretch + expected * (iterations + 1)
        return {'wall_ns': wall_ns, 'peak_rss_kib': rss, 'trees': iterations + 2,
                'short_lived_trees': iterations, 'nodes': nodes, 'stretch_checksum': stretch,
                'allocation_throughput_nodes_per_second': nodes * 1_000_000_000 / wall_ns,
                'checksum_per_tree': expected}
    actual = file_sha(output)
    if actual != expected:
        raise ValueError(f'SHA-256 mismatch for {args}: expected {expected}, got {actual}')
    return {'wall_ns': wall_ns, 'peak_rss_kib': rss, 'output_bytes': output.stat().st_size, 'sha256': actual}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--depths', type=int, nargs='+', default=list(range(12, 19)))
    parser.add_argument('--sizes', type=int, nargs='+', default=[1, 25], metavar='MIB')
    parser.add_argument('--workloads', nargs='+', choices=('trees', 'fasta', 'revcomp'),
                        default=['trees', 'fasta', 'revcomp'])
    parser.add_argument('--rounds', type=int, default=1)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0): parser.error('CPU outside available affinity mask')
    if not args.depths or len(set(args.depths)) != len(args.depths) or any(x < 12 or x > 18 for x in args.depths):
        parser.error('depths must be distinct values in 12..18')
    if not args.sizes or len(set(args.sizes)) != len(args.sizes) or any(x not in (1, 25) for x in args.sizes):
        parser.error('sizes must be distinct values of 1 or 25 MiB')
    if len(set(args.workloads)) != len(args.workloads) or args.rounds < 1:
        parser.error('workloads must be distinct and rounds positive')
    if missing := [x for x in TOOLS if not shutil.which(x)]: parser.error('missing toolchains: ' + ', '.join(missing))
    cli = Path(os.environ.get('AGENTLANG', ROOT / 'compiler/target/release/agentlang')).resolve()
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(p for p in SRC.iterdir() if p.is_file()) + [Path(__file__), HERE / 'storage_rss.c', HERE / 'test_benchgame_dna.py']
    versions = {}
    for tool in TOOLS:
        flag = 'version' if tool in ('zig', 'go') else '-version' if tool in ('java', 'javac') else '--version'
        result = subprocess.run([tool, flag], check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        versions[tool] = result.stdout.splitlines()[0]
    report = {
        'benchmark': 'Benchmarks Game trees and DNA', 'cpu': args.cpu, 'platform': platform.platform(),
        'revision': command('git', '-C', ROOT, 'rev-parse', 'HEAD').strip(),
        'worktree_dirty': bool(command('git', '-C', ROOT, 'status', '--porcelain', '--untracked-files=normal')),
        'sources_sha256': {str(p.relative_to(ROOT)): file_sha(p) for p in files},
        'rounds': args.rounds, 'cases': [], 'tool_versions': versions,
        'flags': {'c': '-std=c17 -O2', 'cpp': '-std=c++17 -O2', 'rust': common.RUST_FLAGS,
                  'zig': [*common.ZIG_FLAGS, '-O', 'ReleaseSafe'], 'java': 'selected collector; default heap'},
        'conditions_before': common.conditions(args.cpu),
    }
    with tempfile.TemporaryDirectory(prefix='al-dna-') as tmp:
        out = Path(tmp)
        launcher, commands, report['bundle'] = build(out, cli)
        tables, fixture, output = out / 'tables', out / 'fixture', out / 'output'
        tables.write_bytes(oracle.config())
        fixture.write_bytes(b'')
        cases = []
        if 'trees' in args.workloads:
            for depth in args.depths:
                cases.append(('trees', depth, 1 << (18 - depth), (1 << (depth + 1)) - 1, None))
        for size in args.sizes if {'fasta', 'revcomp'} & set(args.workloads) else []:
            original = oracle.fasta(size * MIB)
            fasta_sha = oracle.sha(original)
            if fasta_sha != REFERENCE_SHA256[size]['fasta']:
                raise ValueError(f'FASTA oracle changed for {size} MiB: {fasta_sha}')
            if 'fasta' in args.workloads:
                cases.append(('fasta', size, 1, fasta_sha, None))
            if 'revcomp' in args.workloads:
                reverse_sha = oracle.sha(oracle.revcomp(original))
                if reverse_sha != REFERENCE_SHA256[size]['revcomp']:
                    raise ValueError(f'reverse-complement oracle changed for {size} MiB: {reverse_sha}')
                cases.append(('revcomp', size, 1, reverse_sha, original))
        for case_index, (name, size, iterations, expected, data) in enumerate(cases):
            if data is not None: fixture.write_bytes(data)
            item = {'workload': name, 'size': size, 'expected': expected, 'iterations': iterations,
                    'size_unit': 'depth' if name == 'trees' else 'MiB of DNA bases',
                    'order': [], 'implementations': {label: [] for label in commands}}
            for round_number in range(args.rounds):
                order = common.rotation(list(commands), round_number + case_index)
                item['order'].append(order)
                for label in order:
                    print(f'{name} {size} round {round_number + 1}: {label}', file=sys.stderr, flush=True)
                    sample_size = size if name == 'trees' else size * MIB
                    result = sample(launcher, commands[label], ('trees', 'fasta', 'revcomp').index(name),
                                    sample_size, tables, fixture, iterations, expected, output)
                    item['implementations'][label].append(result)
            report['cases'].append(item)
    report['conditions_after'] = common.conditions(args.cpu)
    json.dump(report, sys.stdout, indent=2, sort_keys=True, allow_nan=False)
    print()


if __name__ == '__main__':
    main()
