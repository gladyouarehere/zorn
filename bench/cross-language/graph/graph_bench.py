#!/usr/bin/env python3
"""Build and compare deterministic graph algorithms in the shared container."""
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
sys.path.insert(0, str(HERE.parent))
import run as common


def load_oracle():
    # Other benchmark suites also have an oracle.py. Load this one by path so
    # shared unittest discovery cannot reuse a different module from sys.modules.
    spec = importlib.util.spec_from_file_location("graph_benchmark_oracle", HERE / "oracle.py")
    if spec is None or spec.loader is None:
        raise ImportError("cannot load the graph oracle")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


oracle = load_oracle()

IMPLEMENTATIONS = ("agentlang (gcc)", "agentlang (clang)", "C++", "Rust", "Go", "Zig", "Java", "Node.js", "Python")


def build(out, cli):
    host = out / "graph_host"
    steady = common.steady
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  HERE / "graph_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
    launcher = out / "measure"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "graph_measure.c", "-o", launcher)
    commands = {}
    bundles = {}
    for cc in ("gcc", "clang"):
        bundle = out / (cc + ".albundle")
        common.output(cli, "--json", "build", HERE / "graph.al", "-o", bundle, env={**os.environ, "CC": cc})
        manifest = json.loads((bundle / "manifest.json").read_text())
        commands[f"agentlang ({cc})"] = [str(host), str(bundle / manifest["binary"])]
        bundles[cc] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    cpp, rust, go, zigobj, zig, classes = (out / name for name in ("cpp", "rust", "go", "zig.o", "zig", "classes"))
    common.output("g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                  HERE / "graph.cpp", "-o", cpp)
    common.output("rustc", "--edition=2024", "-C", "opt-level=2", HERE / "graph.rs", "-o", rust)
    common.output("go", "build", "-o", go, HERE / "graph.go")
    common.output("zig", "build-obj", "-O", "ReleaseFast", f"-femit-bin={zigobj}", HERE / "graph.zig")
    common.output("gcc", *steady.HOST_FLAGS, HERE / "zig_main.c", zigobj, "-o", zig)
    classes.mkdir()
    common.output("javac", "-d", classes, HERE / "GraphJava.java")
    commands.update({"C++": [str(cpp)], "Rust": [str(rust)], "Go": [str(go)], "Zig": [str(zig)],
                     "Java": ["java", "-cp", str(classes), "GraphJava"],
                     "Node.js": ["node", str(HERE / "graph.js")],
                     "Python": [sys.executable, "-IB", str(HERE / "graph.py")]})
    return commands, launcher, bundles


def sample(command, launcher, counters, expected):
    process = subprocess.run([str(launcher), "1" if counters else "0", *map(str, command)],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if process.returncode:
        raise RuntimeError(f"{command[0]} failed ({process.returncode}): {process.stderr}")
    result = json.loads(process.stdout)
    if result.get("checksum") != expected["checksum"]:
        raise ValueError(f"{command[0]} checksum mismatch: {result.get('checksum')} != {expected['checksum']}")
    if result.get("order") != expected["order"]:
        actual = result.get("order", [])
        mismatch = next((i for i, (a, b) in enumerate(zip(actual, expected["order"])) if a != b), min(len(actual), len(expected["order"])))
        raise ValueError(f"{command[0]} visitation order mismatch at {mismatch} (lengths {len(actual)}, {len(expected['order'])})")
    if result.get("path") != expected["path"]:
        raise ValueError(f"{command[0]} reconstructed path mismatch")
    if not isinstance(result.get("elapsed_ns"), int) or result["elapsed_ns"] <= 0:
        raise ValueError(f"{command[0]} invalid elapsed time")
    # Digests are for compact reporting only; both complete sequences were compared above.
    for name in ("order", "path"):
        values = result.pop(name)
        result[name + "_sha256"] = hashlib.sha256(b"".join(v.to_bytes(4, "little") for v in values)).hexdigest()
        result[name + "_length"] = len(values)
    lines = process.stderr.splitlines()
    rss = [line for line in lines if line.startswith("__AL_PEAK_RSS_KIB__=")]
    perf = [line for line in lines if line.startswith("__GRAPH_PERF__=")]
    if len(rss) != 1 or (len(perf) != 1 if counters else len(perf) != 0):
        raise ValueError(f"{command[0]} missing measurement markers: {process.stderr}")
    result["peak_rss_kib"] = int(rss[0].split("=", 1)[1])
    if result["peak_rss_kib"] <= 0:
        raise ValueError(f"{command[0]} invalid peak RSS")
    result["counters"] = json.loads(perf[0].split("=", 1)[1]) if counters else None
    if counters:
        if set(result["counters"]) != {"branches", "branch_misses", "cache_references", "cache_misses"}:
            raise ValueError(f"{command[0]} incomplete hardware counters")
        for name, count in result["counters"].items():
            if count["value"] < 0 or count["running_ns"] <= 0 or count["enabled_ns"] < count["running_ns"]:
                raise ValueError(f"{command[0]} invalid {name} counter")
            count["scaled"] = count["value"] * count["enabled_ns"] / count["running_ns"]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", nargs="+", type=int, choices=oracle.SIZES, default=[10000, 50000, 200000])
    parser.add_argument("--modes", nargs="+", choices=oracle.MODES, default=list(oracle.MODES))
    parser.add_argument("--rounds", type=int, default=18, help="18 rounds gives a full forward/reverse rotation")
    parser.add_argument("--counters", action="store_true", help="require process-wide hardware cache and branch counters")
    args = parser.parse_args()
    if args.rounds < 1 or args.cpu not in os.sched_getaffinity(0):
        parser.error("rounds must be positive and CPU must be in the affinity mask")
    os.sched_setaffinity(0, {args.cpu})
    tools = {}
    for tool in ("gcc", "g++", "clang", "rustc", "go", "zig", "java", "javac", "node"):
        flag = "-version" if tool in ("java", "javac") else ("version" if tool in ("go", "zig") else "--version")
        tools[tool] = common.output(tool, flag, stderr=subprocess.STDOUT).splitlines()[0]
    tools["java_vm"] = common.output("java", "-version", stderr=subprocess.STDOUT).splitlines()[-1]
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    sources = sorted(p for p in HERE.iterdir() if p.is_file()) + [ROOT / "bench/harness/bench_host.c"]
    report = {"schema_version": 1, "revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "started_utc": datetime.now(timezone.utc).isoformat(), "cpu": args.cpu, "rounds": args.rounds,
              "counters_requested": args.counters, "tools": tools, "kernel": platform.release(),
              "flags": {"agentlang_cc": ["gcc", "clang"], "host": common.steady.HOST_FLAGS,
                        "cpp": ["-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"], "rust": ["--edition=2024", "-C", "opt-level=2"],
                        "zig": ["-O", "ReleaseFast"]},
              "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources},
              "results": {}}
    with tempfile.TemporaryDirectory(prefix="al-graph-") as temp:
        commands, launcher, report["bundles"] = build(Path(temp), args.agentlang.resolve())
        if tuple(commands) != IMPLEMENTATIONS:
            raise AssertionError("unexpected implementations")
        report["conditions_before"] = common.conditions(args.cpu)
        for size in args.sizes:
            for mode in args.modes:
                print(f"graph: {mode} {size} ({args.rounds} rounds)", file=sys.stderr, flush=True)
                expected = oracle.solve(size, mode)
                results = {name: [] for name in IMPLEMENTATIONS}; orders = []
                for number in range(args.rounds):
                    rotation = common.rotation(list(IMPLEMENTATIONS), number); orders.append(rotation)
                    for name in rotation:
                        results[name].append(sample([*commands[name], str(size), str(oracle.MODES.index(mode))], launcher,
                                                    args.counters, expected))
                report["results"][f"{mode}/{size}"] = {
                    "expected_checksum": expected["checksum"], "expected_order_length": len(expected["order"]),
                    "expected_path_length": len(expected["path"]),
                    "order": orders, "implementations": {
                        name: {"median_ns": statistics.median(r["elapsed_ns"] for r in runs),
                               "peak_rss_kib": max(r["peak_rss_kib"] for r in runs),
                               "median_scaled_counters": ({counter: statistics.median(r["counters"][counter]["scaled"] for r in runs)
                                                            for counter in ("branches", "branch_misses", "cache_references", "cache_misses")}
                                                           if args.counters else None), "runs": runs}
                        for name, runs in results.items()}}
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during benchmark")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
