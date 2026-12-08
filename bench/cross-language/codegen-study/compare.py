#!/usr/bin/env python3
import json, os, pathlib, statistics, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from rotation import balanced_order
root = pathlib.Path.cwd()
store = pathlib.Path('/io-work')
out = pathlib.Path('/tmp/compare')
out.mkdir()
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
settings = {'sieve': (5000, 669, 2048, 128), 'mandelbrot': (130, 232154, 8, 4)}
reports = {}
for name, (size, expected, steps, warmup) in settings.items():
    binaries = {}
    for phase in ['before', 'after']:
        for cc in ['gcc', 'clang']:
            bundle = out / (name + '-' + phase + '-' + cc + '.zornbundle')
            env = dict(os.environ, CC=cc)
            run([store / ('zorn-' + phase), '--json', 'build',
                 root / 'bench/cross-language' / (name + '.zorn'), '-o', bundle], env=env)
            manifest = json.loads((bundle / 'manifest.json').read_text())
            binaries[(phase, cc)] = bundle / manifest['binary']
    labels = list(binaries)
    samples = {f'{phase} {cc}': [] for phase, cc in labels}
    for round_no in range(24):
        order = balanced_order(labels, round_no)
        for phase, cc in order:
            sample = json.loads(run([host, 'step', binaries[(phase, cc)], '--steps', steps,
                                     '--samples', 1, '--warmup', warmup, '--validate', 1, '--size', size]))
            assert sample['result'] == expected and sample['result_final'] == expected, sample
            samples[f'{phase} {cc}'].append(sample['ns_per_step'][0])
    reports[name] = {'size': size, 'expected': expected, 'steps': steps, 'warmup': warmup,
                     'samples_ns': samples, 'median_ns': {k: statistics.median(v) for k,v in samples.items()}}
    print(name, reports[name]['median_ns'], flush=True)
(store / 'compare.json').write_text(json.dumps(reports, indent=2) + '\n')
