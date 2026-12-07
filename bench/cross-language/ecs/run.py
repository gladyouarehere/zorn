#!/usr/bin/env python3
"""Build and compare one tick at a time on a common Linux CPU."""

import argparse
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "bench/steady"))
import steady

WIDTH = 256
BUCKETS = 4
LANES = WIDTH * BUCKETS
MASK32 = (1 << 32) - 1
MASK64 = (1 << 64) - 1
IMPLEMENTATIONS = (
    "agentlang (GCC)", "agentlang (Clang)", "C (GCC)", "C (Clang)",
    "C++", "Rust", "Java (HotSpot)", "Go", "Zig", "C# (.NET)",
)


def oracle(size, ticks):
    """Derive each final slot and component without running an arena or event loop."""
    stride = size // LANES
    replacements = {}
    lane_ids = []
    for lane in range(LANES):
        bucket, offset = divmod(lane, WIDTH)
        last = ticks - 1 - (ticks - 1 - bucket) % BUCKETS
        if last < 0:
            lane_ids.append(lane * stride)
            continue
        first_id = size + last * WIDTH
        lane_ids.append(first_id + offset)
        # Each batch's free list reverses the lane-to-slot mapping.
        slot_offset = WIDTH - 1 - offset if last // BUCKETS % 2 == 0 else offset
        slot = (bucket * WIDTH + slot_offset) * stride
        replacements[slot] = (first_id + offset, ticks - last)

    def mix(value, word):
        return ((value ^ word) * 1099511628211) & MASK64

    result = 14695981039346656037
    for word in (ticks, max(ticks - 1, 0) * WIDTH, max(ticks - BUCKETS, 0) * WIDTH):
        result = mix(result, word)
    for slot in range(size):
        id_, age = replacements.get(slot, (slot, ticks))
        boosted = age - 1 if slot in replacements else 0
        velocity = 1 + id_ % 31
        x = id_ * 3 + age * velocity + 7 * boosted
        y = id_ * 5 + age * id_ * 3 + velocity * age * (age + 1) // 2
        y += 7 * boosted * (boosted + 1) // 2
        for word in (id_, x & MASK32, y & MASK32, velocity + (7 if boosted else 0)):
            result = mix(result, word)
    for id_ in lane_ids:
        result = mix(result, id_)
    return f"{result:016x}"


def stats(frames):
    ordered = sorted(frames)
    median = statistics.median(ordered)
    p95 = ordered[math.ceil(0.95 * len(ordered)) - 1]
    p999 = ordered[math.ceil(0.999 * len(ordered)) - 1]
    maximum = ordered[-1]
    return {"median": median, "p95": p95, "p99_9": p999, "max": maximum,
            "p99_9_minus_median": p999 - median, "max_minus_median": maximum - median}


def checked(command, cwd, env=None):
    command = [str(arg) for arg in command]
    process = subprocess.run(command, cwd=cwd, env=env, text=True, capture_output=True)
    if process.returncode:
        raise RuntimeError(f"{' '.join(command)} (exit {process.returncode})\n"
                           f"{process.stdout}\n{process.stderr}")
    return process.stdout.strip(), process.stderr.strip()


