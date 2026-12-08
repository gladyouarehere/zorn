#!/usr/bin/env python3
"""Build and compare the columnar query operators in the shared container."""
import argparse
import hashlib
import importlib.util
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
MEASURE = HERE.parent / "graph" / "graph_measure.c"
sys.path.insert(0, str(HERE.parent))
import run as common


def load_oracle():
    # Other suites also have an oracle.py; load this one by path so shared
    # unittest discovery cannot reuse a different module from sys.modules.
    spec = importlib.util.spec_from_file_location("columnar_benchmark_oracle", HERE / "oracle.py")
    if spec is None or spec.loader is None:
        raise ImportError("cannot load the columnar oracle")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


oracle = load_oracle()

IMPLEMENTATIONS = ("zorn (gcc)", "zorn (clang)", "C", "C++", "Rust", "Go", "Zig", "Java", "Node.js", "Python")
COUNTERS = ("branches", "branch_misses", "cache_references", "cache_misses")
C_FLAGS = ["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
CPP_FLAGS = ["-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
RUST_FLAGS = ["--edition=2024", "-C", "opt-level=2"]
ZIG_FLAGS = ["-O", "ReleaseFast"]


def build(out, cli):
    steady = common.steady
    host = out / "columnar_host"
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  HERE / "columnar_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
    launcher = out / "measure"
    common.output("gcc", *steady.HOST_FLAGS, MEASURE, "-o", launcher)
    commands, bundles = {}, {}
    for cc in ("gcc", "clang"):
        bundle = out / (cc + ".zornbundle")
        common.output(cli, "--json", "build", HERE / "columnar.zorn", "-o", bundle, env={**os.environ, "CC": cc})
        manifest = json.loads((bundle / "manifest.json").read_text())
        commands[f"zorn ({cc})"] = [str(host), str(bundle / manifest["binary"])]
        bundles[cc] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    c, cpp, rust, go, zigobj, zig, classes = (out / name for name in ("c", "cpp", "rust", "go", "zig.o", "zig", "classes"))
    common.output("gcc", *C_FLAGS, HERE / "columnar.c", "-o", c)
    common.output("g++", *CPP_FLAGS, HERE / "columnar.cpp", "-o", cpp)
    common.output("rustc", *RUST_FLAGS, HERE / "columnar.rs", "-o", rust)
    common.output("go", "build", "-o", go, HERE / "columnar.go")
    common.output("zig", "build-obj", *ZIG_FLAGS, f"-femit-bin={zigobj}", HERE / "columnar.zig")
    common.output("gcc", *C_FLAGS, HERE / "columnar_zig_main.c", zigobj, "-o", zig)
    classes.mkdir()
    common.output("javac", "-d", classes, HERE / "ColumnarJava.java")
    commands.update({"C": [str(c)], "C++": [str(cpp)], "Rust": [str(rust)], "Go": [str(go)], "Zig": [str(zig)],
                     "Java": ["java", "-cp", str(classes), "ColumnarJava"],
                     "Node.js": ["node", str(HERE / "columnar.js")],
                     "Python": [sys.executable, "-IB", str(HERE / "columnar.py")]})
    return commands, launcher, bundles


def positive_int(value):
    return isinstance(value, int) and not isinstance(value, bool) and value > 0


def sample(command, launcher, counters, rows, mode, warmup, iterations, expected):
    """Run one process and verify every iteration; `expected` is None for a generation-only run."""
    args = [str(launcher), "1" if counters else "0", *map(str, command),
            str(rows), str(oracle.MODES.index(mode)), str(warmup), str(iterations)]
    process = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    name = command[0]
    if process.returncode:
        raise RuntimeError(f"{name} failed ({process.returncode}): {process.stderr}")
    result = json.loads(process.stdout)
    if result.get("rows") != rows or result.get("mode") != mode:
        raise ValueError(f"{name} reported rows {result.get('rows')} mode {result.get('mode')}, expected {rows} {mode}")
    if not positive_int(result.get("generate_ns")):
        raise ValueError(f"{name} invalid generation time")
    for field in ("elapsed_ns", "counts", "totals", "digests"):
        values = result.get(field)
        if not isinstance(values, list) or len(values) != iterations:
            raise ValueError(f"{name} reported {field} for {len(values or [])} iterations, expected {iterations}")
    if not all(positive_int(value) for value in result["elapsed_ns"]):
        raise ValueError(f"{name} invalid elapsed time")
    for field in ("count", "total", "digest"):
        for k, value in enumerate(result.pop(field + "s")):
            if value != expected[field]:
                raise ValueError(f"{name} {mode} {field} mismatch in iteration {k}: {value} != {expected[field]}")
    lines = process.stderr.splitlines()
    rss = [line for line in lines if line.startswith("__ZORN_PEAK_RSS_KIB__=")]
    perf = [line for line in lines if line.startswith("__GRAPH_PERF__=")]
    if len(rss) != 1 or len(perf) != (1 if counters else 0):
        raise ValueError(f"{name} missing measurement markers: {process.stderr}")
    result["peak_rss_kib"] = int(rss[0].split("=", 1)[1])
    if result["peak_rss_kib"] <= 0:
        raise ValueError(f"{name} invalid peak RSS")
    result["counters"] = json.loads(perf[0].split("=", 1)[1]) if counters else None
    if counters:
        if set(result["counters"]) != set(COUNTERS):
            raise ValueError(f"{name} incomplete hardware counters")
        for counter, count in result["counters"].items():
            if count["value"] < 0 or count["running_ns"] <= 0 or count["enabled_ns"] < count["running_ns"]:
                raise ValueError(f"{name} invalid {counter} counter")
            count["scaled"] = count["value"] * count["enabled_ns"] / count["running_ns"]
    del result["rows"], result["mode"]
    return result


def median_counters(runs):
    return {counter: statistics.median(r["counters"][counter]["scaled"] for r in runs) for counter in COUNTERS}


def summarize(rows, runs, baseline, invocations):
    """Pool every timed iteration of every round for one implementation."""
    elapsed = [ns for r in runs for ns in r["elapsed_ns"]]
    median = statistics.median(elapsed)
    summary = {"median_ns": median, "p95_ns": common.steady.p95(elapsed), "min_ns": min(elapsed),
               "max_ns": max(elapsed), "rows_per_second": rows * 1e9 / median,
               "median_generate_ns": statistics.median(r["generate_ns"] for r in runs),
               "peak_rss_kib": max(r["peak_rss_kib"] for r in runs),
               "median_scaled_counters": None, "baseline_median_scaled_counters": None,
               "query_counters_per_iteration": None, "runs": runs}
    if baseline is not None:
        measured, base = median_counters(runs), median_counters(baseline)
        summary["median_scaled_counters"] = measured
        summary["baseline_median_scaled_counters"] = base
        summary["query_counters_per_iteration"] = {c: (measured[c] - base[c]) / invocations for c in COUNTERS}
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zorn", type=Path, default=Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", nargs="+", type=int, default=[1_000_000, 10_000_000])
    parser.add_argument("--modes", nargs="+", choices=oracle.MODES, default=list(oracle.MODES))
    parser.add_argument("--rounds", type=int, default=4, help="processes per implementation, rotated forward and backward")
    parser.add_argument("--warmup", type=int, default=1, help="untimed iterations per process")
    parser.add_argument("--iterations", type=int, default=5, help="timed iterations per process")
    parser.add_argument("--counters", action="store_true", help="require process-wide hardware cache and branch counters")
    args = parser.parse_args()
    if args.rounds < 1 or args.iterations < 1 or args.warmup < 0 or args.cpu not in os.sched_getaffinity(0):
        parser.error("rounds and iterations must be positive, warmup non-negative, CPU in the affinity mask")
    if any(not 0 < size <= oracle.MAX_ROWS for size in args.sizes):
        parser.error(f"sizes must be in 1..{oracle.MAX_ROWS}")
    os.sched_setaffinity(0, {args.cpu})
    tools = {}
    for tool in ("gcc", "g++", "clang", "rustc", "go", "zig", "java", "javac", "node"):
        flag = "-version" if tool in ("java", "javac") else ("version" if tool in ("go", "zig") else "--version")
        tools[tool] = common.output(tool, flag, stderr=subprocess.STDOUT).splitlines()[0]
    tools["java_vm"] = common.output("java", "-version", stderr=subprocess.STDOUT).splitlines()[-1]
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    sources = sorted(p for p in HERE.iterdir() if p.is_file()) + [MEASURE, ROOT / "bench/harness/bench_host.c"]
    report = {"schema_version": 1, "revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "started_utc": datetime.now(timezone.utc).isoformat(), "cpu": args.cpu, "rounds": args.rounds,
              "warmup": args.warmup, "iterations": args.iterations, "counters_requested": args.counters,
              "tools": tools, "kernel": platform.release(),
              "flags": {"zorn_cc": ["gcc", "clang"], "host": common.steady.HOST_FLAGS, "c": C_FLAGS,
                        "cpp": CPP_FLAGS, "rust": RUST_FLAGS, "zig": ZIG_FLAGS},
              "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources},
              "results": {}}
    with tempfile.TemporaryDirectory(prefix="zorn-columnar-") as temp:
        commands, launcher, report["bundles"] = build(Path(temp), args.zorn.resolve())
        if tuple(commands) != IMPLEMENTATIONS:
            raise AssertionError("unexpected implementations")
        report["conditions_before"] = common.conditions(args.cpu)
        for size in args.sizes:
            print(f"columnar: oracle for {size} rows", file=sys.stderr, flush=True)
            expected = oracle.solve(size)
            baseline = None
            if args.counters:
                baseline = {name: [] for name in IMPLEMENTATIONS}
                for number in range(args.rounds):
                    for name in common.rotation(list(IMPLEMENTATIONS), number):
                        baseline[name].append(sample(commands[name], launcher, True, size, oracle.MODES[0], 0, 0, None))
            for mode in args.modes:
                print(f"columnar: {mode} {size} ({args.rounds} rounds)", file=sys.stderr, flush=True)
                results = {name: [] for name in IMPLEMENTATIONS}
                orders = []
                for number in range(args.rounds):
                    rotation = common.rotation(list(IMPLEMENTATIONS), number)
                    orders.append(rotation)
                    for name in rotation:
                        results[name].append(sample(commands[name], launcher, args.counters, size, mode,
                                                    args.warmup, args.iterations, expected[mode]))
                report["results"][f"{mode}/{size}"] = {
                    "rows": size, "expected": expected[mode], "order": orders,
                    "implementations": {name: summarize(size, runs, baseline and baseline[name],
                                                        args.warmup + args.iterations)
                                        for name, runs in results.items()}}
            if baseline is not None:
                report["results"][f"generate/{size}"] = {"rows": size, "implementations": baseline}
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during benchmark")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
