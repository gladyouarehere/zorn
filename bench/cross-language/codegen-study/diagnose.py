#!/usr/bin/env python3
import json, os, pathlib, shutil, statistics, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from rotation import balanced_order

root = pathlib.Path.cwd()
store = pathlib.Path('/io-work')
phase = sys.argv[1]
cli = store / ('zorn-' + phase)
out = pathlib.Path('/tmp/diagnose-' + phase)
out.mkdir()
archive = store / ('artifacts-' + phase)
archive.mkdir(exist_ok=True)

def run(cmd, **kwargs):
    p = subprocess.run([str(x) for x in cmd], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, **kwargs)
    if p.returncode:
        raise RuntimeError(f'{cmd} failed: {p.stderr}\n{p.stdout}')
    return p.stdout

includes = root / 'runtime/include'
sources = [root / ('runtime/src/' + s + '.c') for s in
           ['guard', 'domain', 'arena', 'bytes', 'capture', 'reflect', 'json', 'platform', 'resource', 'host']]
host = out / 'host'
run(['gcc', '-std=c17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror', '-I', includes,
     '-I', root / 'bench/ref', root / 'bench/harness/bench_host.c', *sources,
     root / 'providers/event/event.c', '-o', host, '-pthread', '-ldl', '-lm'])
settings = {'sieve': (5000, 669, 1024, 64), 'mandelbrot': (130, 232154, 8, 4)}
reports = {}
for name, (size, expected, steps, warmup) in settings.items():
    bundle = out / (name + '.zornbundle')
    env = dict(os.environ, CC='gcc')
    run([cli, '--json', 'build', root / 'bench/cross-language' / (name + '.zorn'), '-o', bundle], env=env)
    generated = (bundle / 'generated.c').read_text()
    header = (bundle / 'zorn_rt.h').read_text()
    hint_token = '__builtin_expect(!!(x), 0)'
    marker = '#ifdef ZORN_PRIVATE_OVERFLOW_BUILTINS\n# define ZORN_PRIVATE_CHECK_BIN'
    assert header.count(hint_token) == 2 and header.count(marker) == 1
    variants = {
        'shipped': header,
        'neutral_hints': header.replace(hint_token, '(x)'),
        'portable_overflow': header.replace(marker, '#undef ZORN_PRIVATE_OVERFLOW_BUILTINS\n' + marker),
    }
    binaries = {}
    for variant, hdr in variants.items():
        src = out / (name + '-' + variant)
        src.mkdir()
        (src / 'generated.c').write_text(generated)
        (src / 'zorn_rt.h').write_text(hdr)
        for cc in ['gcc', 'clang']:
            so = src / (cc + '.so')
            flags = ['-std=c17', '-O2', '-fPIC', '-shared', '-fvisibility=hidden',
                     '-fno-strict-aliasing', '-ffp-contract=off', '-Wall', '-Wextra', '-Wpedantic', '-Werror']
            run([cc, *flags, src / 'generated.c', '-o', so])
            binaries[(cc, variant)] = so
            (archive / f'{name}-{cc}-{variant}.asm').write_text(run(['objdump', '-d', '-w', '-Mintel', so]))
            if cc == 'clang':
                run(['clang', '-std=c17', '-O2', '-S', '-emit-llvm', '-fPIC', '-fvisibility=hidden',
                     '-fno-strict-aliasing', '-ffp-contract=off', src / 'generated.c', '-o',
                     archive / f'{name}-{variant}.ll'])
    (archive / f'{name}-generated.c').write_text(generated)
    labels = list(binaries)
    samples = {f'{cc} {variant}': [] for cc, variant in labels}
    for round_no in range(12):
        order = balanced_order(labels, round_no)
        for cc, variant in order:
            sample = json.loads(run([host, 'step', binaries[(cc, variant)], '--steps', steps,
                                     '--samples', 1, '--warmup', warmup, '--validate', 1, '--size', size]))
            assert sample['result'] == expected and sample['result_final'] == expected, sample
            samples[f'{cc} {variant}'].append(sample['ns_per_step'][0])
    reports[name] = {'size': size, 'expected': expected, 'steps': steps, 'warmup': warmup,
                     'samples_ns': samples, 'median_ns': {k: statistics.median(v) for k,v in samples.items()}}
    print(name, reports[name]['median_ns'], file=sys.stderr, flush=True)
(store / f'diagnose-{phase}.json').write_text(json.dumps(reports, indent=2) + '\n')
