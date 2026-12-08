#!/usr/bin/env python3
"""Compare AWFY Havlak loop recognition across seven implementations on one Linux CPU.

Every invocation runs LoopTesterApp().main(INNER, 50, 10, 10, 5), the body of
AWFY's Havlak.innerBenchmarkLoop, and every implementation checks the loop and
node counts against the upstream oracle on each invocation. Timed processes
rotate in a balanced order. Each one runs under a launcher that reports its peak
RSS and CPU usage after wait4.

Allocation churn comes from two sources:
- counters inside the timed processes: zorn, C++, Rust, Go, Java bytes and
  Node.js bytes;
- separate, untimed profiling processes: Java and Node.js object counts, and
  CPython allocator calls.
"""
import argparse
import gc
import hashlib
import importlib.util
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]

# Havlak.verifyResult: loops for every supported inner-iteration count. Nodes are always 5213.
ORACLE = {15000: 46602, 1500: 6102, 150: 2052, 15: 1647, 1: 1605}
NODES = 5213
MAIN_ARGUMENTS = (50, 10, 10, 5)  # findLoopIterations, parLoops, pparLoops, ppparLoops
WRAPPED = ("zorn_domain_alloc", "zorn_domain_realloc", "zorn_domain_free", "mmap", "munmap")
RUSAGE_MARKER = "__HAVLAK_RUSAGE__="
RSS_MARKER = "__ZORN_PEAK_RSS_KIB__="
PROCESS_FIELDS = ("user_ns", "system_ns", "minor_faults", "major_faults", "voluntary_switches",
                  "involuntary_switches")
CPP_FLAGS = ["-std=c++17", "-O2", "-ffp-contract=off"]
RUST_FLAGS = ["--edition=2024", "-C", "opt-level=2"]
UPSTREAM_DIRS = ["benchmarks/C++/src", "benchmarks/Java/src", "benchmarks/JavaScript", "benchmarks/Python"]
SOURCES = ["havlak.zorn", "havlak_host.c", "havlak_rusage.c", "havlak.rs", "havlak.go", "havlak_cpp.cpp",
           "HavlakJava.java", "havlak.js", "havlak_bench.py", "text/python_alloc.c"]

# The integer counters each timed implementation reports per sample, and what they cover.
ALLOCATIONS = {
    "zorn": (
        ("alloc_calls", "realloc_calls", "free_calls", "requested_bytes", "mmap_calls", "munmap_calls",
         "peak_live_bytes", "peak_mapped_bytes"),
        "Allocation-domain calls the runtime made for the cell during the step (link-time wrappers), the "
        "bytes they requested, the mmap/munmap calls behind them, and the peaks of live domain bytes and "
        "mapped bytes above the step's start"),
    "C++ (upstream)": (
        ("new_calls", "delete_calls", "requested_bytes"),
        "Calls to the replaced global operator new/new[] and delete/delete[], and the bytes requested; "
        "direct malloc calls are outside this count"),
    "Rust": (
        ("alloc_calls", "realloc_calls", "dealloc_calls", "requested_bytes"),
        "Calls to the global allocator (alloc and alloc_zeroed, realloc, dealloc) and the bytes requested"),
    "Go": (
        ("mallocs", "frees", "total_alloc_bytes", "gc_cycles", "gc_pause_ns"),
        "Deltas of runtime.MemStats around the invocation, including runtime-internal allocations"),
    "Java (upstream)": (
        ("thread_allocated_bytes", "gc_count", "gc_time_ms"),
        "Bytes allocated by the workload thread (ThreadMXBean) and JVM-wide collector deltas"),
    "Node.js (upstream)": (
        ("v8_allocated_bytes",),
        "Delta of V8's total_allocated_bytes heap statistic; external backing stores are outside it"),
    "Python (upstream)": (
        ("gc_collections",),
        "Runs of the cyclic garbage collector (gc.get_stats); allocator calls come from the profile"),
}
# Separate untimed processes that count allocations the timed process cannot count cheaply.
PROFILES = {
    "Java (upstream)": (
        ("allocation_objects", "allocation_bytes"),
        "JFR jdk.ObjectAllocationOutsideTLAB events on the workload thread, with -XX:-UseTLAB so that "
        "every heap allocation is an event; objects removed by escape analysis do not allocate"),
    "Node.js (upstream)": (
        ("allocation_objects", "allocation_bytes"),
        "V8 heap-profiler allocation tracking: heap objects allocated inside the invocation, including "
        "objects collected before the snapshot; this process uses --disable-optimizing-compilers to avoid "
        "a V8 allocation-tracker crash during deoptimization, so counts can differ from the timed "
        "process with optimizing compilers enabled"),
    "Python (upstream)": (
        ("object", "mem", "raw"),
        "CPython RAW, MEM and OBJ allocator calls (malloc, calloc, realloc) inside the invocation; nested "
        "calls can appear in more than one domain, so the domains must not be added"),
}


