#!/usr/bin/env python3
"""Compare AWFY List linked-list recursion on one Linux CPU."""
import argparse
import gc
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import tracemalloc
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import go_bench
import run as common
from storage_bench import sample, stats

ROOT = HERE.parents[1]
EXPECTED = 10


def python_kernel(upstream):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from list import List
    workload = List()
    def kernel():
        result = workload.benchmark()
        if result != EXPECTED:
            raise ValueError(f"List oracle mismatch: {result}")
        return result
    return kernel


def python_sample(upstream, warmup, samples):
    kernel = python_kernel(upstream)
    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def python_memory(upstream):
    kernel = python_kernel(upstream)
    gc.collect()
    tracemalloc.start()
    result = kernel()
    _, peak = tracemalloc.get_traced_memory()
    tracemalloc.stop()
    return {"result": result, "peak_heap_bytes": peak}


def build(out, upstream, cli, warmup, samples):
    steady = common.steady
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    base = ["gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref"]
    host = out / "bench_host"
    common.output(*base, ROOT / "bench/harness/bench_host.c", *sources, *providers,
                  "-o", host, "-pthread", "-ldl", "-lm")
    probe = out / "domain_probe"
    common.output(*base, "-DAL_BENCH_DOMAIN_PEAK", ROOT / "bench/harness/bench_host.c",
                  HERE / "list_domain_probe.c", *sources, *providers, "-o", probe,
                  "-Wl,--wrap=al_domain_alloc", "-pthread", "-ldl", "-lm")
    launcher = out / "storage_rss"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)
    bundle = out / "list.albundle"
    common.output(cli, "--json", "build", HERE / "list.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    native_args = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    cell = bundle / manifest["binary"]
    commands = {"agentlang (arena)": [host, "domain", cell, *native_args]}
    memory = {"agentlang (arena)": [probe, "domain", cell, "--steps", "1", "--samples", "1", "--warmup", "0", "--validate", "1"]}

    cpp_base = ["g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-isystem", upstream / "benchmarks/C++/src",
                "-DAWFY_SIZE=15", "-DAWFY_EXPECTED=10", HERE / "reference.cpp"]
    for name, define in (("C++ (upstream)", "AWFY_LIST"), ("C++ (matched arena)", "AWFY_LIST_ARENA")):
        target = out / ("upstream.so" if name == "C++ (upstream)" else "matched.so")
        common.output(*cpp_base, "-D" + define, "-o", target)
        commands[name] = [host, "ref", target, *native_args]
        executable = out / ("upstream-memory" if name == "C++ (upstream)" else "matched-memory")
        flags = ["-DLIST_UPSTREAM"] if name == "C++ (upstream)" else []
        common.output("g++", "-std=c++17", "-O2", "-isystem", upstream / "benchmarks/C++/src",
                      *flags, HERE / "list_heap.cpp", "-o", executable)
        memory[name] = [executable]

    rust_lib, rust_so, rust_memory = out / "liblist.a", out / "rust.so", out / "rust-memory"
    common.output("rustc", *common.RUST_FLAGS, HERE / "list.rs", "-o", rust_lib)
    common.output(*cpp_base, "-DAWFY_KERNEL", rust_lib, "-o", rust_so)
    common.output("rustc", "--edition=2024", "-C", "opt-level=2", "--cfg", "list_profile",
                  HERE / "list.rs", "-o", rust_memory)
    commands["Rust"] = [host, "ref", rust_so, *native_args]
    memory["Rust"] = [rust_memory]

    go, go_build = go_bench.build(out)
    classes = out / "java"
    classes.mkdir()
    java_source = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  *(java_source / f"{name}.java" for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "List")),
                  HERE / "CrossLanguageJava.java", HERE / "ListMemory.java")
    commands["Go"] = [go, "list", "15", str(EXPECTED), str(warmup), "1", str(samples)]
    memory["Go"] = [go, "list-memory"]
    commands["Java (upstream)"] = ["java", *common.JAVA_FLAGS, "-cp", classes, "CrossLanguageJava",
                                   "list", "upstream", "15", str(EXPECTED), str(max(1, warmup)), str(samples)]
    agent_manifest = out / "agent.mf"
    agent_manifest.write_text("Premain-Class: ListMemory\n\n")
    agent_jar = out / "list-agent.jar"
    common.output("jar", "--create", "--file", agent_jar, "--manifest", agent_manifest,
                  "-C", classes, "ListMemory.class")
    memory["Java (upstream)"] = ["java", f"-javaagent:{agent_jar}", "-cp", classes, "ListMemory"]
    commands["Node.js (upstream)"] = ["node", HERE / "list.js", upstream / "benchmarks/JavaScript", str(warmup), str(samples)]
    memory["Node.js (upstream)"] = ["node", "--expose-gc", HERE / "list.js", upstream / "benchmarks/JavaScript", "--memory"]
    commands["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-sample", upstream, str(warmup), str(samples)]
    memory["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-memory", upstream]
    return commands, memory, launcher, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}, go_build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=16)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--warmup", type=int, default=150)
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [tool for tool in ("gcc", "g++", "rustc", "go", "node", "java", "javac", "jar") if not shutil.which(tool)]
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
    files = [HERE / name for name in ("list.al", "list.rs", "list.go", "list_arena.hpp", "list.js", "ListMemory.java",
                                      "list_bench.py", "list_domain_probe.c", "list_heap.cpp", "reference.cpp",
                                      "CrossLanguageJava.java", "storage_bench.py", "storage_rss.c", "run.py",
                                      "go_bench.py", *go_bench.SOURCES)]
    files.append(ROOT / "bench/harness/bench_host.c")
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "list_lengths": [15, 10, 6], "expected": EXPECTED, "tools": tools,
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-list-") as temporary:
        commands, memory, launcher, report["bundle"], report["go"] = build(
            Path(temporary), upstream, args.agentlang.resolve(), args.warmup, args.samples)
        tools["go"] = report["go"]["version"]
        report["memory"] = {}
        for language, command in memory.items():
            lines = common.output(*command).splitlines()
            result = json.loads(lines[-1])
            if result.get("result") != EXPECTED:
                raise ValueError(f"{language}: memory probe oracle mismatch: {result}")
            metric = "peak_domain_bytes" if language == "agentlang (arena)" else "peak_heap_bytes"
            if result.get(metric, 0) <= 0:
                raise ValueError(f"{language}: invalid memory probe: {result}")
            report["memory"][language] = result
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
                        raise ValueError(f"List oracle mismatch: {result}")
                else:
                    result = sample(commands[language], launcher, java=language == "Java (upstream)",
                                    expected=EXPECTED, workload="List")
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
    elif len(sys.argv) == 3 and sys.argv[1] == "--python-memory":
        print(json.dumps(python_memory(Path(sys.argv[2]))))
    else:
        main()
