#!/usr/bin/env python3
"""Compare oracle-checked scalar Benchmarks Game workloads in one container."""
import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run as common

ROOT = HERE.parents[1]
# Fannkuch pairs are the published checksum and maximum flips. The +1 bias
# represents the N=2 checksum of -1; every supported maximum is below 128.
FANNKUCH = {10: (73196, 38), 11: (556355, 51), 12: (3968050, 65)}
# Rounded to nine decimal places after ten power iterations.
SPECTRAL = {500: 1274224116, 2000: 1274224152, 5500: 1274224153}
CASES = {"fannkuch": {n: (c + 1) * 128 + flips for n, (c, flips) in FANNKUCH.items()},
         "spectral": SPECTRAL}
PORTS = ("fannkuch.al", "spectral_norm.al", "benchgame_ref.c", "benchgame.rs", "benchgame.zig",
         "benchgame.go", "BenchGameJava.java", "benchgame.js", "benchgame.lua", "benchgame.py",
         "benchgame_bench.py")
TOOLS = ("gcc", "clang", "g++", "rustc", "zig", "go", "java", "javac", "node", "luajit", "python3")


def build(out, cli):
    """Build every implementation in the same environment, with no tool skips."""
    include = ROOT / "bench/ref"
    steady = common.steady
    host = out / "bench_host"
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", include,
                  ROOT / "bench/harness/bench_host.c", *sources, *providers,
                  "-o", host, "-pthread", "-ldl", "-lm")
    rust = out / "benchgame_rust.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "benchgame.rs", "-o", rust)
    zig = {}
    for mode in common.ZIG_MODES:
        zig[mode] = out / f"benchgame_zig_{mode}.a"
        common.output("zig", "build-lib", *common.ZIG_FLAGS, "-O", mode, "--cache-dir", out / "zig-cache",
                      f"-femit-bin={zig[mode]}", HERE / "benchgame.zig")
    go = out / "benchgame_go"
    common.output("go", "build", "-o", go, HERE / "benchgame.go")
    classes = out / "classes"
    classes.mkdir()
    common.output("javac", "-d", classes, HERE / "BenchGameJava.java")

    builds = {}
    bundles = {}
    for name in CASES:
        fn = "fannkuch" if name == "fannkuch" else "spectral_norm"
        source = HERE / f"{fn}.al"
        define = ["-DFANNKUCH"] if name == "fannkuch" else []
        native = {}
        for cc in ("gcc", "clang"):
            bundle = out / f"{fn}-{cc}.albundle"
            common.output(cli, "--json", "build", source, "-o", bundle, env={**os.environ, "CC": cc})
            manifest = json.loads((bundle / "manifest.json").read_text())
            bundles[f"{name} ({cc})"] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "build")}
            native[f"agentlang ({cc})"] = [host, "step", bundle / manifest["binary"]]
            lib = out / f"{fn}-c-{cc}.so"
            common.output(cc, *common.C_FLAGS[2], *define, "-I", include, HERE / "benchgame_ref.c", "-o", lib, "-lm")
            native[f"C ({cc})"] = [host, "ref", lib]
        cpp = out / f"{fn}-cpp.so"
        common.output("g++", *common.CPP_FLAGS, *define, "-I", include, "-x", "c++",
                      HERE / "benchgame_ref.c", "-o", cpp, "-lm")
        native["C++ (g++)"] = [host, "ref", cpp]
        for label, library in [("Rust", rust), *((f"Zig ({mode})", path) for mode, path in zig.items())]:
            lib = out / f"{fn}-{label.replace(' ', '_').replace('(', '').replace(')', '')}.so"
            common.output("gcc", *common.C_FLAGS[2], *define, "-DEXTERNAL_KERNEL", f"-Dbenchgame_kernel={fn}",
                          "-I", include, HERE / "benchgame_ref.c", library, *common.ZIG_LINK_FLAGS, "-o", lib, "-lm")
            native[label] = [host, "ref", lib]
        managed = {
            "Go": [go],
            "Java (HotSpot)": ["java", "-cp", classes, "BenchGameJava"],
            "Node.js (V8)": ["node", HERE / "benchgame.js"],
            "LuaJIT": ["luajit", HERE / "benchgame.lua"],
            "Python": [sys.executable, "-IB", HERE / "benchgame.py"],
        }
        builds[name] = (native, managed)
    return builds, bundles