def packed(inner):
    """The packed result every driver prints: loops * 2^32 + nodes."""
    return ORACLE[inner] * 4294967296 + NODES


def count(value):
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def one_json_line(output, what):
    lines = output.strip().splitlines()
    if len(lines) != 1:
        raise ValueError(f"{what}: expected one JSON line, got {output[:500]!r}")
    result = json.loads(lines[0])
    if not isinstance(result, dict):
        raise ValueError(f"{what}: expected a JSON object")
    return result


def checked_samples(samples, expected, fields, what):
    if not isinstance(samples, list) or len(samples) != expected:
        raise ValueError(f"{what}: expected {expected} allocation samples")
    for sample in samples:
        if not isinstance(sample, dict) or set(sample) != set(fields) or not all(count(sample[f]) for f in fields):
            raise ValueError(f"{what}: malformed allocation sample {sample!r}")
    return samples


def checked_result(result, inner, samples, fields, what):
    """Validate one timed driver result against the oracle and the reporting contract."""
    if set(result) != {"result", "result_final", "ns_per_step", "allocations"}:
        raise ValueError(f"{what}: unexpected keys {sorted(result)}")
    if result["result"] != packed(inner) or result["result_final"] != packed(inner):
        raise ValueError(f"{what}: oracle mismatch {result['result']} / {result['result_final']}, "
                         f"expected {packed(inner)}")
    times = result["ns_per_step"]
    if (not isinstance(times, list) or len(times) != samples or
            not all(count(ns) and ns > 0 for ns in times)):
        raise ValueError(f"{what}: malformed ns_per_step {times!r}")
    checked_samples(result["allocations"], samples, fields, what)
    return result


def run_timed(command, launcher, inner, warmup, samples, fields, what):
    """Run one timed process under the launcher and attach its peak RSS and CPU usage."""
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
         tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        process = subprocess.Popen([str(launcher), *map(str, command), str(inner), str(warmup), str(samples)],
                                   stdout=stdout, stderr=stderr)
        process.wait()
        stdout.seek(0)
        stderr.seek(0)
        output, log = stdout.read(), stderr.read().splitlines()
    if process.returncode:
        raise RuntimeError(f"{what} failed (exit {process.returncode}):\n" + "\n".join(log[-40:]))
    if len(log) < 2 or not log[-1].startswith(RSS_MARKER) or not log[-2].startswith(RUSAGE_MARKER):
        raise RuntimeError(f"{what}: the launcher did not report resource usage")
    result = checked_result(one_json_line(output, what), inner, samples, fields, what)
    result["peak_rss_kib"] = int(log[-1][len(RSS_MARKER):])
    usage = json.loads(log[-2][len(RUSAGE_MARKER):])
    if set(usage) != set(PROCESS_FIELDS) or not all(count(usage[f]) for f in PROCESS_FIELDS):
        raise RuntimeError(f"{what}: malformed resource usage {usage!r}")
    if result["peak_rss_kib"] <= 0:
        raise ValueError(f"{what}: invalid peak RSS")
    result["process"] = usage
    return result


def run_profile(command, inner, warmup, samples, fields, what):
    """Run one untimed allocation profile and return its per-sample counters."""
    process = subprocess.run([*map(str, command), str(inner), str(warmup), str(samples)],
                             capture_output=True, text=True)
    if process.returncode:
        raise RuntimeError(f"{what} profile failed (exit {process.returncode}):\n{process.stderr[-4000:]}")
    result = one_json_line(process.stdout, what + " profile")
    if result.get("result") != packed(inner) or result.get("result_final") != packed(inner):
        raise ValueError(f"{what} profile: oracle mismatch")
    if "allocations" in result:
        keys, per_sample = {"result", "result_final", "allocations"}, result["allocations"]
    else:
        keys = {"result", "result_final", *fields}
        columns = [result.get(field) for field in fields]
        if not all(isinstance(column, list) and len(column) == samples for column in columns):
            raise ValueError(f"{what} profile: expected {samples} values per counter")
        per_sample = [dict(zip(fields, values)) for values in zip(*columns)]
    if set(result) != keys:
        raise ValueError(f"{what} profile: unexpected keys {sorted(result)}")
    checked_samples(per_sample, samples, fields, what + " profile")
    if not all(sample[fields[0]] > 0 for sample in per_sample):
        raise ValueError(f"{what} profile: no allocations counted")
    return per_sample


# ---- Python (upstream), run in a separate interpreter --------------------------------------

