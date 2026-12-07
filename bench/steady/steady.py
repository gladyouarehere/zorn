#!/usr/bin/env python3
"""Steady-state overhead, guard cost and snapshot clone benchmarks (tk-fe5ae0).

    python3 -I bench/steady/steady.py [--quick] [--agentlang PATH]

Builds every workload of bench/programs with `agentlang build`, recompiles its generated.c
with gcc and clang (whichever are installed) in six variants (checked, and with individual
checks compiled out through a private copy of the runtime header and of generated.c), builds
the C references of bench/ref and the harness bench/harness/bench_host.c, validates that every
binary reaches the specified result, and only then reports timings. Everything is built under
${BENCH_BUILD:-<repo>/build/bench}/steady. Exactly one JSON object is printed on stdout;
progress goes to stderr. Exit status 0 on success, 1 on any build, run or validation error.
Timings never cause a failure: budgets are targets, not gates. See bench/steady/NOTES.md.
"""

import argparse
import concurrent.futures
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.dirname(HERE)
REPO = os.path.dirname(BENCH)
RUNTIME = os.path.join(REPO, "runtime")

WORKLOADS = ["arith", "particles", "calls", "arrays", "matrix"]
VARIANTS = ["checked", "no_overflow", "no_bounds", "no_backedge_safepoint", "no_entry_check", "unchecked"]
# Which checks each variant compiles out.
VARIANT_REMOVES = {
    "checked": set(),
    "no_overflow": {"overflow"},
    "no_bounds": {"bounds"},
    "no_backedge_safepoint": {"backedge"},
    "no_entry_check": {"entry"},
    "unchecked": {"overflow", "bounds", "backedge", "entry"},
}
SHARE_KEYS = [("overflow", "no_overflow"), ("bounds", "no_bounds"),
              ("backedge_safepoint", "no_backedge_safepoint"), ("entry_check", "no_entry_check")]

# The specified result of every workload: the state's `checksum` after init and exactly
# VALIDATE_STEPS steps. Computed independently with a Python model of each workload (integer
# arithmetic exact, f64 operations in the same order, IEEE-754 binary64 like C without
# contraction); every timed binary, each variant and each C reference must reproduce it.
VALIDATE_STEPS = 3
EXPECTED = {
    "arith": 6708802629025,
    "particles": 378888.96088156773,
    "calls": 77025,
    "arrays": 8946429921157,
    "matrix": 163721.875,
}

STEADY_BUDGET_RATIO = 1.5
GUARD_BUDGET_NS = 50
STATE_SIZES = [("1KiB", 1024, 32), ("1MiB", 1024 * 1024, 32768), ("100MiB", 100 * 1024 * 1024, 3276800)]

