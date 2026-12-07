#!/usr/bin/env python3
"""Compare 48 kHz stereo synthesis and filtering in the shared benchmark container."""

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
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
AUDIO = HERE / "audio"
sys.path.insert(0, str(HERE))  # Allow the repository's isolated Python invocation.
import audio_oracle as oracle

DEADLINE_NUMERATOR = oracle.FRAMES * 1_000_000_000
BUDGET_NS = DEADLINE_NUMERATOR / oracle.SAMPLE_RATE
MAX_BUFFERS = 65_536


def command(*args, **kwargs):
    result = subprocess.run(args, capture_output=True, text=True, timeout=300, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{' '.join(map(str, args))} exited {result.returncode}\n"
                           f"{result.stdout[-3000:]}{result.stderr[-3000:]}")
    return result.stdout


def build(out, cli):
    cflags = ["-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
    c17 = ["-std=c17", *cflags]
    # The guarded benchmark host and its current dependency list are shared with
    # steady-state measurements. Use a private module name for test discovery.
    spec = importlib.util.spec_from_file_location("audio_steady", ROOT / "bench/steady/steady.py")
    steady = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(steady)
    runtime = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in getattr(steady, "PROVIDER_SOURCES", ())]
    host, bundle = out / "audio_host", out / "audio.albundle"
    command(cli, "--json", "build", AUDIO / "audio.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    command("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
            AUDIO / "audio_host.c", AUDIO / "measure.c", *runtime, *providers,
            "-o", host, "-pthread", "-ldl", "-lm")

    harness = []
    for source in ("native_main", "measure"):
        obj = out / f"{source}.o"
        command("gcc", *c17, "-c", AUDIO / f"{source}.c", "-o", obj)
        harness.append(obj)
    c, cpp, rust, go, zig, zig_obj = (out / name for name in ("c", "cpp", "rust", "go", "zig", "zig.o"))
    command("gcc", *c17, AUDIO / "native.c", *harness, "-o", c)
    command("g++", "-std=c++17", *cflags, "-x", "c++", AUDIO / "native.c", "-x", "none", *harness, "-o", cpp)
    command("rustc", "--edition=2024", "-C", "opt-level=2", AUDIO / "audio.rs", "-o", rust)
    command("go", "build", "-o", go, AUDIO / "audio.go")
    command("zig", "build-obj", "-O", "ReleaseFast", "-fPIC", f"-femit-bin={zig_obj}",
            AUDIO / "audio.zig", cwd=out)
    command("gcc", *harness, zig_obj, "-o", zig)
    command("javac", "-d", out, AUDIO / "Audio.java")
    java = ["-cp", out, "Audio"]
    return {
        "agentlang": [host, bundle / manifest["binary"]],
        "C": [c],
        "C++": [cpp],
        "Rust": [rust],
        "Java G1GC": ["java", "-XX:+UseG1GC", *java],
        "Java ZGC": ["java", "-XX:+UseZGC", *java],
        "Go": [go],
        "Zig": [zig],
        "Node.js": ["node", AUDIO / "audio.js"],
    }


def sample(port, cmd, warmup, buffers, capture, expected):
    capture.unlink(missing_ok=True)
    lines = command(*cmd, str(warmup), str(buffers), capture).splitlines()
    if len(lines) != buffers + 1:
        raise ValueError(f"{port}: expected elapsed time and {buffers} buffer timings, got {len(lines)} lines")
    elapsed, *durations = map(int, lines)
    if min(durations) <= 0 or elapsed < sum(durations):
        raise ValueError(f"{port}: inconsistent buffer timings")
    if capture.stat().st_size != buffers * oracle.BUFFER_BYTES:
        raise ValueError(f"{port}: unexpected PCM capture size")
    with capture.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual != expected:
        raise ValueError(f"{port}: PCM SHA-256 mismatch: {actual} != {expected}")
    return elapsed, durations


