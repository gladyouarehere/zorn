#!/usr/bin/env python3
"""Compare Richards scheduler implementations in the shared benchmark image."""
import argparse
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
sys.path.insert(0, str(HERE))
import run as common
from storage_bench import stats

ROOT = HERE.parents[1]
# Both are the actual queue/hold counts for the specified idle iterations.
ORACLES = {1000: (2322, 928), 10000: (23246, 9297)}


def packed(pair):
    return (pair[0] << 32) | pair[1]


def replace_once(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"unexpected pinned source {path.name}: {old!r}")
    path.write_text(text.replace(old, new))


def prepare_upstream(out, upstream, idle):
    """Change only the idle input and return both counters from temporary copies."""
    cpp = out / "cpp"
    cpp.mkdir()
    cpp_src = upstream / "benchmarks/C++/src"
    for name in ("richards.h", "richards.cpp"):
        shutil.copyfile(cpp_src / name, cpp / name)
    header = cpp / "richards.h"
    replace_once(header, "int32_t _count{10000};", f"int32_t _count{{{idle}}};")
    replace_once(header, "bool start() {", "uint64_t start() {")
    replace_once(header, "return _queuePacketCount == 23246 && _holdCount == 9297;",
                 "return (uint64_t(_queuePacketCount) << 32) | uint64_t(_holdCount);")
    replace_once(header, "const bool result = scheduler->start();", "const uint64_t result = scheduler->start();")

    java = out / "java-src"
    shutil.copytree(upstream / "benchmarks/Java/src/richards", java / "richards")
    replace_once(java / "richards/IdleTaskDataRecord.java", "count = 10000;", f"count = {idle};")
    scheduler = java / "richards/Scheduler.java"
    replace_once(scheduler, "public boolean start()", "public long start()")
    replace_once(scheduler, "return queuePacketCount == 23246 && holdCount == 9297;",
                 "return ((long) queuePacketCount << 32) | (holdCount & 0xffffffffL);")

    js = out / "js"
    js.mkdir()
    for name in ("richards.js", "benchmark.js"):
        shutil.copyfile(upstream / "benchmarks/JavaScript" / name, js / name)
    replace_once(js / "richards.js", "this.count = 10000;", f"this.count = {idle};")
    replace_once(js / "richards.js", "return this.queuePacketCount === 23246 && this.holdCount === 9297;",
                 "return this.queuePacketCount * 4294967296 + this.holdCount;")

    py = out / "richards.py"
    shutil.copyfile(upstream / "benchmarks/Python/richards.py", py)
    replace_once(py, "self.count = 10_000", f"self.count = {idle}")
    replace_once(py, "return self._queue_count == 23_246 and self._hold_count == 9297",
                 "return (self._queue_count << 32) | self._hold_count")
    return cpp, java, js / "richards.js", py


