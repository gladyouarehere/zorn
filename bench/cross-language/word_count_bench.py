#!/usr/bin/env python3
"""Compare cold file-to-frequency CLI runs on multilingual UTF-8 corpora."""
import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / 'word_count'
MIB = 1024 * 1024
CASES = {1: 10_000, 10: 100_000, 100: 250_000}
PREFIXES = ('café', 'λ', '東京', 'мир', 'مرحبا', 'नमस्ते', 'mañana', '🍀', '𐐷', 'a\u0301', 'plain')
SPACE_POINTS = (*range(9, 14), 32, 0x85, 0xa0, 0x1680, *range(0x2000, 0x200b),
                0x2028, 0x2029, 0x202f, 0x205f, 0x3000)
SEPARATORS = [chr(c).encode('utf-8') for c in SPACE_POINTS]
MARKER = b'__WORD_COUNT_MEASURE__='


def digest(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def fixture(path, oracle, size, unique):
    """Produce exact bytes and derive counts from construction, not a scanner."""
    # Four alphabetic base-26 characters make every generated word distinct.
    def suffix(i):
        return ''.join(chr(97 + (i // place) % 26) for place in (17576, 676, 26, 1))

    words = [(PREFIXES[i % len(PREFIXES)] + suffix(i)).encode('utf-8') for i in range(unique)]
    records = [word + SEPARATORS[i % len(SEPARATORS)] for i, word in enumerate(words)]
    block = b''.join(records)
    cycles, remainder = divmod(size, len(block))
    if not cycles:
        raise ValueError('size does not fit every unique word')
    partial = 0
    with open(path, 'wb') as f:
        for _ in range(cycles):
            f.write(block)
        for record in records:
            if len(record) > remainder:
                break
            f.write(record)
            remainder -= len(record)
            partial += 1
        f.write(b' ' * remainder)
    with open(oracle, 'wb') as out:
        for i in sorted(range(unique), key=words.__getitem__):
            out.write(words[i] + b'\t' + str(cycles + (i < partial)).encode('ascii') + b'\n')
    if path.stat().st_size != size:
        raise AssertionError('fixture byte length mismatch')
    return {'size_bytes': size, 'unique_words': unique, 'tokens': cycles * unique + partial,
            'input_sha256': digest(path), 'output_sha256': digest(oracle)}


def run_checked(*args, env=None):
    result = subprocess.run([str(x) for x in args], capture_output=True, text=True, env=env)
    if result.returncode:
        raise RuntimeError(f'command failed: {args}\n{result.stdout}\n{result.stderr}')
    return result.stdout.strip()


def build(out, cli):
    env = {**os.environ, 'CC': 'gcc'}
    runtime = out / 'runtime'
    run_checked('make', '-C', ROOT / 'runtime', f'BUILD={runtime}', 'CC=gcc', 'all', env=env)
    env.update({'AGENTLANG_HOST': str(runtime / 'agentlang-host'), 'AGENTLANG_RUNTIME_DIR': str(out / 'rt')})
    bundle = out / 'word-count.albundle'
    run_checked(cli, '--json', 'build', ROOT / 'examples/word-count/word-count.alproj', '-o', bundle, env=env)
    commands = {'agentlang': [cli, 'run', bundle, '--', 'input.txt']}
    common = ['-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
    run_checked('gcc', '-std=c17', *common, SRC / 'count.c', '-o', out / 'c')
    run_checked('g++', '-std=c++17', *common, SRC / 'count.cpp', '-o', out / 'cpp')
    run_checked('rustc', '--edition=2021', '-C', 'opt-level=2', SRC / 'count.rs', '-o', out / 'rust')
    go_env = {**env, 'GOENV': 'off', 'GOFLAGS': '', 'GOEXPERIMENT': '', 'GOTOOLCHAIN': 'local', 'CGO_ENABLED': '0'}
    run_checked('go', 'build', '-trimpath', '-buildvcs=false', '-o', out / 'go', SRC / 'count.go', env=go_env)
    classes = out / 'java'
    classes.mkdir()
    run_checked('javac', '-d', classes, SRC / 'Count.java')
    run_checked('gcc', '-std=c17', *common, SRC / 'measure.c', '-pthread', '-o', out / 'measure')
    commands.update({'GNU wc/sort': ['bash', SRC / 'pipeline.sh'], 'C': [out / 'c'], 'C++': [out / 'cpp'],
                     'Rust': [out / 'rust'], 'Go': [out / 'go'], 'Java': ['java', '-cp', classes, 'Count'],
                     'Node.js': ['node', SRC / 'count.js'], 'Python': [sys.executable, '-IB', SRC / 'count.py']})
    return commands, out / 'measure', env


def command_for(label, command, work):
    if label == 'agentlang':
        return command
    if label == 'GNU wc/sort':
        return [*command, work / 'input.txt', work / 'tokens.txt', work / 'token-count.txt']
    return [*command, work / 'input.txt']


def sample(label, command, launcher, work, env, expected_hash, tokens=None, timeout=3600):
    env = {**env, 'AGENTLANG_FILES_ROOT': str(work), 'TMPDIR': str(work)}
    cmd = [str(x) for x in (launcher, *command_for(label, command, work))]
    stdout, stderr = work / 'output.txt', work / 'stderr.txt'
    with open(stdout, 'wb') as output, open(stderr, 'wb') as errors:
        process = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=output, stderr=errors,
                                   env=env, start_new_session=True)
        try:
            process.wait(timeout=timeout)
        except BaseException:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
            raise
    err = stderr.read_bytes()
    if MARKER not in err:
        raise RuntimeError(f'{label}: missing measurement; exit {process.returncode}: {err[-4000:]!r}')
    detail, measurement = err.rsplit(MARKER, 1)
    if process.returncode or detail.strip():
        raise RuntimeError(f'{label}: exit {process.returncode}: {detail[-4000:]!r}')
    result = json.loads(measurement)
    if result['wall_ns'] <= 0 or result['wait4_peak_rss_kib'] <= 0:
        raise ValueError(f'{label}: invalid measurement: {result}')
    actual = digest(stdout)
    if actual != expected_hash:
        raise ValueError(f'{label}: output SHA-256 mismatch: expected {expected_hash}, got {actual}')
    if label == 'GNU wc/sort' and tokens is not None:
        actual_count = int((work / 'token-count.txt').read_text().strip())
        if actual_count != tokens:
            raise ValueError(f'{label}: wc token count mismatch: {actual_count} != {tokens}')
    result['output_sha256'] = actual
    return result


def version(*command):
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
    return result.stdout.splitlines()[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--sizes', type=int, nargs='+', choices=tuple(CASES), default=list(CASES), metavar='MIB')
    parser.add_argument('--rounds', type=int, default=9,
                        help='fresh runs per implementation; multiples of 9 balance execution positions')
    parser.add_argument('--agentlang', type=Path, default=Path(os.environ.get(
        'AGENTLANG', ROOT / 'compiler/target/release/agentlang')))
    args = parser.parse_args()
    if args.rounds < 1 or len(set(args.sizes)) != len(args.sizes):
        parser.error('rounds must be positive and sizes must be distinct')
    if args.cpu not in os.sched_getaffinity(0):
        parser.error('CPU is outside the available affinity mask')
    io_dir = os.environ.get('BENCH_IO_DIR')
    if not io_dir or not Path(io_dir).is_dir():
        parser.error('BENCH_IO_DIR is required; run through bench/docker/run.sh --io-dir DIR')
    os.sched_setaffinity(0, {args.cpu})
    sources = sorted(p for p in SRC.iterdir() if p.is_file()) + [
        Path(__file__), ROOT / 'examples/word-count/word-count.al',
        ROOT / 'examples/word-count/word-count.alproj', ROOT / 'stdlib/textmap/counts.alproj',
        ROOT / 'stdlib/textmap/map.al', ROOT / 'bench/docker/Dockerfile', ROOT / 'bench/docker/run.sh']
    report = {'revision': run_checked('git', '-C', ROOT, 'rev-parse', 'HEAD'),
              'worktree_dirty': bool(run_checked('git', '-C', ROOT, 'status', '--porcelain', '--untracked-files=normal')),
              'started_utc': datetime.now(timezone.utc).isoformat(), 'cpu': args.cpu,
              'platform': platform.platform(), 'filesystem': run_checked('stat', '-f', '-c', '%T', io_dir),
              'cpu_model': next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                                 if line.startswith('model name')), 'unknown'),
              'rounds': args.rounds, 'balanced_rotation': args.rounds % 9 == 0, 'sizes_mib': args.sizes,
              'sources_sha256': {str(p.relative_to(ROOT)): digest(p) for p in sources},
              'versions': {name: version(*cmd) for name, cmd in {
                  'gcc': ['gcc', '--version'], 'g++': ['g++', '--version'], 'rustc': ['rustc', '--version'],
                  'go': ['go', 'version'], 'java': ['java', '-version'], 'node': ['node', '--version'],
                  'python': [sys.executable, '--version'], 'gawk': ['gawk', '--version'],
                  'sort': ['sort', '--version'], 'wc': ['wc', '--version'],
                  'iconv': ['iconv', '--version'], 'sed': ['sed', '--version'],
                  'uniq': ['uniq', '--version']}.items()}, 'cases': []}
    with tempfile.TemporaryDirectory(prefix='al-word-build-') as build_dir, \
         tempfile.TemporaryDirectory(prefix='al-word-io-', dir=io_dir) as io_work:
        out, work = Path(build_dir), Path(io_work)
        commands, launcher, env = build(out, args.agentlang.resolve())
        report['agentlang_binary_sha256'] = digest(args.agentlang.resolve())
        report['agentlang_bundle'] = json.loads((out / 'word-count.albundle' / 'manifest.json').read_text())
        names = list(commands)
        for size in args.sizes:
            case = fixture(work / 'input.txt', work / 'oracle.txt', size * MIB, CASES[size])
            case.update({'order': [], 'implementations': {name: [] for name in names}})
            for round_no in range(args.rounds):
                offset = round_no % len(names)
                order = names[offset:] + names[:offset]
                if round_no // len(names) % 2:
                    order.reverse()
                case['order'].append(order)
                for name in order:
                    print(f'word-count: {size} MiB round {round_no + 1} {name}', file=sys.stderr, flush=True)
                    result = sample(name, commands[name], launcher, work, env, case['output_sha256'], case['tokens'])
                    result['mib_per_second'] = size * 1e9 / result['wall_ns']
                    case['implementations'][name].append(result)
            case['median_wall_ns'] = {name: statistics.median(x['wall_ns'] for x in samples)
                                      for name, samples in case['implementations'].items()}
            report['cases'].append(case)
    json.dump(report, sys.stdout, indent=2, sort_keys=True)
    print()


if __name__ == '__main__':
    main()