def latency(durations):
    sorted_ns = sorted(durations)
    n = len(sorted_ns)

    def nearest_rank(numerator, denominator):
        return sorted_ns[(numerator * n + denominator - 1) // denominator - 1]

    worst = sorted_ns[-1]
    return {
        "p50_ns": nearest_rank(1, 2),
        "p99_ns": nearest_rank(99, 100),
        "p99_9_ns": nearest_rank(999, 1000),
        "max_ns": worst,
        "max_budget_percent": 100 * worst / BUDGET_NS,
        "worst_headroom_ns": BUDGET_NS - worst,
        "deadline_misses": sum(ns * oracle.SAMPLE_RATE > DEADLINE_NUMERATOR for ns in durations),
    }


def summarize(runs, buffers, expected):
    frames = buffers * oracle.FRAMES
    samples = [
        {"elapsed_ns": elapsed, "frames_per_second": frames * 1_000_000_000 / elapsed, **latency(times)}
        for elapsed, times in runs
    ]
    fps = statistics.median(run["frames_per_second"] for run in samples)
    return {
        "pcm_sha256": expected,
        "measured_buffers": len(runs) * buffers,
        "median_frames_per_second": fps,
        "median_realtime_multiple": fps / oracle.SAMPLE_RATE,
        **latency([ns for _, times in runs for ns in times]),
        "runs": samples,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path,
                        default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--warmup", type=int, default=1024, help="untimed buffers before each measured run")
    parser.add_argument("--buffers", type=int, default=4096, help="measured buffers per run")
    parser.add_argument("--rounds", type=int, default=2, help="fresh runs per port, alternating language order")
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0):
        parser.error("CPU must be in the current affinity mask")
    if not (0 <= args.warmup <= MAX_BUFFERS and 1 <= args.buffers <= MAX_BUFFERS and args.rounds >= 1):
        parser.error(f"warmup must be 0..{MAX_BUFFERS}, buffers 1..{MAX_BUFFERS}, and rounds positive")
    os.sched_setaffinity(0, {args.cpu})

    tools = {}
    for tool, flag in (("gcc", "--version"), ("g++", "--version"), ("rustc", "--version"),
                       ("java", "--version"), ("go", "version"), ("zig", "version"), ("node", "--version")):
        tools[tool] = command(tool, flag).splitlines()[0]

    with tempfile.TemporaryDirectory(prefix="al-audio-") as temp:
        out = Path(temp)
        print("audio: building all implementations", file=sys.stderr)
        ports = build(out, args.agentlang.resolve())
        print("audio: computing independent PCM SHA-256", file=sys.stderr)
        expected = oracle.pcm_sha256(args.warmup, args.buffers)
        runs = {port: [] for port in ports}
        orders = []
        for i in range(args.rounds):
            order = list(ports) if i % 2 == 0 else list(reversed(ports))
            orders.append(order)
            for port in order:
                print(f"audio: round {i + 1}, {port}", file=sys.stderr)
                runs[port].append(sample(port, ports[port], args.warmup, args.buffers, out / "pcm.raw", expected))

    report = {
        "schema_version": 1,
        "workload": "audio_dsp",
        "revision": command("git", "-C", ROOT, "rev-parse", "HEAD").strip(),
        "cpu": args.cpu,
        "kernel": platform.release(),
        "machine": platform.machine(),
        "tools": tools,
        "sample_rate_hz": oracle.SAMPLE_RATE,
        "channels": oracle.CHANNELS,
        "frames_per_buffer": oracle.FRAMES,
        "voices": oracle.VOICES,
        "biquads_per_channel": 2,
        "fir_taps_per_channel": oracle.TAPS,
        "deadline_ns": BUDGET_NS,
        "warmup_buffers": args.warmup,
        "buffers_per_run": args.buffers,
        "oracle_pcm_sha256": expected,
        "round_order": orders,
        "implementations": {name: summarize(results, args.buffers, expected) for name, results in runs.items()},
    }
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
