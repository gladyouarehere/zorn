#!/usr/bin/env python3
"""Attribute the cost of the owned String built by the Zorn text validate step.

Runs the real text cell (bench/cross-language/text/workload.zorn, operation
validate) and labelled diagnostic controls on 4 KiB and 256 KiB ASCII and
multilingual inputs, valid and with a malformed final byte. Each variant is a
separate process; input I/O and building happen before the timer. Every result
must match the independent oracle in fixtures.py.

  fresh          the real cell: a new String grown from capacity 0 each step.
                 This is the end-to-end result.
  fresh-timed    the real cell, with each domain growth and destroy call timed
                 inside the same invocation.
  retained       diagnostic: the real cell, but the host keeps the buffer the
                 step destroys and returns it on the next growth from capacity
                 0. The output is the same; the domain keeps one more block
                 between steps, as a String held in state would.
  validate-only  diagnostic: zorn_utf8_valid_prefix on the input, no String.
  copy-only      diagnostic: zorn_string_push_raw into a retained, cleared
                 buffer, no validation (valid inputs only).
  copy-fresh     diagnostic: one exact-size domain allocation, the same copy
                 into its untouched pages and its destruction, allocation and
                 destroy timed in the same invocation; no validation (valid
                 inputs only). It isolates first-touch copying, not the
                 growth schedule.
  C++            native control (text.cpp validate: validation and an owned
                 std::string), to detect machine drift between rounds.
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import agent
import fixtures

SIZES = (4096, 256 * 1024)
ZORN_MODES = ('fresh', 'fresh-timed', 'retained', 'validate-only', 'copy-only', 'copy-fresh')
TIMED = ('fresh-timed', 'copy-fresh')
UNVALIDATED = ('copy-only', 'copy-fresh')
NATIVE = 'C++'
# The native control's per-round medians must stay within this ratio for a conclusive result.
STABLE_RATIO = 1.10


def build(out, cli):
    host, binary = agent.build(out, cli)
    cpp = out / 'text-cpp'
    subprocess.run(['g++', '-std=c++17', '-O2', '-Wall', '-Wextra', '-Wpedantic', '-Werror',
                    '-o', str(cpp), str(HERE / 'text.cpp')], check=True)
    return host, binary, cpp


def cases():
    for size in SIZES:
        for alphabet in ('ascii', 'multilingual'):
            valid = fixtures.corpus('text', size, alphabet == 'multilingual')
            for condition in ('valid', 'malformed'):
                data = valid if condition == 'valid' else fixtures.malformed(valid)
                yield {'size_bytes': size, 'alphabet': alphabet, 'input': condition}, data


def variants(condition):
    """The copy controls never validate, so they only stand for the valid path's copy."""
    names = [m for m in ZORN_MODES if condition == 'valid' or m not in UNVALIDATED]
    return names + [NATIVE]


def check(result, samples, expected, mode):
    """Reject a result whose checksum, sample count or counters are inconsistent."""
    actual = result.get('accepted'), result.get('checksum')
    if actual != expected:
        raise ValueError(f'{mode}: oracle mismatch: expected {expected}, got {actual}')
    ns = result.get('ns_per_step')
    if not isinstance(ns, list) or len(ns) != samples or any(not isinstance(x, int) or x <= 0 for x in ns):
        raise ValueError(f'{mode}: invalid timings {ns}')
    if mode == NATIVE:
        return
    if result.get('mode') != mode:
        raise ValueError(f'{mode}: host ran mode {result.get("mode")}')
    fields = ['domain_growths', 'destroys', 'minor_faults'] + (['grow_ns', 'destroy_ns'] if mode in TIMED else [])
    for field in fields:
        values = result.get(field)
        if not isinstance(values, list) or len(values) != samples or any(not isinstance(x, int) or x < 0 for x in values):
            raise ValueError(f'{mode}: invalid {field} {values}')
    if mode in TIMED and any(g + d > t for g, d, t in zip(result['grow_ns'], result['destroy_ns'], ns)):
        raise ValueError(f'{mode}: timed calls exceed the step time')
    growths, destroys = set(result['domain_growths']), set(result['destroys'])
    if len(growths) != 1 or len(destroys) != 1:
        raise ValueError(f'{mode}: growth or destroy counts vary between invocations: {result}')
    constructs = expected[0] and expected[1] > 0
    if mode in ('fresh', 'fresh-timed') and (growths.pop() > 0) != constructs:
        raise ValueError(f'{mode}: growths do not match the owned String construction: {result}')
    if mode in ('retained', 'validate-only', 'copy-only') and growths.pop() != 0:
        raise ValueError(f'{mode}: a warm or host-only step grew the domain: {result}')
    if mode == 'retained' and destroys.pop() != (1 if constructs else 0):
        raise ValueError(f'{mode}: expected one retained String per step: {result}')
    if mode == 'copy-fresh' and (growths.pop(), destroys.pop()) != ((1, 1) if constructs else (0, 0)):
        raise ValueError(f'{mode}: expected one exact allocation and destroy per step: {result}')


def run(command, path, warmup, samples, expected, mode):
    args = [str(x) for x in (*command, path, 0, warmup, samples)] + ([] if mode == NATIVE else [mode])
    process = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if process.returncode:
        raise RuntimeError(f'{mode} failed ({process.returncode}): {args}\n{process.stderr}')
    result = json.loads(process.stdout)
    check(result, samples, expected, mode)
    return result


