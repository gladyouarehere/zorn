#!/usr/bin/env python3
"""Run mixed-state agentlang, restart, JVM HotSwap and BEAM measurements together."""

import argparse
import json
import math
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
SIZES = [("1KiB", 1 << 10), ("1MiB", 1 << 20), ("16MiB", 16 << 20), ("100MiB", 100 << 20)]


def command(args, *, quiet=True):
    result = subprocess.run([str(x) for x in args], cwd=ROOT, text=True,
                            stdout=subprocess.PIPE if quiet else None, stderr=subprocess.PIPE if quiet else None)
    if result.returncode:
        raise RuntimeError(f"command failed: {args}\n{result.stdout or ''}\n{result.stderr or ''}")
    return result.stdout


def stats(values):
    if not values or any(not math.isfinite(v) or v < 0 for v in values):
        raise ValueError("missing or invalid samples")
    s = sorted(values)
    return {"p50": s[math.ceil(0.50 * len(s)) - 1], "p95": s[math.ceil(0.95 * len(s)) - 1], "max": s[-1]}


def line(proc, expected, timeout=300):
    if not select.select([proc.stdout], [], [], timeout)[0]:
        raise RuntimeError(f"{expected}: worker timed out")
    value = proc.stdout.readline()
    if not value:
        proc.wait(timeout=10)
        raise RuntimeError(f"{expected}: worker exited {proc.returncode}: {proc.stderr.read()}")
    value = value.strip()
    if not value.startswith(expected):
        raise RuntimeError(f"expected {expected!r}, received {value!r}")
    return value


def start_worker(prefix, mode, value, size):
    p = subprocess.Popen([*map(str, prefix), mode, str(value)], cwd=ROOT, text=True,
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=1)
    try:
        if line(p, "READY ") != f"READY {size}":
            raise RuntimeError("worker restored the wrong size")
        return p
    except BaseException:
        stop_worker(p)
        raise


def stop_worker(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=10)
    for stream in (proc.stdin, proc.stdout, proc.stderr):
        if stream:
            stream.close()


def save(proc, path, size):
    proc.stdin.write(f"save {path}\n")
    proc.stdin.flush()
    if line(proc, "SAVED ") != f"SAVED {size}":
        raise RuntimeError("worker saved the wrong size")


def build(tmp):
    for tool in ("cargo", "cc", "make", "rustc", "go", "java", "javac", "jar", "erl", "erlc"):
        if not shutil.which(tool):
            raise RuntimeError(f"missing benchmark tool: {tool}")
    runtime = tmp / "runtime"
    print("building production host and owned-state harness", file=sys.stderr, flush=True)
    command(["make", "-C", ROOT / "runtime", f"BUILD={runtime}", "-j8", "all"])
    helper = tmp / "owned-host"
    command(["cc", "-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-O2", "-I", ROOT / "runtime/include",
             HERE / "owned_host.c", runtime / "libagentlang_rt.a", runtime / "qualification/services.o",
             "-Wl,--dynamic-list=runtime/qualification/exports.list", "-pthread", "-ldl", "-lm", "-o", helper])
    command(["cargo", "build", "--manifest-path", HERE / "Cargo.toml", "--release", "--locked", "--bin", "al-bench-owned"])
    target = Path(os.environ["CARGO_TARGET_DIR"])
    owned = target / "release/al-bench-owned"
    rust, go = tmp / "restart-rust", tmp / "restart-go"
    command(["rustc", "-O", "--edition=2024", HERE / "restart.rs", "-o", rust])
    command(["go", "build", "-o", go, HERE / "restart.go"])
    java, java2, beam1, beam2 = (tmp / name for name in ("java", "java-v2", "beam-v1", "beam-v2"))
    for path in (java, java2, beam1, beam2):
        path.mkdir()
    command(["javac", "-d", java, HERE / "java/OwnedRestart.java", HERE / "java/SwapAgent.java", HERE / "java/v1/SwapTarget.java"])
    command(["javac", "-d", java2, HERE / "java/v2/SwapTarget.java"])
    manifest = tmp / "agent.mf"
    manifest.write_text("Manifest-Version: 1.0\nPremain-Class: SwapAgent\nCan-Redefine-Classes: true\n\n")
    agent = tmp / "agent.jar"
    command(["jar", "cfm", agent, manifest, "-C", java, "SwapAgent.class"])
    command(["erlc", "-o", beam1, HERE / "beam/owned_beam.erl", HERE / "beam/v1/owned_target.erl"])
    command(["erlc", "-o", beam2, HERE / "beam/v2/owned_target.erl"])
    java_cmd = ["java", f"-javaagent:{agent}", "-cp", java, "OwnedRestart"]
    return {"owned": owned, "host": runtime / "agentlang-host", "helper": helper,
            "workers": {"Rust": [rust], "Go": [go], "Java": java_cmd}, "java": java_cmd,
            "java_images": [java2 / "SwapTarget.class", java / "SwapTarget.class"],
            "beam": ["erl", "+S", "1:1", "+A", "1", "-noshell", "-pa", beam1, "-s", "owned_beam", "main", "-extra"],
            "beam_images": [beam2 / "owned_target.beam", beam1 / "owned_target.beam"]}


