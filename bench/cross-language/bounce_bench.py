#!/usr/bin/env python3
"""Compare AWFY Bounce implementations on one Linux CPU."""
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
BALLS = 100
TICKS = 50
EXPECTED = 1331


def python_sample(upstream, warmup, samples):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from bounce import Bounce

    bounce = Bounce()

    def check(result):
        if result != EXPECTED:
            raise ValueError(f"Bounce oracle mismatch: {result}")

    first = bounce.benchmark()
    check(first)
    for _ in range(warmup):
        check(bounce.benchmark())
    times = []
    last = first
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = bounce.benchmark()
        elapsed = time.perf_counter_ns() - start
        check(last)
        times.append(elapsed)
    return {"result": first, "result_final": last, "ns_per_step": times}


def build(out, upstream, cli, warmup, samples):
    host = common.build_bench_host(out)
    launcher = out / "storage_rss"
    common.output("gcc", *common.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)

    bundle = out / "bounce.albundle"
    common.output(cli, "--json", "build", HERE / "bounce.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    # The host's numeric comparator is exact here: the integer count is at most 5,000.
    native_args = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup),
                   "--validate", "1", "--expect-f64", str(EXPECTED), "0"]
    commands = {"agentlang": [host, "step", bundle / manifest["binary"], *native_args]}

    rust = out / "libbounce.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "bounce.rs", "-o", rust)
    for label, name, flags in (
        ("C++ (upstream)", "cpp-upstream", ["-DAWFY_BOUNCE"]),
        ("C++ (matched)", "cpp-matched", ["-DAWFY_MATCHED_BOUNCE"]),
        ("Rust", "rust", ["-DAWFY_KERNEL", rust]),
    ):
        target = out / f"{name}.so"
        common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref",
                      "-isystem", upstream / "benchmarks/C++/src", f"-DAWFY_SIZE={BALLS}",
                      HERE / "reference.cpp", *flags, "-o", target)
        commands[label] = [host, "ref", target, *native_args]

    go, go_build = go_bench.build(out)
    commands["Go"] = [go, "bounce", str(BALLS), str(EXPECTED), str(warmup), "1", str(samples)]
    classes = out / "java"
    classes.mkdir()
    java = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  *(java / f"{name}.java" for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Bounce", "som/Random")),
                  HERE / "CrossLanguageJava.java")
    commands["Java (upstream)"] = ["java", *common.JAVA_FLAGS, "-cp", classes, "CrossLanguageJava",
                                   "bounce", "upstream", str(BALLS), str(EXPECTED), str(max(1, warmup)), str(samples)]
    commands["Node.js (upstream)"] = ["node", HERE / "bounce.js", upstream / "benchmarks/JavaScript",
                                     str(warmup), str(samples)]
    commands["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-sample",
                                    upstream, str(warmup), str(samples)]
    identity = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    return commands, launcher, identity, go_build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path,
                        default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=8)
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
    files = [HERE / name for name in ("bounce.al", "bounce.rs", "bounce.hpp", "bounce.js",
                                      "bounce_bench.py", "reference.cpp", "CrossLanguageJava.java",
                                      "storage_bench.py", "storage_rss.c", "run.py", "go_bench.py",
                                      *go_bench.SOURCES)]
    files.append(ROOT / "bench/harness/bench_host.c")
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "balls": BALLS, "ticks": TICKS, "expected": EXPECTED, "tools": tools,
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-bounce-") as temporary:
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
                        raise ValueError(f"Bounce oracle mismatch: {result}")
                else:
                    result = sample(commands[language], launcher, java=language == "Java (upstream)",
                                    expected=EXPECTED, workload="Bounce")
                if len(result["ns_per_step"]) != args.samples:
                    raise ValueError(f"{language}: incorrect sample count")
                runs[language].append(result)
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
        report["implementations"] = {
            language: {"latency_ns": stats([ns for run in language_runs for ns in run["ns_per_step"]]),
                       "peak_rss_kib": stats([run["peak_rss_kib"] for run in language_runs]), "runs": language_runs}
            for language, language_runs in runs.items()
        }
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]))))
    else:
        main()
