#!/usr/bin/env python3
"""Measure strict UTF-8 word counting and bounded HTTP request parsing."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from stream import corpus

ROOT = HERE.parents[1]
SRC = HERE / 'stream'
MIB = 1024**2
WORKLOADS = {'words': corpus.words, 'http': corpus.http}
RUNTIME = ('guard', 'domain', 'arena', 'bytes', 'reflect', 'json', 'platform', 'resource', 'host')
WARNINGS = ['-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
TOOLS = {
    'gcc': ['gcc', '--version'], 'clang': ['clang', '--version'], 'g++': ['g++', '--version'],
    'rustc': ['rustc', '--version'], 'go': ['go', 'version'], 'javac': ['javac', '-version'],
    'HotSpot': ['java', '-version'], 'Node.js/V8': ['node', '-p', 'JSON.stringify(process.versions)'],
    'Zig': ['zig', 'version'], 'LuaJIT': ['luajit', '-v'], 'Python': [sys.executable, '--version'],
    'GNU time': ['/usr/bin/time', '--version'],
}


def capture(args, *, env=None):
    completed = subprocess.run(list(map(str, args)), cwd=ROOT, env=env, text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=600)
    if completed.returncode:
        raise RuntimeError(f'{args[0]} failed ({completed.returncode})\n{completed.stdout}')
    return completed.stdout.strip()


def build(path):
    cli = os.environ.get('AGENTLANG')
    if not cli:
        raise RuntimeError('use bench/docker/run.sh to build agentlang and the language adapters')
    builds = []

    def recorded(args):
        return [str(arg).replace(cli, '$AGENTLANG').replace(str(path), '$BUILD').replace(str(ROOT), '$REPO')
                for arg in args]

    def compile(*args, env=None):
        builds.append(recorded(args))
        capture(args, env=env)

    bundle = path / 'stream.albundle'
    host = path / 'stream-host'
    runtime = ROOT / 'runtime'
    compile(cli, '--json', 'build', SRC / 'stream.alproj', '-o', bundle)
    manifest = json.loads((bundle / 'manifest.json').read_text())
    compile('gcc', '-std=c17', *WARNINGS, '-I', runtime / 'include', '-I', ROOT / 'bench/ref',
            SRC / 'agent_host.c', *(runtime / 'src' / (name + '.c') for name in RUNTIME),
            ROOT / 'providers/event/event.c', '-pthread', '-ldl', '-lm', '-o', host)
    commands = {'agentlang': [host, bundle / manifest['binary']]}
    for compiler in ('gcc', 'clang'):
        target = path / f'c-{compiler}'
        compile(compiler, '-std=c17', *WARNINGS, *(SRC / name for name in ('main.c', 'words.c', 'http.c')),
                '-o', target)
        commands[f'C ({compiler})'] = [target]
    compile('gcc', '-std=c17', *WARNINGS, '-c', SRC / 'main.c', '-o', path / 'main.o')
    compile('g++', '-std=c++17', *WARNINGS, SRC / 'words.cpp', SRC / 'http.cpp', path / 'main.o',
            '-o', path / 'cpp')
    commands['C++'] = [path / 'cpp']
    compile('rustc', '--edition=2024', '-C', 'opt-level=2', SRC / 'stream.rs', '-o', path / 'rust')
    commands['Rust'] = [path / 'rust']
    go_options = {'GOENV': 'off', 'GOFLAGS': '', 'GOEXPERIMENT': '', 'GOTOOLCHAIN': 'local', 'CGO_ENABLED': '0'}
    compile('go', 'build', '-trimpath', '-buildvcs=false', '-o', path / 'go', SRC / 'stream.go',
            env={**os.environ, **go_options})
    commands['Go'] = [path / 'go']
    compile('javac', '-d', path, SRC / 'Stream.java')
    commands['Java (HotSpot)'] = ['java', '-cp', path, 'Stream']
    commands['JavaScript (Node.js/V8)'] = ['node', SRC / 'stream.js']
    archive = path / 'stream-zig.a'
    compile('zig', 'build-lib', '-target', 'native', '-mcpu', 'baseline', '-O', 'ReleaseSafe',
            '-fPIC', '-fcompiler-rt', '-lc', f'-femit-bin={archive}', SRC / 'stream.zig')
    compile('gcc', *WARNINGS, path / 'main.o', archive, '-o', path / 'zig', '-pthread', '-lm')
    commands['Zig'] = [path / 'zig']
    commands['LuaJIT'] = ['luajit', SRC / 'stream.lua']
    commands['Python'] = [sys.executable, '-IB', SRC / 'stream.py']
    return commands, {
        'build_commands': builds, 'go_build_environment': go_options,
        'run_commands': {label: recorded(cmd) for label, cmd in commands.items()},
        'agentlang_bundle': {key: manifest[key] for key in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')},
    }


def invoke(command, workload, fixture, output, iterations, expected, *, rss_path=None, status=0):
    args = [*command, workload, fixture, iterations]
    if rss_path is not None:
        args = ['/usr/bin/time', '-q', '-f', '%M', '-o', rss_path, '--', *args]
    with output.open('wb') as stdout:
        start = time.perf_counter_ns()
        child = subprocess.run(list(map(str, args)), stdout=stdout, stderr=subprocess.PIPE,
                               stdin=subprocess.DEVNULL, timeout=900)
        wall = time.perf_counter_ns() - start
    if child.returncode != status:
        raise RuntimeError(f'{command} {workload}: expected exit {status}, got {child.returncode}\n'
                           f'{child.stderr[-4000:].decode(errors="replace")}')
    if status:
        if output.stat().st_size or child.stderr:
            raise RuntimeError(f'{command} emitted a partial result for rejected input')
        return None

    times = [int(line) for line in child.stderr.splitlines()]
    if len(times) != iterations or any(ns <= 0 for ns in times):
        raise RuntimeError(f'{command}: invalid in-process times {times}')
    output_hash = hashlib.sha256(expected).hexdigest()
    with output.open('rb') as result:
        for i in range(iterations):
            actual = hashlib.sha256(result.read(len(expected))).hexdigest()
            if actual != output_hash:
                raise RuntimeError(f'{command} {workload} iteration {i + 1}: expected {output_hash}, got {actual}')
        if result.read(1):
            raise RuntimeError(f'{command} {workload}: unexpected trailing output')
    rss = int(rss_path.read_text()) if rss_path is not None else None
    if rss is not None and rss <= 0:
        raise RuntimeError(f'{command}: invalid peak RSS {rss}')
    return {'wall_ns': wall, 'parser_ns': times, 'peak_rss_kib': rss, 'output_sha256': output_hash}


def verify(commands, fixture, output):
    results = []
    for workload, name, data, expected, status in corpus.vectors():
        fixture.write_bytes(data)
        for label, command in commands.items():
            try:
                invoke(command, workload, fixture, output, 2 if not status else 1, expected, status=status)
            except (RuntimeError, ValueError) as error:
                raise RuntimeError(f'{label} failed correctness vector {name}') from error
        results.append({'workload': workload, 'name': name, 'exit_status': status,
                        'input_sha256': hashlib.sha256(data).hexdigest(),
                        'output_sha256': hashlib.sha256(expected).hexdigest()})
    return results


def statistics_for(samples, size):
    ordered = sorted(samples)
    median = statistics.median(ordered)
    return {
        'median_ns': median, 'p95_ns': ordered[math.ceil(0.95 * len(ordered)) - 1],
        'min_ns': ordered[0], 'max_ns': ordered[-1],
        'mib_per_second_at_median': size * 1e9 / median / MIB,
    }


def read(path):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return None


def conditions(cpu, io):
    base = Path(f'/sys/devices/system/cpu/cpu{cpu}')
    power = Path('/sys/class/power_supply')
    cpuinfo = (read('/proc/cpuinfo') or '').splitlines()
    return {
        'cpu': cpu, 'affinity': sorted(os.sched_getaffinity(0)), 'platform': platform.platform(),
        'model': next((line.split(':', 1)[1].strip() for line in cpuinfo if line.startswith('model name')), None),
        'thread_siblings': read(base / 'topology/thread_siblings_list'),
        'frequency': {key: read(base / 'cpufreq' / key) for key in (
            'scaling_driver', 'scaling_governor', 'scaling_min_freq', 'scaling_max_freq',
            'scaling_cur_freq', 'energy_performance_preference')},
        'turbo_disabled': read('/sys/devices/system/cpu/intel_pstate/no_turbo'),
        'boost': read('/sys/devices/system/cpu/cpufreq/boost'),
        'power_supplies': {item.name: {k: read(item / k) for k in ('type', 'online', 'status')}
                           for item in sorted(power.glob('*'))},
        'loadavg': os.getloadavg(),
        'filesystem': capture(['stat', '-f', '-c', '%T', io]),
    }


def measure(commands, io_path, args):
    fixture, output, rss_path = (io_path / name for name in ('input', 'output', 'rss'))
    vectors = verify(commands, fixture, output)
    names = list(commands)
    cases = []
    for size in args.sizes:
        for workload in args.workloads:
            case_no = len(cases)
            data, expected = WORKLOADS[workload](size)
            fixture.write_bytes(data)
            case = {'workload': workload, 'size_bytes': size,
                    'input_sha256': hashlib.sha256(data).hexdigest(),
                    'output_sha256': hashlib.sha256(expected).hexdigest(), 'output_bytes': len(expected),
                    'cold_order': [], 'warm_order': [], 'implementations': {}}
            del data
            for name in names:
                case['implementations'][name] = {'cold_cli': {'samples': []}}
            for round_no in range(args.cold_rounds):
                offset = (case_no + round_no) % len(names)
                order = names[offset:] + names[:offset]
                case['cold_order'].append(order)
                print(f'{workload} {size} bytes, cold round {round_no + 1}/{args.cold_rounds}',
                      file=sys.stderr, flush=True)
                for name in order:
                    sample = invoke(commands[name], workload, fixture, output, 1, expected, rss_path=rss_path)
                    del sample['parser_ns']
                    case['implementations'][name]['cold_cli']['samples'].append(sample)
            offset = case_no % len(names)
            order = (names[offset:] + names[:offset])[::-1]
            case['warm_order'] = order
            for name in order:
                print(f'{workload} {size} bytes, warm {name}', file=sys.stderr, flush=True)
                result = invoke(commands[name], workload, fixture, output, args.warmup + args.samples,
                                expected, rss_path=rss_path)
                times = result.pop('parser_ns')
                result['process_wall_ns'] = result.pop('wall_ns')
                result.update(warmup_ns=times[:args.warmup], sample_ns=times[args.warmup:],
                              summary=statistics_for(times[args.warmup:], size))
                row = case['implementations'][name]
                row['warm_in_process'] = result
                cold = row['cold_cli']['samples']
                row['cold_cli']['summary'] = statistics_for([sample['wall_ns'] for sample in cold], size)
                row['cold_cli']['summary']['max_peak_rss_kib'] = max(sample['peak_rss_kib'] for sample in cold)
            cases.append(case)
    return vectors, cases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, required=True)
    parser.add_argument('--sizes', nargs='+', type=int, choices=corpus.SIZES, default=list(corpus.SIZES))
    parser.add_argument('--workloads', nargs='+', choices=WORKLOADS, default=list(WORKLOADS))
    parser.add_argument('--cold-rounds', type=int, default=11)
    parser.add_argument('--warmup', type=int, default=5)
    parser.add_argument('--samples', type=int, default=7)
    args = parser.parse_args()
    if args.cold_rounds < 1 or args.warmup < 0 or args.samples < 1:
        parser.error('require positive cold rounds and samples, and nonnegative warmup')
    if os.sched_getaffinity(0) != {args.cpu} or os.environ.get('BENCH_CPU') != str(args.cpu):
        parser.error('use the same --cpu value with bench/docker/run.sh and this command')
    io = os.environ.get('BENCH_IO_DIR')
    if io != '/io-work' or not Path(io).is_mount():
        parser.error('pass --io-dir DIR to bench/docker/run.sh')
    start_conditions = conditions(args.cpu, io)
    if start_conditions['filesystem'] == 'overlayfs':
        parser.error('use a host filesystem outside Docker OverlayFS')
    os.environ['LC_ALL'] = 'C'
    paths = sorted(f for f in SRC.iterdir() if f.is_file() and f.suffix not in ('.md',))
    paths += [Path(__file__), ROOT / 'bench/harness/bench_host.c', ROOT / 'bench/docker/Dockerfile',
              HERE / 'word_count/utf8.h']
    for library in ('http', 'textmap'):
        paths.extend(sorted(p for p in (ROOT / 'stdlib' / library).iterdir()
                            if p.suffix in ('.alproj', '.al')))
    report = {
        'revision': capture(['git', 'rev-parse', 'HEAD']),
        'worktree_dirty': bool(capture(['git', '--no-optional-locks', 'status', '--porcelain'])),
        'seed': corpus.SEED, 'started_utc': datetime.now(timezone.utc).isoformat(),
        'conditions_start': start_conditions,
        'tool_versions': {name: capture(cmd) for name, cmd in TOOLS.items()},
        'config': vars(args), 'locale': 'C',
        'runtime_environment': {name: os.environ.get(name) for name in (
            'JAVA_TOOL_OPTIONS', 'JDK_JAVA_OPTIONS', '_JAVA_OPTIONS',
            'NODE_OPTIONS', 'GOGC', 'GOMAXPROCS', 'LUA_PATH', 'LUA_CPATH')},
        'buffering': 'one whole binary input and a fresh complete in-memory output per iteration',
        'source_sha256': {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in paths},
    }
    with tempfile.TemporaryDirectory(prefix='stream-build-') as build_tmp, \
         tempfile.TemporaryDirectory(prefix='stream-io-', dir=io) as io_tmp:
        commands, report['build'] = build(Path(build_tmp))
        report['correctness_vectors'], report['cases'] = measure(commands, Path(io_tmp), args)
    report['conditions_end'] = conditions(args.cpu, io)
    json.dump(report, sys.stdout, indent=2)
    print()


if __name__ == '__main__':
    main()
