#!/usr/bin/env python3
"""Compare Thompson-NFA/DFA regex matchers and a source lexer across languages."""
import argparse
import hashlib
import importlib.util
import json
import os
import platform
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / 'regex_lexer'
sys.path.insert(0, str(HERE))
import run as common

# Loaded under its own name: other suites also have an `oracle` module, and
# unittest discovery imports every suite into one process.
_spec = importlib.util.spec_from_file_location('regex_lexer_oracle', SRC / 'oracle.py')
oracle = importlib.util.module_from_spec(_spec)
sys.modules['regex_lexer_oracle'] = oracle
_spec.loader.exec_module(oracle)

RSS_MARKER = '__ZORN_PEAK_RSS_KIB__='
MIB = 1024 * 1024
TOOLS = ('gcc', 'g++', 'rustc', 'zig', 'go', 'java', 'javac', 'node', 'python3')
PURE = ('Zorn', 'C', 'C++', 'Rust', 'Zig', 'Go', 'Java', 'Node.js (V8)', 'Python')
CONTROLS = ('C POSIX regex', 'C++ std::regex', 'Go regexp', 'Java java.util.regex', 'Node.js RegExp', 'Python re')
STRICT = ('-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror')
GO_ENV = {'GOENV': 'off', 'GOFLAGS': '', 'GOEXPERIMENT': '', 'GOTOOLCHAIN': 'local', 'CGO_ENABLED': '0'}
# SHA-256 of the generated fixtures; a change in a generator must be deliberate.
FIXTURE_SHA256 = {
    ('log', 1): 'cd4fb137d5f5cbb6df0aea4c4e269daac516bb41b48319d47d2b7365adc9d03a',
    ('log', 10): 'f5dd282081759cb15f9bed514d323c15e2afccf73e72f7646e1c624f9cfb9a77',
    ('source', 1): '45a68bc3e3b067214177644e6809c1c7485313a744f749c2953203a8649d6238',
    ('source', 10): '52c592ea739cef4eef994afce60415167a36663fb01d130c727a35557a158061',
}


def command(*args, **kwargs):
    proc = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, **kwargs)
    if proc.returncode:
        raise RuntimeError(f"command failed ({proc.returncode}): {args}\n{proc.stdout}\n{proc.stderr}")
    return proc.stdout