def median(values):
    return statistics.median(values)


def spread(rounds):
    medians = [median(r) for r in rounds]
    return {'round_medians_ns': medians, 'max_over_min': max(medians) / min(medians)}


def summarize(case, runs, expected):
    """runs[mode] is the list of per-round results. Differences are only taken
    within one invocation (fresh-timed) or between variants of the same round."""
    out = {**case, 'expected': {'accepted': expected[0], 'checksum': expected[1]}, 'variants': {}}
    for mode, results in runs.items():
        ns = [x for r in results for x in r['ns_per_step']]
        entry = {'median_ns': median(ns), **spread([r['ns_per_step'] for r in results])}
        if mode != NATIVE:
            entry['domain_growths'] = results[0]['domain_growths'][0]
            entry['destroys'] = results[0]['destroys'][0]
            entry['median_minor_faults'] = median([x for r in results for x in r['minor_faults']])
        if mode in TIMED:
            grow = [x for r in results for x in r['grow_ns']]
            destroy = [x for r in results for x in r['destroy_ns']]
            rest = [t - g - d for r in results for t, g, d in zip(r['ns_per_step'], r['grow_ns'], r['destroy_ns'])]
            entry.update({'median_grow_ns': median(grow), 'median_destroy_ns': median(destroy),
                          'median_remainder_ns': median(rest),
                          'remainder_scope': 'same invocation: step time minus its timed growth and destroy calls'})
        out['variants'][mode] = entry
    stable = out['variants'][NATIVE]['max_over_min'] <= STABLE_RATIO
    v = out['variants']
    if case['input'] == 'valid':
        paired = [median(f['ns_per_step']) - median(r['ns_per_step']) for f, r in zip(runs['fresh'], runs['retained'])]
        timed = v['fresh-timed']
        out['attribution'] = {
            'end_to_end_fresh_ns': v['fresh']['median_ns'],
            'retained_capacity_ns': v['retained']['median_ns'],
            'fresh_minus_retained_paired_round_ns': paired,
            'growth_calls_ns': timed['median_grow_ns'],
            'destroy_call_ns': timed['median_destroy_ns'],
            'in_step_remainder_ns': timed['median_remainder_ns'],
            'validate_only_ns': v['validate-only']['median_ns'],
            'copy_into_warm_buffer_ns': v['copy-only']['median_ns'],
            'exact_allocation_ns': v['copy-fresh']['median_grow_ns'],
            'copy_into_untouched_pages_ns': v['copy-fresh']['median_remainder_ns'],
            'minor_faults_copy_fresh': v['copy-fresh']['median_minor_faults'],
            'minor_faults_fresh_vs_retained': [v['fresh']['median_minor_faults'], v['retained']['median_minor_faults']],
            'instrumentation_overhead_ns': timed['median_ns'] - v['fresh']['median_ns'],
        }
    out['native_control_stable'] = stable
    return out


def measure(host, binary, cpp, workdir, rounds, warmup, samples, log=sys.stderr):
    path = workdir / 'input'
    report = []
    for index, (case, data) in enumerate(cases()):
        path.write_bytes(data)
        expected = fixtures.oracle('validate', data)
        names = variants(case['input'])
        runs = {name: [] for name in names}
        order_log = []
        for round_no in range(rounds):
            offset = (index + round_no) % len(names)
            order = names[offset:] + names[:offset]
            if round_no % 2:
                order.reverse()
            order_log.append(order)
            for mode in order:
                print(f"attribution: {case['size_bytes']} {case['alphabet']} {case['input']} round {round_no + 1} {mode}",
                      file=log, flush=True)
                command = [cpp] if mode == NATIVE else [host, binary]
                runs[mode].append(run(command, path, warmup, samples, expected, mode))
        summary = summarize(case, runs, expected)
        summary['order'] = order_log
        report.append(summary)
    return report


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--cpu', type=int, required=True)
    p.add_argument('--rounds', type=int, default=5)
    p.add_argument('--warmup', type=int, default=3, help='steps per process before timing; at least 1')
    p.add_argument('--samples', type=int, default=15)
    args = p.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        p.error('CPU is outside the available affinity mask')
    if args.rounds < 1 or args.samples < 1 or args.warmup < 1:
        p.error('rounds, samples and warmup must be positive (retained capacity needs one warm step)')
    if not os.environ.get('ZORN'):
        p.error('ZORN must name the compiler built in the benchmark container')
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix='zorn-text-attribution-') as tmp:
        out = Path(tmp)
        host, binary, cpp = build(out, Path(os.environ['ZORN']))
        cases_out = measure(host, binary, cpp, out, args.rounds, args.warmup, args.samples)
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=HERE, text=True).strip()
    status = subprocess.check_output(['git', 'status', '--porcelain'], cwd=HERE, text=True,
                                     env={**os.environ, 'GIT_OPTIONAL_LOCKS': '0'})
    json.dump({'revision': revision, 'worktree_dirty': bool(status), 'cpu': args.cpu, 'rounds': args.rounds,
               'warmup': args.warmup, 'samples': args.samples, 'stable_ratio': STABLE_RATIO,
               'cases': cases_out}, sys.stdout, indent=1)
    print()


if __name__ == '__main__':
    main()
