#!/usr/bin/env python3
"""Deterministic sorting and searching comparison in the shared benchmark image."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MASK = (1 << 32) - 1
SIZES = (10_000, 100_000, 1_000_000)
TYPES = ("i64", "string")
DISTRIBUTIONS = ("random", "nearly_sorted", "reverse", "duplicates")
ALGORITHMS = ("quicksort", "mergesort", "heapsort", "radix", "binary_search")


def values(size, distribution):
    """Independent deterministic input oracle (the measured code regenerates it)."""
    seed = 0x12345678
    for i in range(size):
        seed = (seed * 1664525 + 1013904223) & MASK
        if distribution == "random":
            yield seed - (1 << 31)
        elif distribution == "nearly_sorted":
            j = i + 1 if i % 100 == 0 and i + 1 < size else i - 1 if i % 100 == 1 else i
            yield j - size // 2
        elif distribution == "reverse":
            yield size - i - size // 2
        elif distribution == "duplicates":
            yield seed % 16 - 8
        else:
            raise ValueError(f"unknown distribution: {distribution}")


def fnv(data):
    h = 2166136261
    for byte in data:
        h = ((h ^ byte) * 16777619) & MASK
    return h


def checksum(size, distribution, kind):
    xor = total = 0
    for value in values(size, distribution):
        key = value + (1 << 31)
        data = key.to_bytes(4, "little") if kind == "i64" else f"{key:010d}".encode("ascii")
        h = fnv(data)
        xor ^= h
        total = (total + h) & MASK
    return (xor << 32) | total


def config(size, kind, distribution, algorithm):
    if not 0 < size < (1 << 20):
        raise ValueError("size must be in 1..1048575")
    bits = TYPES.index(kind) + 2 * DISTRIBUTIONS.index(distribution) + 8 * ALGORITHMS.index(algorithm)
    return size + (bits << 20)


def command(*args):
    p = subprocess.run([str(x) for x in args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if p.returncode:
        raise RuntimeError(f"command failed ({p.returncode}): {' '.join(map(str, args))}\n{p.stdout}\n{p.stderr}")
    return p.stdout.strip()


def build(out, agentlang):
    """Build all nine measured implementations in the same container."""
    host = out / "sort_host"
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in
               ("guard", "domain", "arena", "bytes", "reflect", "json", "platform", "resource", "host")]
    command("gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
            "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref", HERE / "sort_host.c",
            *sources, ROOT / "providers/event/event.c", "-o", host, "-pthread", "-ldl", "-lm")
    bundle = out / "sort.albundle"
    command(agentlang, "--json", "build", HERE / "sort.al", "-o", bundle)
    manifest = json.loads((bundle / "manifest.json").read_text())
    cell = bundle / manifest["binary"]
    c, cpp, rust, go, zigobj, zig = (out / n for n in ("sort_c", "sort_cpp", "sort_rust", "sort_go", "sort_zig.o", "sort_zig"))
    command("gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", HERE / "sort.c", "-o", c)
    command("g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", HERE / "sort.cpp", "-o", cpp)
    command("rustc", "--edition=2024", "-C", "opt-level=2", HERE / "sort.rs", "-o", rust)
    command("go", "build", "-o", go, HERE / "sort.go")
    command("zig", "build-obj", "-O", "ReleaseFast", "-fPIC", f"-femit-bin={zigobj}", HERE / "sort.zig")
    command("gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-DSORT_ZIG",
            HERE / "sort.c", zigobj, "-o", zig)
    classes = out / "classes"
    classes.mkdir()
    command("javac", "-d", classes, HERE / "SortJava.java")
    implementations = {
        "agentlang": [str(host), str(cell)],
        "C": [str(c)],
        "C++": [str(cpp)],
        "Rust": [str(rust)],
        "Java": ["java", "-cp", str(classes), "SortJava"],
        "Go": [str(go)],
        "Zig": [str(zig)],
        "Node.js": ["node", str(HERE / "sort.js")],
        "Python": [sys.executable, "-IB", str(HERE / "sort_python.py")],
    }
    return implementations, {name: manifest[name] for name in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def sample(command_line, expected, samples):
    try:
        result = json.loads(command(*command_line))
    except (json.JSONDecodeError, TypeError) as exc:
        raise ValueError(f"invalid benchmark response: {command_line[0]}") from exc
    if result.get("checksum") != str(expected):
        raise ValueError(f"checksum mismatch from {command_line[0]}")
    times = result.get("ns_per_step")
    if not isinstance(times, list) or len(times) != samples or any(
            isinstance(n, bool) or not isinstance(n, (int, float)) or not 0 < n < 10**18 for n in times):
        raise ValueError(f"invalid timings from {command_line[0]}")
    return result


def rotation(implementations, round_number):
    order = list(implementations)
    offset = round_number % len(order)
    order = order[offset:] + order[:offset]
    return order if (round_number // len(order)) % 2 == 0 else list(reversed(order))


def tool_versions():
    versions = {}
    for tool, option in (("gcc", "--version"), ("g++", "--version"), ("rustc", "--version"),
                         ("java", "-version"), ("javac", "-version"), ("go", "version"),
                         ("zig", "version"), ("node", "--version"), ("python3", "--version")):
        p = subprocess.run([tool, option], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
        versions[tool] = p.stdout.splitlines()[0]
    return versions


def main():
    import hashlib
    import statistics

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=int(os.environ.get("BENCH_CPU", min(os.sched_getaffinity(0)))))
    parser.add_argument("--sizes", nargs="+", type=int, default=SIZES, metavar="N")
    parser.add_argument("--types", nargs="+", choices=TYPES, default=TYPES)
    parser.add_argument("--distributions", nargs="+", choices=DISTRIBUTIONS, default=DISTRIBUTIONS)
    parser.add_argument("--algorithms", nargs="+", choices=ALGORITHMS, default=ALGORITHMS)
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--samples", type=int, default=3)
    parser.add_argument("--rounds", type=int, default=1)
    args = parser.parse_args()
    if any(n <= 0 or n >= 1 << 20 for n in args.sizes):
        parser.error("sizes must be between 1 and 1048575")
    if args.warmup < 0 or args.samples < 1 or args.rounds < 1:
        parser.error("warmup must be nonnegative and samples and rounds must be positive")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error("CPU is outside the available affinity mask")
    os.sched_setaffinity(0, {args.cpu})
    files = [HERE / name for name in ("sort.al", "sort_host.c", "sort.c", "sort_c.inc", "sort.cpp", "sort.rs",
                                      "SortJava.java", "sort.go", "sort.zig", "sort.js", "sort_python.py", "sort_bench.py")]
    files.append(ROOT / "bench/harness/bench_host.c")
    report = {"project_revision": command("git", "-C", ROOT, "rev-parse", "HEAD"), "cpu": args.cpu,
              "warmup": args.warmup, "samples_per_round": args.samples, "rounds": args.rounds,
              "tools": tool_versions(), "source_sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
              "cases": []}
    with tempfile.TemporaryDirectory(prefix="al-sort-") as temporary:
        out = Path(temporary)
        implementations, report["bundle"] = build(out, args.agentlang.resolve())
        for size in args.sizes:
            for distribution in args.distributions:
                original = list(values(size, distribution))
                ordered = sorted(original) if "binary_search" in args.algorithms else None
                for kind in args.types:
                    expected = checksum(size, distribution, kind)
                    input_path = out / "input.txt"
                    sorted_path = out / "sorted.txt"
                    def write_input(path, data):
                        with path.open("w", encoding="ascii") as f:
                            for v in data:
                                f.write((str(v) if kind == "i64" else f"{v + (1 << 31):010d}") + "\n")
                    write_input(input_path, original)
                    if ordered is not None:
                        write_input(sorted_path, ordered)
                    for algorithm in args.algorithms:
                        print(f"sorting: {size} {kind} {distribution} {algorithm}", file=sys.stderr, flush=True)
                        path = sorted_path if algorithm == "binary_search" else input_path
                        runs = {language: [] for language in implementations}
                        order = []
                        for round_number in range(args.rounds):
                            current = rotation(implementations, round_number)
                            order.append(current)
                            for language in current:
                                if language == "agentlang":
                                    cmd = implementations[language] + [str(config(size, kind, distribution, algorithm)),
                                                                      str(args.warmup), str(args.samples), str(expected)]
                                else:
                                    cmd = implementations[language] + [kind, algorithm, str(path), str(args.warmup),
                                                                      str(args.samples), str(expected)]
                                runs[language].append(sample(cmd, expected, args.samples))
                        report["cases"].append({"size": size, "type": kind, "distribution": distribution,
                                                "algorithm": algorithm, "checksum": str(expected), "order": order,
                                                "implementations": {
                                                    language: {"median_ns": statistics.median(n for run in results for n in run["ns_per_step"]),
                                                               "runs": results}
                                                    for language, results in runs.items()}})
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
