#!/usr/bin/env python3
"""Measure retained and short-lived 4 KiB tables across language runtimes."""
import argparse
import hashlib
import json
import math
import os
import platform
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / "memory"
sys.path.insert(0, str(HERE))
import run as common

MIB = 1024 * 1024
BLOCK = 4096
RSS_MARKER = "__AL_PEAK_RSS_KIB__="
GC_PAUSE = re.compile(r"\bPause\b.*?([0-9]+(?:\.[0-9]+)?)ms\s*$")
GO_GC = re.compile(r"^gc \d+ @.*?:\s*([0-9.]+)\+[0-9.]+\+([0-9.]+) ms clock,")


def stats(values):
    ordered = sorted(values)
    if not ordered:
        raise ValueError("statistics require samples")
    return {"count": len(ordered), "median": statistics.median(ordered),
            "p99": ordered[math.ceil(0.99 * len(ordered)) - 1],
            "p99_9": ordered[math.ceil(0.999 * len(ordered)) - 1],
            "min": ordered[0], "max": ordered[-1]}


def pss_kib(pid):
    # Sampling occurs while the child is blocked at a checkpoint and its table is live.
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[0] == "Pss:" and parts[2] == "kB":
            value = int(parts[1])
            if value > 0:
                return value
    raise RuntimeError(f"PSS unavailable for pid {pid}")