def interoperability(workers, tmp):
    """Every implementation must restore every other one's state and reject corruption."""
    size = 1024
    for name, prefix in workers.items():
        path = tmp / f"state-{name}"
        proc = start_worker(prefix, "init", size, size)
        try:
            save(proc, path, size)
            if proc.wait(timeout=30):
                raise RuntimeError(f"{name} failed to save")
        finally:
            stop_worker(proc)
        for reader in workers.values():
            proc = start_worker(reader, "restore", path, size)
            stop_worker(proc)
        data = bytearray(path.read_bytes())
        data[16] ^= 0x80
        path.write_bytes(data)
        for reader in workers.values():
            result = subprocess.run([*map(str, reader), "restore", str(path)], cwd=ROOT,
                                    capture_output=True, timeout=30)
            if result.returncode == 0:
                raise RuntimeError(f"{reader[0]} accepted a corrupted checkpoint")


def restart_sample(prefix, size, path):
    proc = start_worker(prefix, "init", size, size)
    restored = None
    try:
        before = time.perf_counter_ns()
        save(proc, path, size)
        serialized = time.perf_counter_ns()
        if proc.wait(timeout=60):
            raise RuntimeError("worker failed after serializing")
        restored = start_worker(prefix, "restore", path, size)
        ready = time.perf_counter_ns()
        return ((serialized - before) / 1e6, (ready - serialized) / 1e6, (ready - before) / 1e6)
    finally:
        stop_worker(proc)
        if restored:
            stop_worker(restored)


def hot_samples(prefix, images, size, runs, beam=False):
    if beam:
        p = subprocess.Popen([*map(str, prefix), str(size)], cwd=ROOT, text=True, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=1)
        try:
            if line(p, "READY ") != f"READY {size}":
                raise RuntimeError("BEAM initialized the wrong state")
        except BaseException:
            stop_worker(p)
            raise
    else:
        p = start_worker(prefix, "init", size, size)
    operation, observed = [], []
    try:
        for i in range(runs):
            before = time.perf_counter_ns()
            p.stdin.write(f"swap {images[i % 2]}\n")
            p.stdin.flush()
            parts = line(p, "SWAPPED ").split()
            after = time.perf_counter_ns()
            if len(parts) != 4 or int(parts[1]) != 2 - i % 2 or int(parts[3]) != size:
                raise RuntimeError(f"class or module did not change: {parts}")
            operation.append(int(parts[2]) / 1e6)
            observed.append((after - before) / 1e6)
    finally:
        stop_worker(p)
    return {"load_or_redefine_ms": stats(operation), "observed_and_validated_ms": stats(observed)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--quick", action="store_true", help="measure 1 KiB and 1 MiB")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if not 1 <= args.runs <= 10000:
        parser.error("--runs must be between 1 and 10000")
    if "BENCH_CPU" not in os.environ:
        parser.error("run via bench/docker/run.sh --cpu N -- python3 bench/latency/owned_bench.py")
    sizes = SIZES[:2] if args.quick else SIZES
    with tempfile.TemporaryDirectory(prefix="al-owned-bench-") as temp:
        tmp = Path(temp)
        tools = build(tmp)
        interoperability(tools["workers"], tmp)
        owned_args = [tools["owned"], "--runs", args.runs, "--host", tools["host"], "--helper", tools["helper"]]
        if args.quick:
            owned_args.append("--quick")
        result = subprocess.run([str(x) for x in owned_args], cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True)
        agentlang = json.loads(result.stdout)
        restart = []
        hot = []
        for label, size in sizes:
            print(f"restart baselines {label}", file=sys.stderr, flush=True)
            samples = {name: [] for name in tools["workers"]}
            names = list(tools["workers"])
            for run in range(args.runs):
                for name in names[run % len(names):] + names[:run % len(names)]:
                    samples[name].append(restart_sample(tools["workers"][name], size, tmp / "state"))
            for name in names:
                values = samples[name]
                restart.append({"language": name, "state": label, "runs": args.runs,
                    "serialize_ms": stats([v[0] for v in values]), "restart_reload_ms": stats([v[1] for v in values]),
                    "end_to_end_ms": stats([v[2] for v in values])})
            print(f"hot reload baselines {label}", file=sys.stderr, flush=True)
            hot.append({"language": "JVM HotSwap", "state": label, "runs": args.runs,
                        **hot_samples(tools["java"], tools["java_images"], size, args.runs)})
            hot.append({"language": "Erlang/BEAM", "state": label, "runs": args.runs,
                        **hot_samples(tools["beam"], tools["beam_images"], size, args.runs, beam=True)})
        print(json.dumps({"cpu": os.environ["BENCH_CPU"], "agentlang": agentlang,
                          "restart": restart, "hot_reload": hot}, separators=(",", ":")))


if __name__ == "__main__":
    main()