def python_app(upstream):
    # Appended, not prepended: the upstream directory also holds a json.py.
    directory = upstream / "benchmarks/Python"
    sys.path.append(str(directory))
    spec = importlib.util.spec_from_file_location("awfy_havlak", directory / "havlak.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module._LoopTesterApp


def python_invocations(upstream, inner, warmup, samples, before, after):
    """Run warmup + samples invocations; before/after bracket each timed one."""
    app = python_app(upstream)
    expected = packed(inner)
    first = None
    times, counters = [], []
    for i in range(warmup + samples):
        timed = i >= warmup
        if timed:
            before()
        start = time.perf_counter_ns()
        loops, nodes = app().main(inner, *MAIN_ARGUMENTS)
        elapsed = time.perf_counter_ns() - start
        if timed:
            counters.append(after())
        last = loops * 4294967296 + nodes
        if last != expected:
            raise ValueError(f"Havlak oracle mismatch: {loops} loops, {nodes} nodes")
        if first is None:
            first = last
        if timed:
            times.append(max(elapsed, 1))
    return first, last, times, counters


def python_sample(upstream, inner, warmup, samples):
    state = {}

    def collections():
        return sum(generation["collections"] for generation in gc.get_stats())

    def before():
        state["collections"] = collections()

    def after():
        return {"gc_collections": collections() - state["collections"]}

    first, last, times, counters = python_invocations(upstream, inner, warmup, samples, before, after)
    return {"result": first, "result_final": last, "ns_per_step": times, "allocations": counters}


def python_profile(upstream, counter, inner, warmup, samples):
    import ctypes  # before python_app extends sys.path
    hooks = ctypes.CDLL(str(counter))
    for name in ("text_alloc_stop", "text_alloc_read"):
        getattr(hooks, name).argtypes = [ctypes.c_uint]
        getattr(hooks, name).restype = ctypes.c_uint64
    hooks.text_alloc_install()

    def after():
        raw = hooks.text_alloc_stop(0)
        return {"raw": raw, "mem": hooks.text_alloc_read(1), "object": hooks.text_alloc_read(2)}

    first, last, _, counters = python_invocations(upstream, inner, warmup, samples, hooks.text_alloc_start, after)
    return {"result": first, "result_final": last, "allocations": counters}


# ---- Build and measure --------------------------------------------------------------------

def build(out, upstream, cli, common):
    """Compile every implementation into out; return timed commands, profile commands and bundle data."""
    steady = common.steady
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    host = out / "havlak_host"
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  HERE / "havlak_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm",
                  "-Wl," + ",".join("--wrap=" + name for name in WRAPPED))
    launcher = out / "havlak_rusage"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "havlak_rusage.c", "-o", launcher)
    bundle = out / "havlak.zornbundle"
    common.output(cli, "--json", "build", HERE / "havlak.zorn", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    cpp = out / "havlak-cpp"
    common.output("g++", *CPP_FLAGS, "-I", upstream / "benchmarks/C++/src", HERE / "havlak_cpp.cpp", "-o", cpp)
    rust = out / "havlak-rust"
    common.output("rustc", *RUST_FLAGS, HERE / "havlak.rs", "-o", rust)
    go = out / "havlak-go"
    common.output("go", "build", "-o", go, HERE / "havlak.go")
    classes = out / "java"
    classes.mkdir()
    common.output("javac", "-d", classes, "-sourcepath", upstream / "benchmarks/Java/src", HERE / "HavlakJava.java")
    counter = out / "python_alloc.so"
    includes = common.output("python3-config", "--includes").split()
    common.output("gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-shared", "-fPIC",
                  *includes, HERE / "text/python_alloc.c", "-o", counter)
    javascript = upstream / "benchmarks/JavaScript"
    commands = {
        "zorn": [host, bundle / manifest["binary"]],
        "C++ (upstream)": [cpp],
        "Rust": [rust],
        "Go": [go],
        "Java (upstream)": ["java", "-cp", classes, "HavlakJava"],
        "Node.js (upstream)": ["node", HERE / "havlak.js", javascript],
        "Python (upstream)": [sys.executable, "-IB", HERE / "havlak_bench.py", "--python-sample", upstream],
    }
    profiles = {
        "Java (upstream)": ["java", "-XX:-UseTLAB", "-cp", classes, "HavlakJava", "--profile"],
        "Node.js (upstream)": ["node", "--disable-optimizing-compilers",
                               HERE / "havlak.js", "--profile", javascript],
        "Python (upstream)": [sys.executable, "-IB", HERE / "havlak_bench.py", "--python-profile", upstream, counter],
    }
    bundle_data = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    return commands, profiles, launcher, bundle_data


def tool_versions(common):
    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions["go"] = common.output("go", "version")
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    return versions


def main():
    sys.path.insert(0, str(HERE))
    import run as common
    from storage_bench import stats

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--zorn", type=Path,
                        default=Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--inner", type=int, choices=sorted(ORACLE), default=1500,
                        help="inner iterations (dummy loops); AWFY's default is 1500")
    parser.add_argument("--rounds", type=int, default=14)
    parser.add_argument("--samples", type=int, default=5, help="timed invocations per process")
    parser.add_argument("--warmup", type=int, default=5,
                        help="untimed invocations before the samples, also used by the profiles; the JVM's "
                             "escape analysis needs several invocations before its allocation counts settle")
    parser.add_argument("--profile-samples", type=int, default=2,
                        help="profiled invocations per allocation-profile process")
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0 or args.profile_samples < 1:
        parser.error("rounds, samples and profile samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [name for name in ("gcc", "g++", "rustc", "go", "node", "java", "javac", "python3-config")
               if not shutil.which(name)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        parser.error("checkout must be at " + common.UPSTREAM)
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *UPSTREAM_DIRS):
        parser.error("upstream source directories have local changes")
    files = [HERE / name for name in SOURCES] + [ROOT / "bench/harness/bench_host.c"]
    status = common.output("git", "-C", ROOT, "status", "--porcelain", "--untracked-files=normal",
                           env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"})
    report = {
        "benchmark": "Havlak", "upstream": common.UPSTREAM,
        "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "project_worktree_dirty": bool(status), "started_utc": datetime.now(timezone.utc).isoformat(),
        "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
        "profile_samples": args.profile_samples, "inner_iterations": args.inner,
        "main_arguments": [args.inner, *MAIN_ARGUMENTS],
        "expected": {"loops": ORACLE[args.inner], "nodes": NODES, "result": packed(args.inner)},
        "tools": tool_versions(common),
        "build_flags": {"C++": CPP_FLAGS, "Rust": RUST_FLAGS, "Go": ["go", "build"],
                        "zorn host": common.steady.HOST_FLAGS + ["-Wl,--wrap=" + ",--wrap=".join(WRAPPED)]},
        "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
        "allocation_scope": {name: scope for name, (_, scope) in ALLOCATIONS.items()},
        "profile_scope": {name: scope for name, (_, scope) in PROFILES.items()},
        "process_scope": "Whole timed process from the launcher's wait4: startup, warmup, samples and exit",
    }
    with tempfile.TemporaryDirectory(prefix="zorn-havlak-") as temporary:
        out = Path(temporary)
        commands, profiles, launcher, report["bundle"] = build(out, upstream, args.zorn.resolve(), common)
        os.sched_setaffinity(0, {args.cpu})
        report["conditions_before"] = common.conditions(args.cpu)
        languages = list(commands)
        runs = {language: [] for language in languages}
        report["order"] = []
        for round_number in range(args.rounds):
            order = common.rotation(languages, round_number)
            report["order"].append(order)
            for language in order:
                runs[language].append(run_timed(commands[language], launcher, args.inner, args.warmup,
                                                args.samples, ALLOCATIONS[language][0], language))
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
        report["implementations"] = {}
        for language, results in runs.items():
            fields = ALLOCATIONS[language][0]
            allocations = [sample for result in results for sample in result["allocations"]]
            report["implementations"][language] = {
                "latency_ns": stats([ns for result in results for ns in result["ns_per_step"]]),
                "peak_rss_kib": stats([result["peak_rss_kib"] for result in results]),
                "process": {field: stats([result["process"][field] for result in results])
                            for field in PROCESS_FIELDS},
                "allocations": {field: stats([sample[field] for sample in allocations]) for field in fields},
                "runs": results,
            }
        report["profiles"] = {}
        for language, command in profiles.items():
            fields = PROFILES[language][0]
            samples = run_profile(command, args.inner, args.warmup, args.profile_samples, fields, language)
            report["profiles"][language] = {
                "allocations": {field: stats([sample[field] for sample in samples]) for field in fields},
                "samples": samples,
            }
    print(json.dumps(report, indent=2, sort_keys=True))


def driver_counts(arguments):
    """INNER WARMUP SAMPLES of a Python driver process, validated like the other drivers."""
    if not all(argument.isascii() and argument.isdigit() for argument in arguments):
        raise SystemExit("usage: INNER WARMUP SAMPLES (decimal integers)")
    inner, warmup, samples = map(int, arguments)
    if inner not in ORACLE:
        raise SystemExit(f"no Havlak verification result for {inner} inner iterations")
    if samples < 1:
        raise SystemExit("SAMPLES must be at least 1")
    return inner, warmup, samples


if __name__ == "__main__":
    if len(sys.argv) == 6 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), *driver_counts(sys.argv[3:]))))
    elif len(sys.argv) == 7 and sys.argv[1] == "--python-profile":
        print(json.dumps(python_profile(Path(sys.argv[2]), Path(sys.argv[3]), *driver_counts(sys.argv[4:]))))
    else:
        main()