def build(out, cli, labels=PURE + CONTROLS):
    """Compile the selected implementations; failures are not skipped."""
    pure, controls = {}, {}
    steady = common.steady
    go_env = {**os.environ, **GO_ENV}
    if 'Zorn' in labels:
        host = out / 'agent-host'
        sources = [ROOT / 'runtime/src' / (name + '.c') for name in steady.HOST_SOURCES]
        providers = [ROOT / 'providers' / name for name in steady.PROVIDER_SOURCES]
        command('gcc', *steady.HOST_FLAGS, '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref',
                SRC / 'agent_host.c', *sources, *providers, '-o', host, '-pthread', '-ldl', '-lm')
        bundle = out / 'regex-lexer.zornbundle'
        command(cli, '--json', 'build', SRC / 'workload.zorn', '-o', bundle, env={**os.environ, 'CC': 'gcc'})
        manifest = json.loads((bundle / 'manifest.json').read_text())
        pure['Zorn'] = [host, bundle / manifest['binary']]
        bundle_info = {key: manifest[key] for key in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}
    else:
        bundle_info = None
    driver = out / 'driver.o'
    if {'C', 'C++', 'Rust', 'Zig'} & set(labels):
        command('gcc', '-std=c17', *STRICT, '-c', SRC / 'native.c', '-o', driver)
    if 'C' in labels:
        pure['C'] = [out / 'native-c']
        command('gcc', '-std=c17', *STRICT, SRC / 'kernels.c', driver, '-o', pure['C'][0])
    if 'C++' in labels:
        pure['C++'] = [out / 'native-cpp']
        command('g++', '-std=c++17', *STRICT, SRC / 'kernels.cpp', driver, '-o', pure['C++'][0])
    if 'Rust' in labels:
        command('rustc', *common.RUST_FLAGS, SRC / 'kernels.rs', '-o', out / 'rust.a')
        pure['Rust'] = [out / 'native-rust']
        command('gcc', driver, out / 'rust.a', '-o', pure['Rust'][0], '-ldl', '-lpthread', '-lm')
    if 'Zig' in labels:
        command('zig', 'build-lib', *common.ZIG_FLAGS, '-O', 'ReleaseSafe', '-lc', '--cache-dir', out / 'zig-cache',
                f'-femit-bin={out / "zig.a"}', SRC / 'kernels.zig')
        pure['Zig'] = [out / 'native-zig']
        command('gcc', driver, out / 'zig.a', '-o', pure['Zig'][0], '-ldl', '-lpthread', '-lm')
    if 'Go' in labels:
        pure['Go'] = [out / 'go-pure']
        command('go', 'build', '-trimpath', '-buildvcs=false', '-o', pure['Go'][0], SRC / 'bench.go', env=go_env)
    classes = out / 'classes'
    if 'Java' in labels or 'Java java.util.regex' in labels:
        classes.mkdir()
        command('javac', '-d', classes, SRC / 'RegexLexer.java', SRC / 'ControlRegex.java')
    if 'Java' in labels:
        pure['Java'] = ['java', '-cp', classes, 'RegexLexer']
    if 'Node.js (V8)' in labels:
        pure['Node.js (V8)'] = ['node', SRC / 'bench.js']
    if 'Python' in labels:
        pure['Python'] = [sys.executable, '-IB', SRC / 'bench.py']
    if 'C POSIX regex' in labels:
        controls['C POSIX regex'] = [out / 'control-posix']
        command('gcc', '-std=c17', *STRICT, SRC / 'control_posix.c', '-o', controls['C POSIX regex'][0])
    if 'C++ std::regex' in labels:
        controls['C++ std::regex'] = [out / 'control-cpp']
        command('g++', '-std=c++17', *STRICT, SRC / 'control_std.cpp', '-o', controls['C++ std::regex'][0])
    if 'Go regexp' in labels:
        controls['Go regexp'] = [out / 'control-go']
        command('go', 'build', '-trimpath', '-buildvcs=false', '-o', controls['Go regexp'][0],
                SRC / 'control.go', env=go_env)
    if 'Java java.util.regex' in labels:
        controls['Java java.util.regex'] = ['java', '-cp', classes, 'ControlRegex']
    if 'Node.js RegExp' in labels:
        controls['Node.js RegExp'] = ['node', SRC / 'control.js']
    if 'Python re' in labels:
        controls['Python re'] = [sys.executable, '-IB', SRC / 'control.py']
    launcher = out / 'rss'
    command('gcc', '-std=c17', *STRICT, HERE / 'storage_rss.c', '-o', launcher)
    return launcher, pure, controls, bundle_info


def file_sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def run_process(launcher, cmd, args, timeout=None):
    """Run one process in its own session; returns (stdout, wall_ns, rss) or None on timeout."""
    argv = [str(x) for x in (launcher, *cmd, *args)]
    start = time.perf_counter_ns()
    proc = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                            start_new_session=True)
    try:
        stdout, stderr = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.communicate()
        return None
    wall_ns = time.perf_counter_ns() - start
    if proc.returncode:
        raise RuntimeError(f'benchmark failed ({proc.returncode}): {argv}\n{stderr}')
    try:
        rss = int(stderr.rsplit(RSS_MARKER, 1)[1].strip())
    except (ValueError, IndexError) as error:
        raise ValueError(f'bad RSS report for {argv}: {stderr}') from error
    if rss <= 0 or wall_ns <= 0:
        raise ValueError(f'invalid timing/RSS for {argv}')
    return stdout, wall_ns, rss


def parse(stdout, argv):
    fields = stdout.split()
    if not fields or stdout.count('\n') != 1 or not stdout.endswith('\n'):
        raise ValueError(f'malformed output for {argv}: {stdout!r}')
    head, ns = fields[:-1], fields[-1]
    try:
        values = tuple(x if x in ('ok', 'error') else int(x) for x in head)
        ns = int(ns)
    except ValueError as error:
        raise ValueError(f'malformed output for {argv}: {stdout!r}') from error
    if ns <= 0 or any(isinstance(x, int) and x < 0 for x in values):
        raise ValueError(f'malformed output for {argv}: {stdout!r}')
    return values, ns


def sample(launcher, cmd, args, expected, size, timeout=None):
    """Measure one process; the result must equal `expected` exactly.

    expected is (lines, matched, linesum, work) for regex runs, or the oracle's
    lexer tuple. Returns None only if `timeout` elapsed.
    """
    done = run_process(launcher, cmd, args, timeout)
    if done is None:
        return None
    stdout, wall_ns, rss = done
    values, ns = parse(stdout, [*cmd, *args])
    if expected[0] == 'ok':
        want = ('ok', expected[1], expected[2], *expected[3])
    elif expected[0] == 'error':
        want = ('error', expected[1])
    else:
        want = tuple(expected)
    if values != want:
        raise ValueError(f'result mismatch for {[*cmd, *args]}: expected {want}, got {values}')
    result = {'wall_ns': wall_ns, 'peak_rss_kib': rss, 'kernel_ns': ns,
              'kernel_mib_per_second': size / MIB * 1e9 / ns}
    if want[0] == 'ok':
        result.update(tokens=want[1], token_hash=want[2], kind_counts=list(want[3:]))
    elif want[0] == 'error':
        result['error_offset'] = want[1]
    else:
        result.update(lines=want[0], matched=want[1], linesum=want[2], work=want[3])
    return result


