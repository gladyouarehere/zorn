#!/usr/bin/env python3
"""Compare AWFY Storage allocation and teardown on one Linux CPU."""
import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import go_bench
import run as common

ROOT = HERE.parents[1]
EXPECTED = 5461


def stats(values):
    ordered = sorted(values)
    median = statistics.median(ordered)
    p95 = ordered[math.ceil(len(ordered) * 0.95) - 1]
    p99 = ordered[math.ceil(len(ordered) * 0.99) - 1]
    return {"median": median, "p95": p95, "p99": p99, "p99_minus_median": p99 - median,
            "min": ordered[0], "max": ordered[-1]}


def python_sample(upstream, warmup, samples):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from storage import Storage
    from som.random import Random

    def kernel():
        workload = Storage()
        random = Random()
        root = workload._build_tree_depth(7, random)
        if workload._count != EXPECTED or random._seed != 37891 or len(root) != 4:
            raise ValueError("Storage oracle mismatch")
        return workload._count

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def sample(command, launcher, java=False, *, expected=EXPECTED, workload="Storage"):
    command = [launcher, *command]
    if java:
        result = common.java_sample(command)
        result["ns_per_step"] = result["steady_ns"]
        log = result["gc_log"]
    else:
        with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
             tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
            process = subprocess.Popen(command, stdout=stdout, stderr=stderr, text=True)
            process.wait()
            stdout.seek(0)
            stderr.seek(0)
            log = stderr.read().splitlines()
            if process.returncode:
                raise RuntimeError(f"{workload} benchmark failed (exit {process.returncode}):\n" + "\n".join(log))
            result = json.load(stdout)
    marker = go_bench.RSS_MARKER
    if not log or not log[-1].startswith(marker):
        raise RuntimeError(f"{workload} benchmark did not report peak RSS")
    result["peak_rss_kib"] = int(log.pop()[len(marker):])
    if result.get("result") != expected or result.get("result_final") != expected:
        raise ValueError(f"{workload} oracle mismatch: {result}")
    return result


def build(out, upstream, cli, warmup, samples):
    host = out / "bench_host"
    steady = common.steady
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", out / "storage_rss")

    bundle = out / "storage.albundle"
    common.output(cli, "--json", "build", HERE / "storage.al", "-o", bundle,
                  env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    rust = out / "libstorage.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "storage.rs", "-o", rust)
    references = {}
    for label, flags in (("C++ (upstream)", ["-DAWFY_STORAGE"]),
                         ("Rust", ["-DAWFY_KERNEL", str(rust)])):
        target = out / ("cpp.so" if label.startswith("C++") else "rust.so")
        common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref",
                      "-I", upstream / "benchmarks/C++/src", "-DAWFY_SIZE=7",
                      "-DAWFY_EXPECTED=5461", HERE / "reference.cpp", *flags, "-o", target)
        references[label] = target

    go, go_build = go_bench.build(out)
    classes = out / "java"
    classes.mkdir()
    java_source = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  *(java_source / f"{name}.java" for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Storage")),
                  java_source / "som/Random.java", HERE / "CrossLanguageJava.java")

    native_args = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    commands = {"agentlang (fresh domain)": [host, "domain", bundle / manifest["binary"], *native_args]}
    commands.update({label: [host, "ref", target, *native_args] for label, target in references.items()})
    commands["Go"] = [go, "storage", "7", str(EXPECTED), str(warmup), "1", str(samples)]
    commands["Java (upstream)"] = ["java", *common.JAVA_FLAGS, "-cp", classes, "CrossLanguageJava",
                                   "storage", "upstream", "7", str(EXPECTED), str(max(1, warmup)), str(samples)]
    commands["Node.js (upstream)"] = ["node", HERE / "storage.js", upstream / "benchmarks/JavaScript",
                                       str(warmup), str(samples)]
    commands["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-sample",
                                      upstream, str(warmup), str(samples)]
    return commands, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}, go_build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=14)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--warmup", type=int, default=150)
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [name for name in ("gcc", "g++", "rustc", "go", "node", "java", "javac") if not shutil.which(name)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        parser.error("checkout must be at " + common.UPSTREAM)
    dirs = ["benchmarks/C++/src", "benchmarks/Python", "benchmarks/JavaScript", "benchmarks/Java/src"]
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *dirs):
        parser.error("upstream source directories have local changes")

    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    files = [HERE / name for name in ("storage.al", "storage.rs", "storage.js", *go_bench.SOURCES, "go_bench.py",
                                      "storage_bench.py", "storage_rss.c", "reference.cpp", "CrossLanguageJava.java")]
    files.append(ROOT / "bench/harness/bench_host.c")
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "expected": EXPECTED, "tools": versions, "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    with tempfile.TemporaryDirectory(prefix="al-storage-") as temporary:
        os.sched_setaffinity(0, {args.cpu})
        out = Path(temporary)
        commands, report["bundle"], report["go"] = build(out, upstream, args.agentlang.resolve(), args.warmup, args.samples)
        versions["go"] = report["go"]["version"]
        report["conditions_before"] = common.conditions(args.cpu)
        languages = list(commands)
        runs = {language: [] for language in languages}
        report["order"] = []
        for round_number in range(args.rounds):
            order = common.rotation(languages, round_number)
            report["order"].append(order)
            for language in order:
                launcher = out / "storage_rss"
                if language == "Go":
                    result = go_bench.sample(commands[language], launcher)
                    if (result.get("result"), result.get("result_final")) != (EXPECTED, EXPECTED):
                        raise ValueError(f"Storage oracle mismatch: {result}")
                else:
                    result = sample(commands[language], launcher, java=language.startswith("Java "))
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