def python_sample(source, upstream, warmup, samples, expected):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    spec = importlib.util.spec_from_file_location("richards_reference", source)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    richards = module.Richards()

    def kernel():
        value = richards.benchmark()
        if value != expected:
            raise ValueError(f"Richards oracle mismatch: {value}")
        return value

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def build(out, upstream, cli, warmup, java_warmup, samples, idle):
    cpp, java_src, js, py = prepare_upstream(out, upstream, idle)
    steady = common.steady
    host = out / "bench_host"
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    launcher = out / "richards_measure"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "richards_measure.c", "-o", launcher)
    bundle = out / "richards.albundle"
    common.output(cli, "--json", "build", HERE / "richards.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    rust = out / "librichards.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "richards.rs", "-o", rust)
    rust_so = out / "rust.so"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-DAWFY_SIZE=1000",
                  "-DAWFY_EXPECTED=1", "-DAWFY_KERNEL", HERE / "reference.cpp", rust, "-o", rust_so)
    cpp_so = out / "cpp.so"
    cpp_src = upstream / "benchmarks/C++/src"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-I", cpp, "-I", cpp_src,
                  HERE / "richards_ref.cpp", cpp / "richards.cpp", cpp_src / "memory/object_tracker.cpp", "-o", cpp_so)
    go = out / "richards-go"
    common.output("go", "build", "-o", go, HERE / "richards.go")
    classes = out / "java-classes"
    classes.mkdir()
    base_java = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  *(base_java / f"{name}.java" for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Richards")),
                  *sorted((java_src / "richards").glob("*.java")), HERE / "CrossLanguageJava.java")
    expected = packed(ORACLES[idle])
    native = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    commands = {
        "agentlang (arena)": [host, "step", bundle / manifest["binary"], *native, "--size", str(idle)],
        "C++ (upstream)": [host, "ref", cpp_so, *native],
        "Rust": [host, "ref", rust_so, *native, "--size", str(idle)],
        "Go": [go, str(warmup), str(samples), str(idle)],
        "Java (upstream)": ["java", *common.JAVA_FLAGS, "-cp", classes, "CrossLanguageJava", "richards",
                            "upstream", str(idle), str(expected), str(java_warmup), str(samples)],
        "Node.js (upstream)": ["node", HERE / "richards.js", js, str(warmup), str(samples), str(expected)],
        "Python (upstream)": [sys.executable, "-IB", __file__, "--python-sample", py, upstream,
                              str(warmup), str(samples), str(expected)],
    }
    return commands, launcher, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def sample(command, launcher, counters, java, expected):
    wrapped = [launcher, "1" if counters else "0", *command]
    if java:
        result = common.java_sample(wrapped)
        result["ns_per_step"] = result["steady_ns"]
        log = result["gc_log"]
    else:
        with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
             tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
            process = subprocess.Popen(wrapped, stdout=stdout, stderr=stderr, text=True)
            process.wait()
            stdout.seek(0)
            stderr.seek(0)
            log = stderr.read().splitlines()
            if process.returncode:
                raise RuntimeError(f"Richards failed (exit {process.returncode}):\n" + "\n".join(log))
            result = json.load(stdout)
    rss = "__AL_PEAK_RSS_KIB__="
    if not log or not log[-1].startswith(rss):
        raise RuntimeError("Richards did not report peak RSS")
    result["peak_rss_kib"] = int(log.pop()[len(rss):])
    # The marker follows an intentionally blank separator in stderr.
    while log and not log[-1]:
        log.pop()
    marker = "__RICHARDS_PERF__="
    result["branch_counters"] = None
    if counters:
        if not log or not log[-1].startswith(marker):
            raise RuntimeError("Richards did not report branch counters")
        result["branch_counters"] = json.loads(log.pop()[len(marker):])
    if result.get("result") != expected or result.get("result_final") != expected:
        raise ValueError(f"Richards oracle mismatch: {result}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--idle-count", type=int, choices=sorted(ORACLES), default=1000)
    parser.add_argument("--rounds", type=int, default=14)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--warmup", type=int, default=150)
    parser.add_argument("--java-warmup", type=int, default=1000, help="maximum Java warmup calls, including the first")
    parser.add_argument("--branch-counters", action="store_true", help="require process-wide Linux hardware branch counters")
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0 or args.java_warmup < 1:
        parser.error("rounds, samples and java-warmup must be positive; warmup must be nonnegative")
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
    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions["go"] = common.output("go", "version")
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    names = ("richards.al", "richards.rs", "richards.go", "richards.js", "richards_ref.cpp", "richards_measure.c",
             "richards_bench.py", "reference.cpp", "CrossLanguageJava.java", "run.py", "storage_bench.py")
    files = [HERE / name for name in names] + [ROOT / "bench/harness/bench_host.c"]
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "started_utc": datetime.now(timezone.utc).isoformat(), "kernel": platform.release(),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "java_warmup_cap": args.java_warmup,
              "idle_count": args.idle_count, "expected_queue_count": ORACLES[args.idle_count][0],
              "expected_hold_count": ORACLES[args.idle_count][1], "branch_counters_requested": args.branch_counters,
              "flags": {"cpp": common.CPP_FLAGS, "rust": common.RUST_FLAGS,
                        "host": common.steady.HOST_FLAGS, "java": common.JAVA_FLAGS},
              "tools": versions, "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-richards-") as temporary:
        commands, launcher, report["bundle"] = build(Path(temporary), upstream, args.agentlang.resolve(),
                                                       args.warmup, args.java_warmup, args.samples, args.idle_count)
        report["conditions_before"] = common.conditions(args.cpu)
        languages = list(commands)
        runs = {language: [] for language in languages}
        report["order"] = []
        for number in range(args.rounds):
            order = languages if (number // len(languages)) % 2 == 0 else languages[::-1]
            offset = number % len(languages)
            order = order[offset:] + order[:offset]
            report["order"].append(order)
            for language in order:
                result = sample(commands[language], launcher, args.branch_counters,
                                language == "Java (upstream)", packed(ORACLES[args.idle_count]))
                if len(result["ns_per_step"]) != args.samples:
                    raise ValueError(f"{language}: incorrect sample count")
                result["invocations_in_process"] = (len(result["warmup_ns"]) if language == "Java (upstream)"
                                                     else 1 + args.warmup) + args.samples
                if args.branch_counters:
                    counts = result["branch_counters"]
                    branches = counts["branches"] * counts["branches_enabled_ns"] / counts["branches_running_ns"]
                    misses = counts["branch_misses"] * counts["misses_enabled_ns"] / counts["misses_running_ns"]
                    if branches <= 0:
                        raise ValueError(f"{language}: no branch instructions counted")
                    result["branch_misses_per_invocation_estimate"] = misses / result["invocations_in_process"]
                    result["branch_miss_rate_estimate"] = misses / branches
                runs[language].append(result)
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
        report["implementations"] = {}
        for language, runs_for_language in runs.items():
            item = {"latency_ns": stats([ns for run in runs_for_language for ns in run["ns_per_step"]]),
                    "peak_rss_kib": stats([run["peak_rss_kib"] for run in runs_for_language]), "runs": runs_for_language}
            if args.branch_counters:
                item["branch_misses_process"] = stats([run["branch_counters"]["branch_misses"] for run in runs_for_language])
                item["branches_process"] = stats([run["branch_counters"]["branches"] for run in runs_for_language])
                item["branch_misses_per_invocation_estimate"] = stats(
                    [run["branch_misses_per_invocation_estimate"] for run in runs_for_language])
                item["branch_miss_rate_estimate"] = stats([run["branch_miss_rate_estimate"] for run in runs_for_language])
            report["implementations"][language] = item
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 7 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), Path(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]))))
    else:
        main()