SHIPPED_FLAGS = ["-std=c17", "-O2", "-fPIC", "-shared", "-fvisibility=hidden", "-fno-strict-aliasing",
                 "-ffp-contract=off", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
REF_FLAGS = ["-std=c17", "-O2", "-fPIC", "-shared", "-fno-strict-aliasing", "-ffp-contract=off",
             "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
HOST_FLAGS = ["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
HOST_SOURCES = ["guard", "domain", "arena", "bytes", "reflect", "json", "platform", "resource", "host"]
PROVIDER_SOURCES = ["event/event.c"]

# Text of the shipped header that the benchmark-only variants replace. Each must occur exactly
# once, so any change to the header fails loudly instead of measuring the wrong thing.
HEADER_PATCHES = {
    "overflow": [
        ("#ifdef AL_PRIVATE_OVERFLOW_BUILTINS\n# define AL_PRIVATE_CHECK_BIN",
         "#ifndef AL_PRIVATE_OVERFLOW_BUILTINS\n"
         "# error \"benchmark variant without overflow checks needs the overflow builtins\"\n"
         "#endif\n"
         "#ifdef AL_PRIVATE_OVERFLOW_BUILTINS\n# define AL_PRIVATE_CHECK_BIN"),
        ("    if (AL_PRIVATE_UNLIKELY(__builtin_##OP##_overflow(a, b, &out))) al_trap(ctx, AL_TRAP_INT_OVERFLOW, site); \\\n",
         "    (void)__builtin_##OP##_overflow(a, b, &out); (void)ctx; (void)site; \\\n"),
        ("        if (AL_PRIVATE_UNLIKELY((uint64_t)a > (uint64_t)(MAX) - b)) al_trap(ctx, AL_TRAP_INT_OVERFLOW, site); \\\n",
         "        (void)ctx; (void)site; \\\n"),
        ("        if (AL_PRIVATE_UNLIKELY(BY_CONSTANT)) al_trap(ctx, AL_TRAP_INT_OVERFLOW, site); \\\n",
         "        (void)ctx; (void)site; \\\n"),
    ],
    "bounds": [
        ("    if (i >= n)\n        al_trap(ctx, AL_TRAP_INDEX_OOB, site);\n    return i;\n",
         "    (void)ctx; (void)n; (void)site;\n    return i;\n"),
        ("    if (!al_arena_live(a, h))\n        al_trap(ctx, AL_TRAP_STALE_HANDLE, site);\n"
         "    return al_arena_slot(a, h.index);\n",
         "    (void)ctx; (void)site;\n    return al_arena_slot(a, h.index);\n"),
    ],
}


class BenchError(Exception):
    pass


def log(msg):
    print(f"steady: {msg}", file=sys.stderr, flush=True)


def run(cmd, cwd=None, what=None):
    p = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if p.returncode != 0:
        raise BenchError(f"{what or cmd[0]} failed (exit {p.returncode}): {' '.join(cmd)}\n"
                         f"{p.stdout[-2000:]}{p.stderr[-4000:]}")
    return p.stdout


def find_agentlang(arg):
    if arg:
        if os.path.isfile(arg) and os.access(arg, os.X_OK):
            return os.path.abspath(arg)
        raise BenchError(f"--agentlang {arg} is not an executable file")
    for cand in [os.environ.get("AGENTLANG"),
                 os.path.join(REPO, "compiler/target/release/agentlang"),
                 os.path.join(REPO, "compiler/target/debug/agentlang"),
                 shutil.which("agentlang")]:
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            return os.path.abspath(cand)
    raise BenchError("no agentlang binary: pass --agentlang PATH, set AGENTLANG, or build compiler/")


def emit_fixture(emitter, source, directory):
    return json.loads(run([emitter, source, directory], what=f"emit benchmark fixture {source}"))


def pick_cpu():
    """One CPU for all timed runs: $BENCH_CPU, else the highest-numbered of the allowed CPUs
    with the highest maximum frequency (on hybrid machines a performance core), so that runs
    do not migrate between cores of different speeds."""
    allowed = sorted(os.sched_getaffinity(0))
    if os.environ.get("BENCH_CPU"):
        cpu = int(os.environ["BENCH_CPU"])
        if cpu not in allowed:
            raise BenchError(f"BENCH_CPU={cpu} is not an allowed CPU")
        return cpu

    return max(allowed, key=lambda c: (cpufreq(c, "cpuinfo_max_freq"), c))


def cpufreq(cpu, name):
    """A cpufreq attribute of a CPU in kHz, or 0 when the platform does not expose it."""
    try:
        with open(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/{name}") as f:
            return int(f.read())
    except (OSError, ValueError):
        return 0


def guard_conditions(cpu):
    def attribute(path):
        try:
            return Path(path).read_text().strip()
        except OSError:
            return None

    freq = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq")
    models = (attribute("/proc/cpuinfo") or "").splitlines()
    return {"cpu": cpu, "arch": os.uname().machine, "os": os.uname().sysname,
            "model": next((s.split(":", 1)[1].strip() for s in models if s.startswith("model name")), None),
            "ac_online": attribute("/sys/class/power_supply/AC/online"),
            "driver": attribute(freq / "scaling_driver"), "governor": attribute(freq / "scaling_governor"),
            "epp": attribute(freq / "energy_performance_preference"),
            "operator_confirmed": os.environ.get("BENCH_GUARD_REFERENCE") == "1"}


def guard_row(cc_name, o, conditions):
    """Only the median measured thread time decides; optional telemetry is descriptive."""
    ns = o["ns_per_call"]
    reference = (conditions["operator_confirmed"] and conditions["cpu"] == 5
                 and conditions["model"] == "Intel(R) Core(TM) Ultra 7 255H"
                 and conditions["arch"] == "x86_64" and conditions["os"] == "Linux"
                 and conditions["ac_online"] == "1" and conditions["driver"] in (None, "intel_pstate")
                 and conditions["governor"] in (None, "powersave") and conditions["epp"] in (None, "performance")
                 and re.fullmatch(r"(?:gcc 16\.2|clang 23\.1)\.[0-9]+", cc_name) is not None
                 and o["abi_version"] == 1
                 and o["calls"] == 1000000 and len(ns) == 9)
    row = {"compiler": cc_name, "abi_version": o["abi_version"], "conditions": conditions, "reference": reference,
           "calls_per_sample": o["calls"], "samples": len(ns), "budget_basis": "thread_cpu",
           "budget_ns": GUARD_BUDGET_NS if reference else None,
           "within_budget": median(ns) <= GUARD_BUDGET_NS if reference else None,
           "endpoint_khz": o["khz"], "user_cycles": o["user_cycles"]}
    for key in ("ns_per_call", "wall_ns_per_call"):
        xs = o[key]
        row[key] = {"median": median(xs), "p95": p95(xs), "min": min(xs), "max": max(xs)}
    # Effective user cycles / thread time over the batch, not a sampled core clock.
    row["effective_mhz_estimate"] = [
        c["cycles"] * c["enabled_ns"] / c["running_ns"] / (n * o["calls"]) * 1000 if c else None
        for c, n in zip(o["user_cycles"], ns)]
    return row


def find_compilers():
    found = []
    for cc in ("gcc", "clang"):
        path = shutil.which(cc)
        if not path:
            continue
        ver = run([path, "-dumpfullversion" if cc == "gcc" else "-dumpversion"], what=cc).strip()
        found.append((cc, path, f"{cc} {ver}"))
    if not found:
        raise BenchError("neither gcc nor clang is installed")
    return found


# ---- Variants ------------------------------------------------------------------------------

def patch_header(text, removes, variant):
    for check in sorted(removes & HEADER_PATCHES.keys()):
        for old, new in HEADER_PATCHES[check]:
            n = text.count(old)
            if n != 1:
                raise BenchError(f"variant {variant}: header pattern for {check} occurs {n} times, "
                                 "expected exactly once (agentlang_rt.h changed?)")
            text = text.replace(old, new)
    banner = (f"/* PRIVATE BENCHMARK COPY (bench/steady, variant {variant}): checks compiled out: "
              f"{', '.join(sorted(removes)) or 'none'}. Never shipped. */\n")
    return banner + text


def classify_polls(lines, name):
    """Indices of the entry pairs (stack check line) and loop polls of generated.c.

    Generated code has exactly these poll shapes (DESIGN.md §7.4): every function entry is the
    line `al_stack_check(ctx, N);` followed by `al_safepoint(ctx, N);`; every polled loop is
    `for (;;) {` followed by `al_safepoint(ctx, M);` (a `while` back-edge, or the chunk loop of
    a strip-mined counted loop); a counted loop with a short constant trip count is
    `al_safepoint(ctx, M);` followed by its loop header; and the unpolled inner loop of a chunk
    is a loop header right after the `al_strip_end_` line. A counted loop header carries its
    increment, `for (; i < h; i = ...) {`, and is matched like `for (;;) {`. A short loop can
    share its immediately preceding function-entry poll, marked
    `al_entry_safepoint_for_counted_loop`; that poll is attributed to entry. A directly constructed literal repeat has a poll marked
    `al_constant_repeat_chunk`, attributed to backedge. Anything else is an error, so a change
    of the generator cannot silently mis-attribute a check."""
    entries, backedges, owned = [], [], set()
    for i, line in enumerate(lines):
        s = line.strip()
        nxt = lines[i + 1].strip() if i + 1 < len(lines) else ""
        prev = lines[i - 1].strip() if i > 0 else ""
        is_poll = lambda t: t.startswith("al_safepoint(ctx, ") and t.endswith(");")
        if s.startswith("al_stack_check("):
            if not (s.endswith(");") and is_poll(nxt)):
                raise BenchError(f"{name}: stack check at line {i + 1} is not followed by its entry poll")
            entries.append(i)
            owned.add(i + 1)
        elif is_poll(s) and nxt == "/* al_constant_repeat_chunk */":
            backedges.append(i)
            owned.add(i)
        elif s == "for (;;) {" or (s.startswith("for (; ") and s.endswith(") {")):
            if is_poll(nxt):
                backedges.append(i + 1)
                owned.add(i + 1)
            elif is_poll(prev) and (i - 1) not in owned:
                backedges.append(i - 1)
                owned.add(i - 1)
            elif prev == "/* al_entry_safepoint_for_counted_loop */":
                pass  # The entry poll is shared; it is attributed to the entry check.
            elif "= al_strip_end_" not in prev:
                raise BenchError(f"{name}: loop at line {i + 1} has neither a loop poll nor a chunk bound")
    for i, line in enumerate(lines):
        if "al_safepoint(" in line and i not in owned:
            raise BenchError(f"{name}: safepoint at line {i + 1} is neither an entry nor a back-edge poll")
        if "al_stack_check(" in line and i not in entries:
            raise BenchError(f"{name}: unexpected stack check at line {i + 1}")
    if not entries:
        raise BenchError(f"{name}: no function entry checks found")
    return entries, backedges


def patch_generated(text, removes, name):
    lines = text.split("\n")
    entries, backedges = classify_polls(lines, name)
    drop = set()
    if "entry" in removes:
        for i in entries:
            drop.update((i, i + 1))
    if "backedge" in removes:
        drop.update(backedges)
    return "\n".join(line for i, line in enumerate(lines) if i not in drop), len(entries), len(backedges)


# ---- Statistics ----------------------------------------------------------------------------

def median(xs):
    return statistics.median(xs)


def p95(xs):
    s = sorted(xs)
    return s[max(0, math.ceil(0.95 * len(s)) - 1)]


def rnd(x, nd=3):
    return round(x, nd)


# ---- Main ----------------------------------------------------------------------------------

def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--quick", action="store_true", help="fewer steps and samples, 1 KiB and 1 MiB states")
    ap.add_argument("--agentlang", help="the agentlang binary (default: $AGENTLANG, compiler/target, PATH)")
    ap.add_argument("--ubsan", action="store_true", help="check the short workload under UBSan")
    args = ap.parse_args()
    if args.ubsan and not args.quick:
        ap.error("--ubsan requires --quick")
    fixture = os.environ.get("BENCH_FIXTURE_CODEGEN")
    san = ["-fsanitize=undefined", "-fno-sanitize-recover=all"] if args.ubsan else []
    t_start = time.monotonic()

    if args.quick:
        steps, rounds, samples, warmup = 10, 1, 5, 2
        guard_calls, guard_samples = 200000, 5
        sizes = [(s, 200 if s[0] == "1KiB" else 30) for s in STATE_SIZES[:2]]
    else:
        steps, rounds, samples, warmup = 40, 3, 7, 5
        guard_calls, guard_samples = 1000000, 9
        sizes = [(s, {"1KiB": 2000, "1MiB": 200, "100MiB": 10}[s[0]]) for s in STATE_SIZES]

    agentlang = None if fixture else find_agentlang(args.agentlang)
    compilers = find_compilers()
    out = os.path.join(os.environ.get("BENCH_BUILD") or os.path.join(REPO, "build", "bench"), "steady")
    if os.path.isdir(out):
        shutil.rmtree(out)
    os.makedirs(out)
    log(f"agentlang {fixture or agentlang}; compilers {', '.join(c[2] for c in compilers)}; build dir {out}")

    # 1. Bundles: generated.c and the header it was generated against.
    programs = {w: os.path.join(BENCH, "programs", f"{w}.al") for w in WORKLOADS + ["empty"]}
    tmpl = open(os.path.join(BENCH, "programs", "state.al.tmpl")).read()
    os.makedirs(os.path.join(out, "src"))
    for label, _, n in sizes_list(sizes):
        p = os.path.join(out, "src", f"state_{label}.al")
        with open(p, "w") as f:
            f.write(tmpl.replace("{{N}}", str(n)))
        programs[f"state_{label}"] = p

    def build_bundle(name):
        bundle = os.path.join(out, "bundles", f"{name}.albundle")
        if fixture:
            emit_fixture(fixture, programs[name], bundle)
        else:
            run([agentlang, "--json", "build", programs[name], "-o", bundle], what=f"agentlang build {name}")
        return name, bundle

    jobs = max(2, os.cpu_count() or 2)
    log(f"building {len(programs)} bundles")
    with concurrent.futures.ThreadPoolExecutor(jobs) as ex:
        bundles = dict(ex.map(build_bundle, programs))

    shipped_header = open(os.path.join(RUNTIME, "include", "agentlang_rt.h")).read()
    for name, bundle in bundles.items():
        if open(os.path.join(bundle, "agentlang_rt.h")).read() != shipped_header:
            log(f"warning: {name}: the bundle's agentlang_rt.h differs from runtime/include/agentlang_rt.h")

    # 2. Compile everything: harness, references, cell variants.
    tasks = []  # (description, cmd, cwd)
    hosts, refs, cells, poll_counts = {}, {}, {}, {}
    for cc, path, _ in compilers:
        host = os.path.join(out, cc, "bench_host")
        os.makedirs(os.path.dirname(host), exist_ok=True)
        hosts[cc] = host
        tasks.append((f"{cc} bench_host", [path] + HOST_FLAGS + san + ["-I", os.path.join(RUNTIME, "include"),
                      "-I", os.path.join(BENCH, "ref"), os.path.join(BENCH, "harness", "bench_host.c")] +
                      [os.path.join(RUNTIME, "src", f"{s}.c") for s in HOST_SOURCES] +
                      [os.path.join(REPO, "providers", s) for s in PROVIDER_SOURCES] +
                      ["-o", host, "-pthread", "-ldl", "-lm"], None))
        for w in WORKLOADS:
            so = os.path.join(out, cc, "ref", f"{w}.so")
            os.makedirs(os.path.dirname(so), exist_ok=True)
            refs[(cc, w)] = so
            tasks.append((f"{cc} ref {w}", [path] + REF_FLAGS + san + ["-I", os.path.join(BENCH, "ref"),
                          os.path.join(BENCH, "ref", f"{w}.c"), "-o", so], None))
        cell_sets = [(w, VARIANTS) for w in WORKLOADS] + [("empty", ["checked"])]
        if cc == compilers[0][0]:
            cell_sets += [(f"state_{label}", ["checked"]) for label, _, _ in sizes_list(sizes)]
        for name, variants in cell_sets:
            gen = open(os.path.join(bundles[name], "generated.c")).read()
            header = open(os.path.join(bundles[name], "agentlang_rt.h")).read()
            for v in variants:
                d = os.path.join(out, cc, "cells", name, v)
                os.makedirs(d)
                removes = VARIANT_REMOVES[v]
                text, ne, nb = patch_generated(gen, removes, f"{name}/{v}")
                poll_counts[name] = (ne, nb)
                with open(os.path.join(d, "generated.c"), "w") as f:
                    f.write(text)
                with open(os.path.join(d, "agentlang_rt.h"), "w") as f:
                    f.write(patch_header(header, removes, v) if removes else header)
                cells[(cc, name, v)] = os.path.join(d, "cell.so")
                # Quoted includes search the file's own directory first: the private header.
                tasks.append((f"{cc} {name}/{v}", [path] + SHIPPED_FLAGS + san + ["generated.c", "-o", "cell.so"], d))
    log(f"compiling {len(tasks)} objects with {jobs} jobs")
    with concurrent.futures.ThreadPoolExecutor(jobs) as ex:
        list(ex.map(lambda t: run(t[1], cwd=t[2], what=t[0]), tasks))
    for w in WORKLOADS:
        ne, nb = poll_counts[w]
        log(f"{w}: {ne} entry checks, {nb} back-edge polls in generated.c")
    t_built = time.monotonic()
    cpu = pick_cpu()
    os.sched_setaffinity(0, {cpu})
    log(f"timed runs pinned to CPU {cpu}")

    def harness(cc, *argv):
        text = run([hosts[cc]] + [str(a) for a in argv], what=f"bench_host {argv[0]} {argv[1]}")
        try:
            return json.loads(text.strip().splitlines()[-1])
        except (ValueError, IndexError) as e:
            raise BenchError(f"bench_host printed no JSON: {text!r}") from e

    # 3. Steady state. Configurations of one workload and compiler run in interleaved rounds so
    # that a slow drift of the machine affects every variant alike.
    errors = []
    steady = []
    for w in WORKLOADS:
        for cc, _, cc_name in compilers:
            configs = [(v, "step", cells[(cc, w, v)]) for v in VARIANTS] + [("c_reference", "ref", refs[(cc, w)])]
            ns = {c[0]: [] for c in configs}
            results, finals = {}, {}
            for r in range(rounds):
                for key, mode, so in configs:
                    o = harness(cc, mode, so, "--steps", steps, "--samples", samples, "--warmup", warmup,
                                "--validate", VALIDATE_STEPS)
                    if "error" in o:
                        raise BenchError(f"{w} {cc} {key}: {o['error']}: {o.get('detail', '')}")
                    ns[key] += o["ns_per_step"]
                    results.setdefault(key, set()).add(o["result"])
                    finals.setdefault(key, set()).add(o["result_final"])
            # Validation before any timing is interpreted.
            ok = True
            for key in ns:
                if results[key] != {EXPECTED[w]}:
                    errors.append(f"{w} {cc_name} {key}: result {sorted(results[key])} != specified {EXPECTED[w]}")
                    ok = False
                if finals[key] != finals["c_reference"] or len(finals[key]) != 1:
                    errors.append(f"{w} {cc_name} {key}: result after the timed steps {sorted(finals[key])} "
                                  f"!= C reference {sorted(finals['c_reference'])}")
                    ok = False
            med = {k: median(v) for k, v in ns.items()}
            checked, ref = med["checked"], med["c_reference"]
            gap = checked - ref
            share = {}
            for key, variant in SHARE_KEYS:
                share[key] = rnd((checked - med[variant]) / gap, 4) if gap else 0.0
            share["unattributed"] = rnd(1 - sum(share.values()), 4)
            ratio = checked / ref
            steady.append({
                "workload": w, "compiler": cc_name, "steps_per_sample": steps, "samples": rounds * samples,
                "result": EXPECTED[w], "result_matches_reference": ok,
                "ns_per_step": {k: rnd(med[k]) for k in VARIANTS + ["c_reference"]},
                "ratio_vs_c": rnd(ratio, 4), "overhead_share": share,
                "budget_ratio": STEADY_BUDGET_RATIO, "within_budget": ratio <= STEADY_BUDGET_RATIO,
            })
            log(f"{w:9s} {cc_name:14s} ratio {ratio:5.2f}  checked {checked / 1e3:8.1f} us  "
                f"C {ref / 1e3:8.1f} us  {'ok' if ok else 'MISMATCH'}")

    # 4. Guard cost: guarded calls of the empty step, with the clock read after each sample.
    guard = []
    freq_file = f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_cur_freq"
    freq_args = ["--freq-file", freq_file] if os.path.exists(freq_file) else []
    for cc, _, cc_name in compilers:
        o = harness(cc, "guard", cells[(cc, "empty", "checked")], "--calls", guard_calls, "--samples", guard_samples,
                    *freq_args)
        if "error" in o:
            raise BenchError(f"guard {cc}: {o['error']}: {o.get('detail', '')}")
        g = guard_row(cc_name, o, guard_conditions(cpu))
        guard.append(g)
        log(f"guard {cc_name}: median {g['ns_per_call']['median']:.1f} ns thread CPU per call")

    # 5. Snapshot clone, with the first compiler (the clone is runtime code).
    cc0 = compilers[0][0]
    clone = []
    for (label, nominal, n), runs in sizes:
        o = harness(cc0, "clone", cells[(cc0, f"state_{label}", "checked")], "--runs", runs)
        if "error" in o:
            raise BenchError(f"clone {label}: {o['error']}: {o.get('detail', '')}")
        xs = o["clone_ns"]
        clone.append({"state": label, "state_bytes_nominal": nominal, "elements": n, "runs": runs,
                      "clone_ns_median": rnd(median(xs)), "clone_ns_p95": rnd(p95(xs)),
                      "clone_bytes": o["clone_bytes"]})
        log(f"clone {label}: median {median(xs) / 1e3:.1f} us, {o['clone_bytes']} bytes")

    if errors:
        raise BenchError(f"validation failed ({len(errors)} mismatches):\n" + "\n".join(errors))
    log(f"done: build {t_built - t_start:.1f} s, total {time.monotonic() - t_start:.1f} s")
    print(json.dumps({"mode": "quick" if args.quick else "full",
                      "build_method": "benchmark_fixture" if fixture else "qualified_bundle",
                      "instrumentation": "ubsan" if args.ubsan else "none",
                      "steady_state": steady, "guard": guard, "snapshot_clone": clone}))


def sizes_list(sizes):
    return [s for s, _ in sizes]


if __name__ == "__main__":
    try:
        main()
    except BenchError as e:
        log(f"error: {e}")
        print(json.dumps({"error": str(e).split("\n")[0], "details": str(e)}))
        sys.exit(1)
