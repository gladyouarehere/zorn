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
    add = ('    ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, add, +, \\\n'
           '        (b > 0 && a > (MAX) - b) || (b < 0 && a < (MIN) - b)) \\\n')
    sub = ('    ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, sub, -, \\\n'
           '        (b > 0 && a < (MIN) + b) || (b < 0 && a > (MAX) + b)) \\\n')
    add_direct = ('    ZORN_PRIVATE_INLINE T zorn_add_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \\\n'
                  '        if (ZORN_PRIVATE_UNLIKELY((b > 0 && a > (MAX) - b) || (b < 0 && a < (MIN) - b))) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \\\n'
                  '        return (T)(a + b); \\\n'
                  '    } \\\n')
    sub_direct = ('    ZORN_PRIVATE_INLINE T zorn_sub_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \\\n'
                  '        if (ZORN_PRIVATE_UNLIKELY((b > 0 && a < (MIN) + b) || (b < 0 && a > (MAX) + b))) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \\\n'
                  '        return (T)(a - b); \\\n'
                  '    } \\\n')
    assert header.count(add) == 1 and header.count(sub) == 1
    variants = {
        'shipped': header,
        'direct_signed_add': header.replace(add, add_direct),
        'direct_signed_sub': header.replace(sub, sub_direct),
        'direct_signed_both': header.replace(add, add_direct).replace(sub, sub_direct),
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
    for round_no in range(20):
        order = balanced_order(labels, round_no)
        for cc, variant in order:
            sample = json.loads(run([host, 'step', binaries[(cc, variant)], '--steps', steps,
                                     '--samples', 1, '--warmup', warmup, '--validate', 1, '--size', size]))
            assert sample['result'] == expected and sample['result_final'] == expected, sample
            samples[f'{cc} {variant}'].append(sample['ns_per_step'][0])
    reports[name] = {'size': size, 'expected': expected, 'steps': steps, 'warmup': warmup,
                     'samples_ns': samples, 'median_ns': {k: statistics.median(v) for k,v in samples.items()}}
    print(name, reports[name]['median_ns'], file=sys.stderr, flush=True)
(store / f'diagnose-helpers-{phase}.json').write_text(json.dumps(reports, indent=2) + '\n')
