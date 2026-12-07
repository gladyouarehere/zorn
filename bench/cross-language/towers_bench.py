#!/usr/bin/env python3
"""Compare AWFY Towers linked-pile implementations on one Linux CPU."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import go_bench
import run as common
from storage_bench import sample, stats

ROOT = HERE.parents[1]
EXPECTED = 8191
DISKS = 13


def python_sample(upstream, warmup, samples):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from towers import Towers

    towers = Towers()

    def kernel():
        moves = towers.benchmark()
        if moves != EXPECTED:
            raise ValueError(f"Towers oracle mismatch: {moves}")
        return moves

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def build(out, upstream, cli, warmup, samples):
    steady = common.steady
    host = out / "bench_host"
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    launcher = out / "storage_rss"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)

    bundle = out / "towers.albundle"
    common.output(cli, "--json", "build", HERE / "towers.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    native_args = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    commands = {"agentlang (arena)": [host, "step", bundle / manifest["binary"], *native_args]}

    for mode in ("heap", "arena"):
        cpp = out / f"cpp-{mode}.so"
        define = "AWFY_TOWERS" if mode == "heap" else "AWFY_TOWERS_ARENA"
        cpp_args = ["g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", f"-DAWFY_SIZE={DISKS}",
                    f"-DAWFY_EXPECTED={EXPECTED}", HERE / "reference.cpp"]
        common.output(*cpp_args, "-isystem", upstream / "benchmarks/C++/src", f"-D{define}", "-o", cpp)
        commands[f"C++ ({mode})"] = [host, "ref", cpp, *native_args]

        rust_lib = out / f"librust-{mode}.a"
        rust_so = out / f"rust-{mode}.so"
        cfg = ["--cfg", "towers_arena"] if mode == "arena" else []
        common.output("rustc", *common.RUST_FLAGS, *cfg, HERE / "towers.rs", "-o", rust_lib)
        common.output(*cpp_args, "-DAWFY_KERNEL", rust_lib, "-o", rust_so)
        commands[f"Rust ({mode})"] = [host, "ref", rust_so, *native_args]

    go, go_build = go_bench.build(out)
    classes = out / "java"
    classes.mkdir()
    java_source = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  *(java_source / f"{name}.java" for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Towers")),
                  HERE / "CrossLanguageJava.java")
    commands["Go"] = [go, "towers", str(DISKS), str(EXPECTED), str(warmup), "1", str(samples)]
    commands["Java (upstream)"] = ["java", *common.JAVA_FLAGS, "-cp", classes, "CrossLanguageJava",
                                   "towers", "upstream", str(DISKS), str(EXPECTED), str(max(1, warmup)), str(samples)]
    commands["Node.js (upstream)"] = ["node", HERE / "towers.js", upstream / "benchmarks/JavaScript",
                                       str(warmup), str(samples)]
    commands["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-sample",
                                      upstream, str(warmup), str(samples)]
    return commands, launcher, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}, go_build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=18)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--warmup", type=int, default=150)
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [tool for tool in ("gcc", "g++", "rustc", "go", "node", "java", "javac") if not shutil.which(tool)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        parser.error("checkout must be at " + common.UPSTREAM)
    dirs = ["benchmarks/C++/src", "benchmarks/Java/src", "benchmarks/JavaScript", "benchmarks/Python"]
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *dirs):
        parser.error("upstream source directories have local changes")

    tools = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    tools.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                  for name in ("java", "javac")})
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    files = [HERE / name for name in ("towers.al", "towers.rs", "towers_arena.hpp", "towers.js",
                                      "towers_bench.py", "reference.cpp", "CrossLanguageJava.java", "storage_bench.py",
                                      "storage_rss.c", "run.py", "go_bench.py", *go_bench.SOURCES)]
    files.append(ROOT / "bench/harness/bench_host.c")
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "disks_moved": DISKS, "expected": EXPECTED, "tools": tools,
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-towers-") as temporary:
        commands, launcher, report["bundle"], report["go"] = build(
            Path(temporary), upstream, args.agentlang.resolve(), args.warmup, args.samples)
        tools["go"] = report["go"]["version"]
        report["conditions_before"] = common.conditions(args.cpu)
        languages = list(commands)
        runs = {language: [] for language in languages}
        report["order"] = []
        for round_number in range(args.rounds):
            order = common.rotation(languages, round_number)
            report["order"].append(order)
            for language in order:
                if language == "Go":
                    result = go_bench.sample(commands[language], launcher)
                    if (result.get("result"), result.get("result_final")) != (EXPECTED, EXPECTED):
                        raise ValueError(f"Towers oracle mismatch: {result}")
                else:
                    result = sample(commands[language], launcher, java=language == "Java (upstream)",
                                    expected=EXPECTED, workload="Towers")
                if len(result["ns_per_step"]) != args.samples:
                    raise ValueError(f"{language}: incorrect sample count")
                runs[language].append(result)
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
        report["implementations"] = {
            language: {"latency_ns": stats([ns for run in samples for ns in run["ns_per_step"]]),
                       "peak_rss_kib": stats([run["peak_rss_kib"] for run in samples]), "runs": samples}
            for language, samples in runs.items()
        }
        for metric in ("cold_startup_ns", "cold_process_ns"):
            report["implementations"]["Go"][metric] = stats([run[metric] for run in runs["Go"]])
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]))))
    else:
        main()