def build(out, cli):
    steady = common.steady
    run = common.output
    host = out / "agent-memory"
    sources = [ROOT / "runtime/src" / (name + ".c") for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    run("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
        SRC / "agent_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
    bundle = out / "memory.albundle"
    run(cli, "--json", "build", SRC / "workload.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    watch = out / "watch"
    run("gcc", *steady.HOST_FLAGS, SRC / "watch.c", "-o", watch)
    native_obj = out / "native.o"
    run("gcc", *steady.HOST_FLAGS, "-c", SRC / "native.c", "-o", native_obj)
    cpp = out / "cpp"
    run("g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
        SRC / "table.cpp", native_obj, "-o", cpp)
    rustlib = out / "librust_table.a"
    run("rustc", "--edition=2024", "-C", "opt-level=2", "--crate-type=staticlib",
        SRC / "table.rs", "-o", rustlib)
    rust = out / "rust"
    run("gcc", native_obj, rustlib, "-o", rust, "-ldl", "-lpthread", "-lm")
    ziglib = out / "libzig_table.a"
    run("zig", "build-lib", *common.ZIG_FLAGS, "-O", "ReleaseSafe", "-lc", "--cache-dir", out / "zig-cache",
        f"-femit-bin={ziglib}", SRC / "table.zig")
    zig = out / "zig"
    run("gcc", native_obj, ziglib, "-o", zig, "-ldl", "-lpthread", "-lm")
    go = out / "go-memory"
    go_env = {**os.environ, "GOENV": "off", "GOFLAGS": "", "GOEXPERIMENT": "",
              "GOTOOLCHAIN": "local", "CGO_ENABLED": "0"}
    run("go", "build", "-trimpath", "-buildvcs=false", "-o", go, SRC / "memory.go", env=go_env)
    classes = out / "java"
    classes.mkdir()
    run("javac", "-d", classes, SRC / "MemoryJava.java")
    commands = {"agentlang": [host, bundle / manifest["binary"]], "C++": [cpp], "Rust": [rust],
                "Zig": [zig], "Go": [go], "Node.js": ["node", SRC / "memory.js"],
                "Python": [sys.executable, "-IB", SRC / "memory.py"]}
    for collector in ("G1GC", "ZGC", "SerialGC"):
        for profile in ("default", "tuned"):
            flags = ["-XX:+Use" + collector, "-Xlog:gc:stderr:uptimemillis,level,tags"]
            if profile == "tuned":
                flags.extend(["-Xms512m", "-Xmx512m"])
            commands[f"Java {collector} {profile}"] = ["java", *flags, "-cp", classes, "MemoryJava"]
    return watch, commands, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def sample(watch, command, count, warmup, samples, label):
    env = os.environ.copy()
    if label == "Go":
        env["GODEBUG"] = "gctrace=1"
    args = [str(x) for x in (watch, *command, count, warmup, samples)]
    expected = count * 3
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=stderr, text=True, env=env, start_new_session=True)
        try:
            pid = json.loads(process.stdout.readline())["pid"]
            checkpoints = {}
            for phase in ("retained", "transient"):
                item = json.loads(process.stdout.readline())
                if item.get("phase") != phase or item.get("checksum") != expected:
                    raise ValueError(f"{label}: incorrect {phase} checkpoint: {item}")
                item["pss_kib"] = pss_kib(pid)
                checkpoints[phase] = item
                process.stdin.write("\n")
                process.stdin.flush()
            result = json.loads(process.stdout.readline())
            process.stdin.close()
            remainder = process.stdout.read()
            code = process.wait()
        except BaseException as exc:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
            stderr.seek(0)
            detail = stderr.read()
            if detail:
                exc.add_note(f"{label} stderr:\n{detail}")
            raise
        finally:
            try:
                process.stdin.close()
            except BrokenPipeError:
                pass
            process.stdout.close()
        stderr.seek(0)
        log = stderr.read().splitlines()
    if code:
        raise RuntimeError(f"{label}: exited {code}:\n" + "\n".join(log))
    if remainder.strip() or result.get("checksum") != expected:
        raise ValueError(f"{label}: invalid final result: {result}; trailing output: {remainder}")
    if len(result.get("cycle_ns", [])) != samples or not all(n > 0 for n in result["cycle_ns"]):
        raise ValueError(f"{label}: invalid timed samples")
    if "release_ns" in result and (len(result["release_ns"]) != samples or
                                   not all(0 <= n <= cycle for n, cycle in zip(result["release_ns"], result["cycle_ns"]))):
        raise ValueError(f"{label}: invalid release samples")
    if not log or not log[-1].startswith(RSS_MARKER):
        raise RuntimeError(f"{label}: missing child ru_maxrss")
    peak = int(log.pop()[len(RSS_MARKER):])
    if peak <= 0:
        raise RuntimeError(f"{label}: invalid child ru_maxrss: {peak}")
    result.update({"peak_rss_kib": peak, "checkpoints": checkpoints})
    result["allocation_mib_per_second"] = count * BLOCK * samples / MIB / (sum(result["cycle_ns"]) / 1e9)
    result["cycle_latency_ns"] = stats(result["cycle_ns"])
    if "release_ns" in result:
        result["release_latency_ns"] = stats(result["release_ns"])
    if label == "agentlang":
        for phase in checkpoints:
            domain_bytes = checkpoints[phase].get("domain_bytes")
            if not isinstance(domain_bytes, int) or domain_bytes < count * BLOCK:
                raise ValueError(f"invalid domain accounting: {checkpoints[phase]}")
            checkpoints[phase]["domain_overhead_ratio"] = domain_bytes / (count * BLOCK) - 1
    if label.startswith("Java "):
        pauses = [float(match.group(1)) * 1_000_000 for line in log if (match := GC_PAUSE.search(line))]
        result["gc_pause_ns"] = pauses
        result["gc_pause_latency_ns"] = stats(pauses) if pauses else None
    elif label == "Go":
        # gctrace's first and third wall-clock components are STW phases.
        pauses = [float(value) * 1_000_000 for line in log if (match := GO_GC.search(line))
                  for value in match.groups()]
        result["gc_pause_ns"] = pauses
        result["gc_pause_latency_ns"] = stats(pauses) if pauses else None
    if label.startswith("Java ") or label == "Go":
        result["gc_log"] = log
    elif log:
        raise RuntimeError(f"{label}: unexpected stderr:\n" + "\n".join(log))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", nargs="+", type=int, default=[1, 16, 128], metavar="MIB")
    parser.add_argument("--samples", type=int, default=1000)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--rounds", type=int, default=1)
    args = parser.parse_args()
    if not args.sizes or len(set(args.sizes)) != len(args.sizes) or any(x not in (1, 16, 128) for x in args.sizes):
        parser.error("sizes must be distinct values from 1, 16, 128 MiB")
    if args.samples < 1 or args.warmup < 0 or args.rounds < 1:
        parser.error("samples and rounds must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [name for name in ("gcc", "g++", "rustc", "zig", "go", "node", "java", "javac") if not shutil.which(name)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    os.sched_setaffinity(0, {args.cpu})
    tools = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    tools["zig"] = common.output("zig", "version")
    tools["go"] = common.output("go", "version")
    for name in ("java", "javac"):
        tools[name] = common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    files = sorted(SRC.iterdir()) + [HERE / "memory_bench.py", ROOT / "bench/harness/bench_host.c"]
    report = {"project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "project_dirty": bool(common.output("git", "-C", ROOT, "status", "--porcelain")),
              "cpu": args.cpu, "sizes_mib": args.sizes, "samples": args.samples, "warmup": args.warmup,
              "rounds": args.rounds, "tools": tools,
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files if f.is_file()},
              "runs": {}, "order": {}}
    with tempfile.TemporaryDirectory(prefix="al-memory-") as temporary:
        watch, commands, report["bundle"] = build(Path(temporary), args.agentlang.resolve())
        report["conditions_before"] = common.conditions(args.cpu)
        for size in args.sizes:
            key = str(size)
            report["runs"][key] = {label: [] for label in commands}
            report["order"][key] = []
            for round_number in range(args.rounds):
                order = common.rotation(list(commands), round_number)
                report["order"][key].append(order)
                for label in order:
                    print(f"memory: {size} MiB round {round_number + 1} {label}", file=sys.stderr, flush=True)
                    report["runs"][key][label].append(sample(watch, commands[label], size * MIB // BLOCK,
                                                             args.warmup, args.samples, label))
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during timed runs")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
