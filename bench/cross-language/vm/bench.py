#!/usr/bin/env python3
"""Run the deterministic bytecode and expression-dispatch comparison."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from vm import programs

ROOT = HERE.parents[2]
LANGUAGES = ('Zorn', 'C', 'C++', 'Rust', 'Java', 'Go', 'Zig', 'Node.js', 'LuaJIT', 'Python')
CFLAGS = ('-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror')


def command(*args, env=None):
    p = subprocess.run([str(x) for x in args], text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    if p.returncode:
        raise RuntimeError(f'command failed ({p.returncode}): {p.args}\n{p.stdout}\n{p.stderr}')
    return p.stdout


def build(out, cli):
    sources = [ROOT / 'runtime/src' / (name + '.c') for name in
               ('guard', 'domain', 'arena', 'bytes', 'capture', 'reflect', 'json', 'platform', 'resource', 'host')]
    host = out / 'agent_host'
    command('gcc', '-std=c17', *CFLAGS, '-I', ROOT / 'runtime/include', '-I', ROOT / 'bench/ref',
            HERE / 'agent_host.c', *sources, ROOT / 'providers/event/event.c', '-o', host, '-pthread', '-ldl', '-lm')
    bundle = out / 'dispatch.zornbundle'
    command(cli, '--json', 'build', HERE / 'dispatch.zorn', '-o', bundle)
    manifest = json.loads((bundle / 'manifest.json').read_text())
    launchers = {'Zorn': [host, bundle / manifest['binary']]}
    driver = out / 'driver.o'
    command('gcc', '-std=c17', *CFLAGS, '-c', HERE / 'driver.c', '-o', driver)
    for name, cc, std in (('C', 'gcc', 'c17'), ('C++', 'g++', 'c++17')):
        obj, binary = out / (name.replace('+', 'p') + '.o'), out / name.replace('+', 'p')
        command(cc, '-std=' + std, *CFLAGS, '-c', HERE / 'kernel.c', '-o', obj)
        command('gcc', driver, obj, '-o', binary, '-lm')
        launchers[name] = [binary]
    rustlib = out / 'kernel.a'; binary = out / 'rust'
    command('rustc', '--edition=2024', '-C', 'opt-level=2', '-C', 'overflow-checks=yes',
            '-C', 'panic=abort', '--crate-type=staticlib', HERE / 'kernel.rs', '-o', rustlib)
    command('gcc', driver, rustlib, '-o', binary, '-ldl', '-lpthread', '-lm')
    launchers['Rust'] = [binary]
    classes = out / 'classes'; classes.mkdir()
    command('javac', '-d', classes, HERE / 'DispatchJava.java')
    launchers['Java'] = ['java', '-cp', classes, 'DispatchJava']
    binary = out / 'go'
    command('go', 'build', '-o', binary, HERE / 'main.go', env={**os.environ, 'GOAMD64': 'v1'})
    launchers['Go'] = [binary]
    obj, binary = out / 'zig.o', out / 'zig'
    command('zig', 'build-obj', '-O', 'ReleaseSafe', '-mcpu', 'baseline', '-fPIC', '-fcompiler-rt',
            f'-femit-bin={obj}', HERE / 'kernel.zig')
    command('gcc', driver, obj, '-o', binary, '-lm')
    launchers['Zig'] = [binary]
    launchers['Node.js'] = ['node', HERE / 'main.js']
    launchers['LuaJIT'] = ['luajit', HERE / 'main.lua']
    launchers['Python'] = [sys.executable, '-IB', HERE / 'python_vm.py']
    if tuple(launchers) != LANGUAGES:
        raise AssertionError('missing benchmark implementation')
    return launchers, {name: manifest[name] for name in ('ir_hash', 'bundle_hash', 'compiler_version', 'build')}


def expected_steps(name):
    """Counts derived from guest control-flow, rather than a second VM trace."""
    if name == 'fib':
        a, b = 0, 1
        for _ in range(17): a, b = b, a + b
        leaves = a  # F(n+1); a binary Fibonacci recursion has leaves-1 internal calls.
        return 6 + leaves * 6 + (leaves - 1) * 14
    if name == 'sieve':
        limit = 64
        primes = [p for p in range(2, limit+1) if all(p % q for q in range(2, p))]
        marks = sum((limit-p*p)//p+1 for p in primes if p*p <= limit)
        return 2 + 4*limit + 3*(limit-1) + 5*(limit-1) + 12*len(primes) + 12*marks + 7
    if name == 'sorting':
        data = programs.sort_values(); n = len(data)
        comparisons = n*(n-1)//2
        swaps = sum(data[i] > data[j] for i in range(n) for j in range(i+1, n))
        return 3*n + 4*(n+1) + 2*n + 6*(comparisons+n) + 13*comparisons + 14*swaps + 5*n + 9
    if name == 'opcodes':
        return 76
    raise ValueError(name)


def expected_ast():
    """Evaluate the same fixed tree bottom-up, independently of recursive ports."""
    values = [0]*511
    for i in range(255, 511): values[i] = i % 7 + 1
    for i in range(254, -1, -1):
        a, b = values[2*i+1], values[2*i+2]
        values[i] = a*b if i >= 127 and i % 3 == 2 else a+b if i % 2 == 0 else a-b
    return values[0]


def validate(samples, name, count):
    if not isinstance(samples, list) or len(samples) != count:
        raise ValueError('incorrect number of samples')
    registers, memory = programs.expected(name)
    for sample in samples:
        vm = sample.get('vm') if isinstance(sample, dict) else None
        if (not isinstance(vm, dict) or vm != {'registers': registers, 'memory': memory, 'steps': expected_steps(name)}
                or type(vm.get('steps')) is not int or any(type(x) is not int for x in vm['registers'] + vm['memory'])):
            raise ValueError(f'{name}: incorrect registers, memory or instruction count')
        if type(sample.get('ast')) is not int or sample['ast'] != expected_ast() or type(sample.get('ast_visits')) is not int or sample['ast_visits'] != 511:
            raise ValueError(f'{name}: incorrect AST result or visit count')
        for field in ('vm_ns', 'ast_ns'):
            if type(sample.get(field)) not in (int, float) or not 0 < sample[field] < 10**18:
                raise ValueError(f'{name}: invalid {field}')


def rotation(names, turn):
    n = len(names); offset = turn % n
    names = names[offset:] + names[:offset]
    return names if (turn // n) % 2 == 0 else list(reversed(names))


def versions():
    result = {}
    for tool, option in (('gcc','--version'), ('g++','--version'), ('rustc','--version'),
                         ('java','-version'), ('javac','-version'), ('go','version'), ('zig','version'),
                         ('node','--version'), ('luajit','-v'), ('python3','--version')):
        p = subprocess.run([tool, option], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
        result[tool] = p.stdout.splitlines()[0]
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--zorn', type=Path, default=Path(os.environ.get('ZORN', ROOT / 'compiler/target/release/zorn')))
    p.add_argument('--cpu', type=int, default=int(os.environ.get('BENCH_CPU', min(os.sched_getaffinity(0)))))
    p.add_argument('--programs', nargs='+', choices=tuple(programs.PROGRAMS), default=tuple(programs.PROGRAMS))
    p.add_argument('--warmup', type=int, default=2); p.add_argument('--samples', type=int, default=3)
    p.add_argument('--rounds', type=int, default=1)
    args = p.parse_args()
    if args.warmup < 0 or args.samples < 1 or args.rounds < 1: p.error('invalid run counts')
    if args.cpu not in os.sched_getaffinity(0): p.error('CPU is outside the available affinity mask')
    os.sched_setaffinity(0, {args.cpu})
    paths = sorted(f for f in HERE.iterdir() if f.is_file() and f.suffix in ('.py', '.zorn', '.h', '.c', '.rs', '.zig', '.go', '.java', '.js', '.lua'))
    paths.append(ROOT / 'bench/harness/bench_host.c')
    report = {'revision': command('git', '-C', ROOT, 'rev-parse', 'HEAD').strip(), 'cpu': args.cpu,
              'dirty': bool(command('git', '-C', ROOT, 'status', '--porcelain').strip()),
              'warmup': args.warmup, 'samples': args.samples, 'rounds': args.rounds,
              'tools': versions(), 'sources': {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in paths}, 'cases': []}
    with tempfile.TemporaryDirectory(prefix='zorn-vm-') as tmp:
        out = Path(tmp); commands, report['bundle'] = build(out, args.zorn.resolve())
        for case_no, name in enumerate(args.programs):
            code = programs.PROGRAMS[name]()
            fixture = out / (name + '.txt')
            fixture.write_text(str(len(code)) + '\n' + ''.join(f'{op} {arg}\n' for op,arg in code), encoding='ascii')
            case = {'program': name, 'fixture_sha256': hashlib.sha256(fixture.read_bytes()).hexdigest(),
                    'instruction_count': expected_steps(name), 'ast_result': expected_ast(), 'order': [], 'implementations': {}}
            runs = {language: [] for language in LANGUAGES}
            for round_no in range(args.rounds):
                order = rotation(list(LANGUAGES), case_no + round_no); case['order'].append(order)
                for language in order:
                    print(f'{name}: round {round_no+1} {language}', file=sys.stderr, flush=True)
                    output = command(*commands[language], fixture, args.warmup, args.samples)
                    try: samples = json.loads(output)
                    except json.JSONDecodeError as exc: raise ValueError(f'{language}: invalid JSON') from exc
                    validate(samples, name, args.warmup + args.samples)
                    runs[language].append(samples[args.warmup:])
            for language, batches in runs.items():
                samples = [sample for batch in batches for sample in batch]
                case['implementations'][language] = {'vm_median_ns': statistics.median(s['vm_ns'] for s in samples),
                                                     'ast_median_ns': statistics.median(s['ast_ns'] for s in samples), 'runs': batches}
            report['cases'].append(case)
    json.dump(report, sys.stdout, separators=(',', ':')); print()


if __name__ == '__main__': main()