def regex_cases(sizes, path_kib, patterns):
    """(name, fixture kind, size label, data, pattern) for every selected regex case."""
    cases = []
    for size in sizes:
        log = None
        for name in patterns:
            pattern, kind = oracle.PATTERNS[name]
            if kind == 'log':
                if log is None:
                    log = oracle.log_fixture(size * MIB)
                    check_fixture('log', size, log)
                cases.append((name, kind, f'{size} MiB', log, pattern))
    for kib in path_kib:
        data = oracle.pathological_fixture(kib * 1024)
        for name in patterns:
            pattern, kind = oracle.PATTERNS[name]
            if kind == 'pathological':
                cases.append((name, kind, f'{kib} KiB', data, pattern))
    return cases


def check_fixture(kind, size, data):
    pinned = FIXTURE_SHA256.get((kind, size))
    if pinned is not None and oracle.sha(data) != pinned:
        raise ValueError(f'{kind} fixture changed for {size} MiB: {oracle.sha(data)}')


def regex_expected(name, kind, data, pattern):
    """Oracle results, cross-checked by Python re and, for pathological input, by block."""
    lines, matched, linesum, steps, states = oracle.regex_expected(pattern, data)
    if kind == 'log':
        reference = oracle.regex_reference(pattern, data)
        if reference != (lines, matched, linesum):
            raise ValueError(f'oracle disagrees with Python re for {name}: {reference}')
    else:
        block = oracle.regex_expected(pattern, oracle.PATHOLOGICAL_BLOCK)
        blocks = len(data) // len(oracle.PATHOLOGICAL_BLOCK)
        if (lines, matched, steps, states) != (16 * blocks, block[1] * blocks, block[3] * blocks, block[4]):
            raise ValueError(f'pathological work is not linear in the block count for {name}')
    if steps > oracle.range_states(pattern) * len(data):
        raise ValueError(f'step count exceeds the linear bound for {name}')
    return (lines, matched, linesum, steps), (lines, matched, linesum, states), (lines, matched, linesum, 0)