def measure(command, native, name, size, expected, warmup, samples):
    if native:
        args = [*command, "--size", str(size), "--steps", "1", "--validate", "1",
                "--expect-f64", str(expected), "0", "--warmup", str(warmup), "--samples", str(samples)]
    else:
        args = [*command, name, str(size), str(expected), str(warmup), str(samples)]
    try:
        result = json.loads(common.output(*args, stderr=subprocess.STDOUT))
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"benchmark failed: {error.cmd}\n{error.output}") from error
    # The native harness checks the validation step, every warmup and every
    # sample; managed ports do likewise. Both encodings are exact below 2**53.
    if result["result"] != expected or (native and result["result_final"] != expected):
        raise ValueError(f"oracle mismatch for {name}({size}): {result}")
    timings = result["ns_per_step"]
    if len(timings) != samples or not all(math.isfinite(x) and x > 0 for x in timings):
        raise ValueError(f"invalid timings: {result}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get(
        "AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--workload", choices=["both", *CASES], default="both")
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--warmup", type=int, default=0)
    parser.add_argument("--samples", type=int, default=1)
    args = parser.parse_args()
    if args.rounds < 1 or args.warmup < 0 or args.samples < 1:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error("CPU is outside the available affinity mask")
    if missing := [tool for tool in TOOLS if not shutil.which(tool)]:
        parser.error("missing toolchains: " + ", ".join(missing))
    os.sched_setaffinity(0, {args.cpu})
    versions = {}
    for tool in TOOLS:
        flag = ("version" if tool in ("zig", "go") else "-v" if tool == "luajit"
                else "-version" if tool in ("java", "javac") else "--version")
        versions[tool] = common.output(tool, flag, stderr=subprocess.STDOUT).splitlines()[0]
    report = {
        "benchmark": "Benchmarks Game scalar kernels",
        "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "cpu": args.cpu, "platform": platform.platform(), "tools": versions,
        "sources_sha256": {name: hashlib.sha256((HERE / name).read_bytes()).hexdigest() for name in PORTS},
        "flags": {"c": common.C_FLAGS[2], "cpp": common.CPP_FLAGS, "rust": common.RUST_FLAGS,
                  "zig": common.ZIG_FLAGS, "zig_modes": common.ZIG_MODES},
        "rounds": args.rounds, "warmup": args.warmup, "samples": args.samples,
        "cases": {},
    }
    with tempfile.TemporaryDirectory(prefix="al-benchgame-") as temp:
        builds, report["bundles"] = build(Path(temp), args.agentlang.resolve())
        report["conditions_before"] = common.conditions(args.cpu)
        for name, sizes in CASES.items():
            if args.workload not in ("both", name):
                continue
            native, managed = builds[name]
            commands = native | managed
            report["cases"][name] = {}
            for size, expected in sizes.items():
                runs = {label: [] for label in commands}
                orders = []
                for round_number in range(args.rounds):
                    labels = common.rotation(list(commands), round_number)
                    orders.append(labels)
                    for label in labels:
                        print(f"{name} n={size}: {label}", file=sys.stderr, flush=True)
                        runs[label].append(measure(commands[label], label in native, name, size, expected,
                                                   args.warmup, args.samples))
                item = {"expected": expected, "order": orders,
                        "implementations": {label: {"latency_ns": common.stats(
                            [ns for run in samples for ns in run["ns_per_step"]]), "runs": samples}
                            for label, samples in runs.items()}}
                if name == "fannkuch":
                    item["checksum"], item["max_flips"] = FANNKUCH[size]
                else:
                    item["eigenvalue_9_digits"] = f"{expected // 1_000_000_000}.{expected % 1_000_000_000:09d}"
                report["cases"][name][size] = item
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
    print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