def build(out, cli):
    commands = {}
    bundles = {}

    def compile(*args, env=None):
        checked(args, out, env)

    # Reuse the production-style guarded harness with the shipped runtime sources.
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in getattr(steady, "PROVIDER_SOURCES", ())]
    for cc, label in (("gcc", "GCC"), ("clang", "Clang")):
        bundle = out / f"ecs-{cc}.albundle"
        compile(cli, "--json", "build", HERE / "world.al", "-o", bundle, env={**os.environ, "CC": cc})
        manifest = json.loads((bundle / "manifest.json").read_text())
        host = out / f"ecs-host-{cc}"
        compile(cc, *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                HERE / "agent_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
        commands[f"agentlang ({label})"] = [host, bundle / manifest["binary"]]
        bundles[label] = {key: manifest[key] for key in ("compiler_version", "ir_hash", "build")}

        executable = out / f"ecs-c-{cc}"
        compile(cc, *steady.HOST_FLAGS, HERE / "world.c", "-o", executable)
        commands[f"C ({label})"] = [executable]

    compile("g++", "-std=c++20", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
            HERE / "world.cpp", "-o", out / "ecs-cpp")
    commands["C++"] = [out / "ecs-cpp"]
    compile("rustc", "--edition=2021", "-C", "opt-level=2", HERE / "world.rs", "-o", out / "ecs-rust")
    commands["Rust"] = [out / "ecs-rust"]
    compile("javac", "-d", out, HERE / "Ecs.java")
    commands["Java (HotSpot)"] = ["java", "-cp", out, "Ecs"]
    compile("go", "build", "-o", out / "ecs-go", HERE / "world.go")
    commands["Go"] = [out / "ecs-go"]
    compile("zig", "build-exe", "-O", "ReleaseSafe", "-lc", HERE / "world.zig",
            f"-femit-bin={out / 'ecs-zig'}")
    commands["Zig"] = [out / "ecs-zig"]

    # dotnet writes its obj/ files next to the project. Build from writable scratch.
    dotnet = out / "dotnet"
    dotnet.mkdir()
    for name in ("Ecs.cs", "Ecs.csproj"):
        (dotnet / name).write_bytes((HERE / name).read_bytes())
    offline_source = dotnet / "packages"
    offline_source.mkdir()
    binaries = out / "dotnet-bin"
    compile("dotnet", "build", dotnet / "Ecs.csproj", "--configuration", "Release",
            "--output", binaries, "--source", offline_source, "--nologo", "--disable-build-servers",
            env={**os.environ, "DOTNET_CLI_TELEMETRY_OPTOUT": "1", "DOTNET_NOLOGO": "1"})
    commands["C# (.NET)"] = ["dotnet", binaries / "Ecs.dll"]
    return commands, bundles


def measurement(command, size, warmup, ticks, expected, out):
    rss_file = out / "peak-rss.txt"
    data, _ = checked(["/usr/bin/time", "-f", "%M", "-o", rss_file,
                       *command, size, warmup, ticks], out)
    checksum, *frames = data.splitlines()
    if checksum != expected:
        raise ValueError(f"{command[0]} returned checksum {checksum}, expected {expected}")
    frames = [int(frame) for frame in frames]
    rss = int(rss_file.read_text())
    if len(frames) != ticks or any(frame <= 0 for frame in frames) or rss <= 0:
        raise ValueError(f"{command[0]} returned invalid frame or RSS data")
    return {"checksum": checksum, "frame_ns": frames, "peak_rss_kib": rss}


def compare(out, cli, cpu, sizes, warmup, ticks, rounds):
    allowed = os.sched_getaffinity(0)
    if cpu not in allowed:
        raise ValueError(f"CPU {cpu} is outside the affinity mask {sorted(allowed)}")
    os.sched_setaffinity(0, {cpu})
    commands, bundles = build(out, cli)
    versions = {}
    for tool, option in (("gcc", "--version"), ("clang", "--version"), ("g++", "--version"),
                         ("rustc", "--version"), ("java", "-version"), ("go", "version"),
                         ("zig", "version"), ("dotnet", "--version")):
        versions[tool] = "\n".join(filter(None, checked([tool, option], out)))
    model = next((line.split(":", 1)[1].strip()
                  for line in Path("/proc/cpuinfo").read_text().splitlines()
                  if line.startswith("model name")), None)
    report = {
        "schema_version": 1, "cpu": cpu, "cpu_model": model, "kernel": os.uname().release,
        "affinity": sorted(os.sched_getaffinity(0)), "toolchains": versions, "agentlang_bundles": bundles,
        "source_sha256": {p.name: sha256(p.read_bytes()).hexdigest() for p in sorted(HERE.iterdir())
                          if p.is_file() and p.suffix in {".al", ".c", ".cpp", ".cs", ".csproj",
                                                         ".go", ".java", ".py", ".rs", ".zig"}},
        "warmup_ticks": warmup, "timed_ticks": ticks, "rounds": rounds,
        "implementations": list(IMPLEMENTATIONS), "workloads": [],
    }
    for size in sizes:
        expected = oracle(size, warmup + ticks)
        order = []
        rows = {name: {"runs": []} for name in IMPLEMENTATIONS}
        for run in range(rounds):
            # Put forward/reverse pairs in opposite order, rotating the starting point per pair.
            offset = run // 2 % len(IMPLEMENTATIONS)
            labels = IMPLEMENTATIONS[offset:] + IMPLEMENTATIONS[:offset]
            if run % 2:
                labels = labels[::-1]
            order.append(labels)
            for name in labels:
                print(f"ECS {size:,} entities, run {run + 1}/{rounds}, {name}", file=sys.stderr, flush=True)
                rows[name]["runs"].append(measurement(commands[name], size, warmup, ticks, expected, out))
        for row in rows.values():
            row["frame_ns"] = stats([time for sample in row["runs"] for time in sample["frame_ns"]])
            row["peak_rss_kib"] = max(sample["peak_rss_kib"] for sample in row["runs"])
        report["workloads"].append({
            "entities": size, "ticks": warmup + ticks, "expected_checksum": expected,
            "live_events": max(warmup + ticks - 1, 0) * WIDTH,
            "stale_events": max(warmup + ticks - BUCKETS, 0) * WIDTH,
            "order": order, "results": rows,
        })
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", help="path to the in-container compiler")
    parser.add_argument("--cpu", type=int, default=os.environ.get("BENCH_CPU"))
    parser.add_argument("--sizes", type=int, nargs="+", default=[100_000, 1_000_000])
    parser.add_argument("--warmup", type=int, default=256)
    parser.add_argument("--ticks", type=int, default=1000)
    parser.add_argument("--rounds", type=int, default=2)
    args = parser.parse_args()
    if any(not LANES <= size <= 1_000_000 for size in args.sizes):
        parser.error(f"entity count must be between {LANES} and 1,000,000")
    if args.rounds < 1 or args.warmup < 0 or args.ticks < 1 or args.warmup + args.ticks > 1_000_000:
        parser.error("require positive rounds and ticks, nonnegative warmup, and at most 1,000,000 total ticks")
    try:
        cli = steady.find_agentlang(args.agentlang)
        cpu = args.cpu if args.cpu is not None else steady.pick_cpu()
        with tempfile.TemporaryDirectory(prefix="al-ecs-") as temp:
            report = compare(Path(temp), cli, cpu, args.sizes, args.warmup, args.ticks, args.rounds)
        print(json.dumps(report, indent=2))
    except (OSError, ValueError, RuntimeError, steady.BenchError) as error:
        print(f"ECS: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