def tool_versions():
    versions = {}
    for tool in TOOLS:
        flag = 'version' if tool in ('zig', 'go') else '-version' if tool in ('java', 'javac') else '--version'
        result = subprocess.run([tool, flag], check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        versions[tool] = result.stdout.splitlines()[0]
    return versions


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument('--sizes', type=int, nargs='+', default=[10], metavar='MIB',
                        help='request log and source sizes in MiB (1..64)')
    parser.add_argument('--pathological-kib', type=int, nargs='+', default=[256, 1024], metavar='KIB')
    parser.add_argument('--workloads', nargs='+', choices=('regex', 'lexer'), default=['regex', 'lexer'])
    parser.add_argument('--patterns', nargs='+', choices=tuple(oracle.PATTERNS), default=list(oracle.PATTERNS))
    parser.add_argument('--modes', nargs='+', choices=('nfa', 'dfa'), default=['nfa', 'dfa'])
    parser.add_argument('--no-controls', action='store_true', help='skip the standard-library regex engines')
    parser.add_argument('--control-timeout', type=float, default=10.0, metavar='SECONDS')
    parser.add_argument('--rounds', type=int, default=1)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0): parser.error('CPU outside available affinity mask')
    for name, values in (('sizes', args.sizes), ('pathological sizes', args.pathological_kib),
                         ('workloads', args.workloads), ('patterns', args.patterns), ('modes', args.modes)):
        if len(set(values)) != len(values): parser.error(f'{name} must be distinct')
    if any(x < 1 or x > 64 for x in args.sizes): parser.error('sizes must be in 1..64 MiB')
    if any(x < 1 or x > 65536 for x in args.pathological_kib): parser.error('pathological sizes must be in 1..65536 KiB')
    if args.rounds < 1 or args.control_timeout <= 0: parser.error('rounds and the control timeout must be positive')
    if missing := [x for x in TOOLS if not shutil.which(x)]: parser.error('missing toolchains: ' + ', '.join(missing))
    cli = Path(os.environ.get('ZORN', ROOT / 'compiler/target/release/zorn')).resolve()
    os.sched_setaffinity(0, {args.cpu})
    files = sorted(p for p in SRC.iterdir() if p.is_file()) + [Path(__file__), HERE / 'storage_rss.c',
                                                               HERE / 'test_regex_lexer.py']
    report = {
        'benchmark': 'regex state machines and source lexer', 'cpu': args.cpu, 'platform': platform.platform(),
        'revision': command('git', '-C', ROOT, 'rev-parse', 'HEAD').strip(),
        'worktree_dirty': bool(command('git', '-C', ROOT, 'status', '--porcelain', '--untracked-files=normal')),
        'sources_sha256': {str(p.relative_to(ROOT)): file_sha(p) for p in files},
        'rounds': args.rounds, 'control_timeout_s': args.control_timeout, 'cases': [],
        'tool_versions': tool_versions(),
        'flags': {'c': '-std=c17 -O2', 'cpp': '-std=c++17 -O2', 'rust': common.RUST_FLAGS,
                  'zig': [*common.ZIG_FLAGS, '-O', 'ReleaseSafe'], 'go': GO_ENV,
                  'java': 'HotSpot defaults (G1, tiered JIT)'},
        'conditions_before': common.conditions(args.cpu),
    }
    with tempfile.TemporaryDirectory(prefix='zorn-regex-lexer-') as tmp:
        out = Path(tmp)
        labels = PURE + (() if args.no_controls else CONTROLS)
        launcher, pure, controls, report['bundle'] = build(out, cli, labels)
        program, pattern_file, fixture = out / 'program', out / 'pattern', out / 'fixture'
        cases = []
        if 'regex' in args.workloads:
            for name, kind, size_label, data, pattern in regex_cases(args.sizes, args.pathological_kib, args.patterns):
                nfa, dfa, control = regex_expected(name, kind, data, pattern)
                runs = {}
                for mode, expected in (('nfa', nfa), ('dfa', dfa)):
                    if mode in args.modes:
                        runs.update({f'{label} {mode}': (pure[label], [mode, program, fixture], expected, None)
                                     for label in pure})
                timeout = args.control_timeout if kind == 'pathological' else None
                runs.update({label: (cmd, [pattern_file, fixture], control, timeout) for label, cmd in controls.items()})
                cases.append(({'workload': 'regex', 'pattern_name': name, 'pattern': pattern.decode(),
                               'input': kind, 'size': size_label, 'input_bytes': len(data),
                               'input_sha256': oracle.sha(data), 'nfa_instructions': len(oracle.compile_regex(pattern)[0]),
                               'expected': {'lines': nfa[0], 'matched': nfa[1], 'linesum': nfa[2],
                                            'nfa_steps': nfa[3], 'dfa_states': dfa[3]}},
                              data, oracle.program(pattern), pattern, runs))
        if 'lexer' in args.workloads:
            for size in args.sizes:
                data = oracle.source_fixture(size * MIB)
                check_fixture('source', size, data)
                expected = oracle.lex_expected(data)
                if expected[0] != 'ok':
                    raise ValueError(f'generated source does not lex: {expected}')
                runs = {label: (pure[label], ['lex', program, fixture], expected, None) for label in pure}
                cases.append(({'workload': 'lexer', 'size': f'{size} MiB', 'input_bytes': len(data),
                               'input_sha256': oracle.sha(data),
                               'expected': {'tokens': expected[1], 'token_hash': expected[2],
                                            'kind_counts': expected[3]}},
                              data, b'', b'', runs))
        for case_index, (item, data, prog, pattern, runs) in enumerate(cases):
            fixture.write_bytes(data)
            program.write_bytes(prog)
            pattern_file.write_bytes(pattern)
            item.update(order=[], implementations={label: [] for label in runs})
            for round_number in range(args.rounds):
                order = common.rotation(list(runs), round_number + case_index)
                item['order'].append(order)
                for label in order:
                    print(f"{item['workload']} {item.get('pattern_name', '')} {item['size']} "
                          f"round {round_number + 1}: {label}", file=sys.stderr, flush=True)
                    cmd, cmd_args, expected, timeout = runs[label]
                    result = sample(launcher, cmd, cmd_args, expected, len(data), timeout)
                    if result is None:
                        result = {'timed_out': True, 'timeout_s': timeout}
                    item['implementations'][label].append(result)
            report['cases'].append(item)
    report['conditions_after'] = common.conditions(args.cpu)
    json.dump(report, sys.stdout, indent=2, sort_keys=True, allow_nan=False)
    print()


if __name__ == '__main__':
    main()
