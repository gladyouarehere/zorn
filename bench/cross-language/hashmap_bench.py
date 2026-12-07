#!/usr/bin/env python3
"""Compare string-key maps, with separate checked operations on one Linux CPU."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SOURCES = HERE / "hashmap"
sys.path.insert(0, str(HERE))
import run as common
from storage_bench import stats

MASK = 0xffffffff
PHASES = {"insert_fresh": 0, "lookup_hit": 1, "lookup_miss": 2,
          "lookup_mixed_zipf": 3, "update": 4, "churn": 5,
          "delete": 6, "iteration": 7, "insert_presized": 8}
PRESIZED = {"C++", "Rust", "Go", "Java"}
LANGUAGES = ("agentlang", "C++", "Rust", "Go", "Java", "Node.js", "Python")
DEFAULT_ROUNDS = 2 * len(LANGUAGES)


def expected(n):
    """Independent oracle: fingerprints the expected key/value pairs, not a map."""
    base = updated = 0
    for i in range(n):
        h = 2166136261
        for byte in f"{i:08x}".encode("ascii"):
            h = ((h ^ byte) * 16777619) & MASK
        base = (base + (h ^ (i + 1))) & MASK
        updated = (updated + (h ^ (i + 2))) & MASK
    random = 1
    mixed = 0
    for i in range((n + 1) // 2):
        random = (random * 1664525 + 1013904223) & MASK
        band = (random >> 8) % n.bit_length()
        random = (random * 1664525 + 1013904223) & MASK
        width = 1 << band
        rank = (width - 1 + (random >> 8) % width) % n
        mixed = (mixed + rank + 1 + (2 * i + 1 < n)) & MASK
    return {
        "insert_fresh": (n, base), "insert_presized": (n, base),
        "lookup_hit": ((n * (n + 1) // 2) & MASK, base),
        "lookup_miss": (n, base), "lookup_mixed_zipf": (mixed, base),
        "update": ((n * (n + 3) // 2) & MASK, updated),
        "churn": (n, updated), "delete": (n, 0), "iteration": (base, base),
    }


def build(out, cli):
    steady = common.steady
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    host = out / "bench_host"
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    launcher = out / "storage_rss"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)
    bundle = out / "map.albundle"
    common.output(cli, "--json", "build", SOURCES / "workload.alproj", "-o", bundle,
                  env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    cpp, rust, go = out / "map-cpp", out / "map-rust", out / "map-go"
    common.output("g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", SOURCES / "map.cpp", "-o", cpp)
    common.output("rustc", "--edition=2024", "-C", "opt-level=2", SOURCES / "map.rs", "-o", rust)
    common.output("go", "build", "-o", go, SOURCES / "map.go")
    classes = out / "java"
    classes.mkdir()
    common.output("javac", "-d", classes, SOURCES / "MapBench.java")
    commands = {"agentlang": [host, "step", bundle / manifest["binary"]],
                "C++": [cpp], "Rust": [rust], "Go": [go],
                "Java": ["java", "-cp", classes, "MapBench"],
                "Node.js": ["node", SOURCES / "map.js"],
                "Python": [sys.executable, "-IB", SOURCES / "map.py"]}
    return commands, launcher, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def sample(command, launcher, language, n, phase, oracle):
    op = PHASES[phase]
    if language == "agentlang":
        args = ["--size", str(op * 1000000 + n), "--steps", "1", "--samples", "1",
                "--warmup", "0", "--validate", "1", "--post-validate", "1"]
    else:
        args = [str(n), str(op)]
    process = subprocess.run([launcher, *command, *args], capture_output=True, text=True)
    if process.returncode:
        raise RuntimeError(f"{language} {n} {phase} failed ({process.returncode}):\n{process.stdout}\n{process.stderr}")
    log = process.stderr.splitlines()
    marker = "__AL_PEAK_RSS_KIB__="
    if not log or not log[-1].startswith(marker):
        raise ValueError(f"{language} did not report peak RSS")
    rss = int(log[-1][len(marker):])
    data = json.loads(process.stdout)
    if language == "agentlang":
        packed = data["result_final"]
        result, fingerprint = packed & MASK, packed >> 32
        times = data["ns_per_step"]
        if len(times) != 1:
            raise ValueError("agentlang reported an incorrect number of samples")
        ns = times[0]
    else:
        result, fingerprint, ns = data["result"], data["fingerprint"], data["ns"]
    if (result, fingerprint) != oracle or ns <= 0 or rss <= 0:
        raise ValueError(f"{language} {n} {phase}: got result={result}, fingerprint={fingerprint}, "
                         f"ns={ns}, RSS={rss}; expected {oracle}")
    return {"result": result, "fingerprint": fingerprint, "ns": ns, "peak_rss_kib": rss}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", default="1000,10000,100000,500000", help="comma-separated key counts")
    parser.add_argument("--rounds", type=int, default=DEFAULT_ROUNDS)
    args = parser.parse_args()
    try:
        sizes = [int(size) for size in args.sizes.split(",")]
    except ValueError:
        parser.error("sizes must be comma-separated integers")
    if not sizes or any(size <= 0 or size >= 1000000 for size in sizes) or len(set(sizes)) != len(sizes):
        parser.error("sizes must be distinct and between 1 and 999999")
    if args.rounds < 1:
        parser.error("rounds must be positive")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [name for name in ("gcc", "g++", "rustc", "go", "node", "java", "javac") if not shutil.which(name)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    os.sched_setaffinity(0, {args.cpu})
    tools = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    tools["go"] = common.output("go", "version")
    tools.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                  for name in ("java", "javac")})
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    files = sorted(SOURCES.iterdir()) + [Path(__file__), ROOT / "stdlib/textmap/map.al",
            ROOT / "stdlib/textmap/counts.alproj", ROOT / "bench/harness/bench_host.c", HERE / "storage_rss.c",
            ROOT / "bench/docker/Dockerfile", ROOT / "bench/docker/run.sh"]
    files += [ROOT / "runtime/src" / (name + ".c") for name in common.steady.HOST_SOURCES]
    files += [ROOT / "providers" / name for name in common.steady.PROVIDER_SOURCES]
    report = {"project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "project_worktree_dirty": bool(common.output("git", "-C", ROOT, "status", "--porcelain",
                                                         env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"})),
              "started_utc": datetime.now(timezone.utc).isoformat(), "cpu": args.cpu, "sizes": sizes,
              "rounds": args.rounds, "tools": tools,
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
              "build_flags": {"C++": ["-std=c++17", "-O2"], "Rust": ["--edition=2024", "-C", "opt-level=2"],
                              "Go": ["go", "build"]}, "sizes_results": {}}
    with tempfile.TemporaryDirectory(prefix="al-hashmap-") as temporary:
        commands, launcher, report["bundle"] = build(Path(temporary), args.agentlang.resolve())
        report["conditions_before"] = common.conditions(args.cpu)
        for n in sizes:
            oracles = expected(n)
            result = {language: {phase: [] for phase in PHASES if phase != "insert_presized" or language in PRESIZED}
                      for language in LANGUAGES}
            order = []
            for round_number in range(args.rounds):
                rotation = common.rotation(list(LANGUAGES), round_number)
                order.append(rotation)
                for language in rotation:
                    print(f"hashmap: {n} keys round {round_number + 1} {language}", file=sys.stderr, flush=True)
                    for phase in result[language]:
                        result[language][phase].append(sample(commands[language], launcher, language, n, phase, oracles[phase]))
            report["sizes_results"][str(n)] = {"order": order, "expected": oracles, "implementations": {
                language: {phase: {"ns": stats([run["ns"] for run in runs]),
                                   "ns_per_operation_median": stats([run["ns"] for run in runs])["median"] / n,
                                   "peak_rss_kib": stats([run["peak_rss_kib"] for run in runs]), "runs": runs}
                           for phase, runs in phases.items()}
                for language, phases in result.items()}}
        report["conditions_after"] = common.conditions(args.cpu)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
