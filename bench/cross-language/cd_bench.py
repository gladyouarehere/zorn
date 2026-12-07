#!/usr/bin/env python3
"""Compare AWFY CD collision detector implementations in the shared benchmark image."""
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
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run as common
from storage_bench import stats

ROOT = HERE.parents[1]
# The collision counts that every AWFY implementation verifies after 200 frames.
ORACLES = {2: 42, 10: 390, 100: 4305, 200: 8655, 250: 10830, 500: 14484, 1000: 14484}
PRIVATE_ENTRY = " private:\n  static size_t benchmark(int32_t numAircrafts) {"
RSS_MARKER = "__AL_PEAK_RSS_KIB__="


def prepare_upstream(out, upstream):
    """Make the private C++ entry point public in a temporary copy; other sources are used in place."""
    cpp = out / "cpp"
    cpp.mkdir()
    text = (upstream / "benchmarks/C++/src/cd.h").read_text()
    if text.count(PRIVATE_ENTRY) != 1:
        raise ValueError(f"unexpected pinned source cd.h: {PRIVATE_ENTRY!r}")
    (cpp / "cd.h").write_text(text.replace(PRIVATE_ENTRY, PRIVATE_ENTRY.replace("private", "public")))
    return cpp


def python_sample(upstream, warmup, samples, aircraft):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from cd import CD

    # The body of upstream's inner_benchmark_loop, keeping the count that it verifies.
    def kernel():
        collisions = CD._benchmark(aircraft)
        if not CD._verify_result(collisions, aircraft):
            raise ValueError(f"CD oracle mismatch: {collisions}")
        return collisions

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def build_cell(out, cli, source):
    """Build bench_host and an agentlang bundle; return the host and the cell's manifest."""
    steady = common.steady
    host = out / "bench_host"
    if not host.exists():
        sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
        providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
        common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                      ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                      "-pthread", "-ldl", "-lm")
    bundle = out / (source.stem + ".albundle")
    common.output(cli, "--json", "build", source, "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    manifest["path"] = bundle / manifest["binary"]
    return host, manifest


def build(out, upstream, cli, warmup, samples):
    cpp = prepare_upstream(out, upstream)
    host, manifest = build_cell(out, cli, HERE / "cd.al")
    launcher = out / "measure"
    common.output("gcc", *common.steady.HOST_FLAGS, HERE / "richards_measure.c", "-o", launcher)
    rust = out / "libcd.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "cd.rs", "-o", rust)
    rust_so = out / "rust.so"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-DAWFY_SIZE=100",
                  "-DAWFY_EXPECTED=1", "-DAWFY_KERNEL", HERE / "reference.cpp", rust, "-o", rust_so)
    cpp_so = out / "cpp.so"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-I", cpp, "-I", upstream / "benchmarks/C++/src",
                  HERE / "cd_ref.cpp", "-o", cpp_so)
    go = out / "cd-go"
    common.output("go", "build", "-o", go, HERE / "cd.go")
    classes = out / "java-classes"
    java_source = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes, "-sourcepath", java_source, java_source / "CD.java", HERE / "CDJava.java")
    native = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    managed = [str(warmup), str(samples)]

    def commands(aircraft):
        size = str(aircraft)
        return {
            "agentlang (arena)": [host, "step", manifest["path"], *native, "--size", size],
            "C++ (upstream)": [host, "ref", cpp_so, *native, "--size", size],
            "Rust": [host, "ref", rust_so, *native, "--size", size],
            "Go": [go, *managed, size],
            "Java (upstream)": ["java", "-cp", classes, "CDJava", *managed, size],
            "Node.js (upstream)": ["node", HERE / "cd.js", upstream / "benchmarks/JavaScript/cd.js", *managed, size],
            "Python (upstream)": [sys.executable, "-IB", __file__, "--python-sample", upstream, *managed, size],
        }

    return commands, launcher, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def sample(command, launcher, expected, samples):
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
         tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        process = subprocess.run([launcher, "0", *command], stdout=stdout, stderr=stderr, check=False)
        stdout.seek(0)
        stderr.seek(0)
        log = stderr.read().splitlines()
        if process.returncode:
            raise RuntimeError(f"CD failed (exit {process.returncode}):\n" + "\n".join(log))
        result = json.load(stdout)
    if not log or not log[-1].startswith(RSS_MARKER):
        raise RuntimeError("CD did not report peak RSS:\n" + "\n".join(log))
    result["peak_rss_kib"] = int(log[-1][len(RSS_MARKER):])
    if result.get("result") != expected or result.get("result_final") != expected:
        raise ValueError(f"CD oracle mismatch: {result}")
    if len(result["ns_per_step"]) != samples or min(result["ns_per_step"]) <= 0:
        raise ValueError(f"incorrect samples: {result}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--aircraft", type=int, choices=sorted(ORACLES), action="append",
                        help="aircraft count with an AWFY oracle; repeat for several (default: 100 and 250)")
    parser.add_argument("--rounds", type=int, default=14, help="balanced rounds per aircraft count")
    parser.add_argument("--samples", type=int, default=10, help="timed invocations per process")
    parser.add_argument("--warmup", type=int, default=10, help="untimed invocations after the first, per process")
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
    sizes = sorted(set(args.aircraft or [100, 250]))
    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions["go"] = common.output("go", "version")
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    names = ("cd.al", "cd.rs", "cd.go", "cd.js", "cd_ref.cpp", "CDJava.java", "cd_bench.py", "reference.cpp",
             "richards_measure.c", "run.py", "storage_bench.py")
    files = [HERE / name for name in names] + [ROOT / name for name in ("bench/harness/bench_host.c", "bench/docker/Dockerfile")]
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "started_utc": datetime.now(timezone.utc).isoformat(), "kernel": platform.release(),
              "cpu": args.cpu, "rounds": args.rounds, "samples_per_round": args.samples, "warmup": args.warmup,
              "invocations_per_process": 1 + args.warmup + args.samples, "frames": 200, "aircraft": sizes,
              "expected_collisions": {str(size): ORACLES[size] for size in sizes},
              "flags": {"cpp": common.CPP_FLAGS, "rust": common.RUST_FLAGS, "host": common.steady.HOST_FLAGS},
              "tools": versions, "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-cd-") as temporary:
        commands, launcher, report["bundle"] = build(Path(temporary), upstream, args.agentlang.resolve(),
                                                       args.warmup, args.samples)
        report["conditions_before"] = common.conditions(args.cpu)
        # The host-wide 1, 5 and 15 minute load averages show contention from other processes.
        report["load_average_before"] = os.getloadavg()
        report["sizes"] = {}
        for size in sizes:
            size_commands = commands(size)
            languages = list(size_commands)
            runs = {language: [] for language in languages}
            order = []
            for number in range(args.rounds):
                order.append(common.rotation(languages, number))
                for language in order[-1]:
                    runs[language].append(sample(size_commands[language], launcher, ORACLES[size], args.samples))
            report["sizes"][str(size)] = {"order": order, "implementations": {
                language: {"latency_ns": stats([ns for run in items for ns in run["ns_per_step"]]),
                           "peak_rss_kib": stats([run["peak_rss_kib"] for run in items]), "runs": items}
                for language, items in runs.items()}}
        report["load_average_after"] = os.getloadavg()
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
    report["finished_utc"] = datetime.now(timezone.utc).isoformat()
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 6 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]))))
    else:
        main()
