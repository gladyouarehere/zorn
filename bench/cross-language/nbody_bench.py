#!/usr/bin/env python3
"""Compare strict f64 AWFY NBody integrations on one Linux CPU."""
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
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import go_bench
import run as common

ROOT = HERE.parents[1]
# The first two energies come from the pinned upstream Python integration.
# AWFY publishes the 250,000-step energy in its own verifier.
ENERGIES = {
    1000: -0.169087605234606,
    25000: -0.16907126522770957,
    250000: -0.1690859889909308,
}
TOLERANCE = 1e-12
COMPILERS = ("gcc", "clang")
TOOLS = (*COMPILERS, "rustc", "zig", "go", "java", "javac", "node")
PORT_FILES = ("nbody.al", "nbody_ref.c", "nbody.rs", "nbody.zig", "NBodyJava.java", "nbody.js", "nbody_bench.py",
              "go_bench.py", "storage_rss.c", *go_bench.SOURCES)


def verify_upstream(upstream):
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        raise ValueError(f"AWFY checkout must be at {common.UPSTREAM}")
    dirs = ["benchmarks/Java/src/nbody", "benchmarks/JavaScript", "benchmarks/Python"]
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *dirs):
        raise ValueError("AWFY source directories have local changes")


def check_energy(energy, expected, tolerance=TOLERANCE):
    if energy is None or not abs(energy - expected) <= tolerance:
        raise ValueError(f"NBody energy {energy}, expected {expected} within {tolerance}")


def python_sample(upstream, steps, expected, tolerance, warmup, samples):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    from nbody import NBodySystem

    def kernel():
        system = NBodySystem()
        for _ in range(steps):
            system.advance(0.01)
        return system.energy()

    first = kernel()
    check_energy(first, expected, tolerance)
    for _ in range(warmup):
        check_energy(kernel(), expected, tolerance)
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
        check_energy(last, expected, tolerance)
    return {"result": first, "result_final": last, "ns_per_batch": times}


def build(out, upstream, cli):
    host = out / "bench_host"
    include = ROOT / "bench/ref"
    harness = ROOT / "bench/harness/bench_host.c"
    steady = common.steady
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", include,
                  harness, *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")

    native, managed, bundles = {}, {}, {}
    adapter = HERE / "nbody_ref.c"
    for cc in COMPILERS:
        bundle = out / f"nbody-{cc}.albundle"
        common.output(cli, "--json", "build", HERE / "nbody.al", "-o", bundle,
                      env={**os.environ, "CC": cc})
        manifest = json.loads((bundle / "manifest.json").read_text())
        bundles[cc] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
        native[f"agentlang ({cc})"] = [host, "step", bundle / manifest["binary"]]

        so = out / f"nbody-{cc}.so"
        common.output(cc, *common.C_FLAGS[2], "-I", include, adapter, "-o", so, "-lm")
        native[f"C ({cc})"] = [host, "ref", so]

    rust = out / "libnbody_rust.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "nbody.rs", "-o", rust)
    libraries = [("Rust", rust)]
    for mode in common.ZIG_MODES:
        library = out / f"libnbody_zig_{mode}.a"
        common.output("zig", "build-lib", *common.ZIG_FLAGS, "-O", mode,
                      "--cache-dir", out / "zig-cache", f"-femit-bin={library}", HERE / "nbody.zig")
        libraries.append((f"Zig ({mode})", library))
    for label, library in libraries:
        so = library.with_suffix(".so")
        common.output("gcc", *common.C_FLAGS[2], "-I", include, "-DAWFY_EXTERNAL_KERNEL",
                      adapter, library, *common.ZIG_LINK_FLAGS, "-o", so, "-lm")
        native[label] = [host, "ref", so]

    go, go_build = go_bench.build(out)
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", out / "storage_rss")
    managed["Go"] = [go, "nbody"]

    classes = out / "java"
    classes.mkdir()
    java_source = upstream / "benchmarks/Java/src/nbody"
    common.output("javac", "-d", classes, java_source / "Body.java",
                  java_source / "NBodySystem.java", HERE / "NBodyJava.java")
    managed["Java (upstream)"] = ["java", "-cp", classes, "NBodyJava"]
    managed["Node.js (upstream)"] = ["node", HERE / "nbody.js", upstream / "benchmarks/JavaScript"]
    managed["Python (upstream)"] = [sys.executable, "-IB", __file__, "--python-sample", upstream]
    return native, managed, bundles, go_build


def command_for(command, native, steps, expected, warmup, samples):
    if native:
        return [*command, "--size", str(steps), "--steps", "1", "--validate", "1",
                "--expect-f64", str(expected), str(TOLERANCE),
                "--warmup", str(warmup), "--samples", str(samples)]
    return [*command, str(steps), str(expected), str(TOLERANCE), str(warmup), str(samples)]


def measure(command, native, steps, expected, warmup, samples, go_launcher=None):
    args = command_for(command, native, steps, expected, warmup, samples)
    try:
        result = (go_bench.sample(args, go_launcher) if go_launcher is not None
                  else json.loads(common.output(*args)))
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"NBody command failed: {error.cmd}\n{error.output}") from error
    if native or go_launcher is not None:
        result["ns_per_batch"] = result.pop("ns_per_step")
    check_energy(result["result"], expected)
    check_energy(result["result_final"], expected)
    if len(result["ns_per_batch"]) != samples or not all(
        math.isfinite(ns) and ns > 0 for ns in result["ns_per_batch"]
    ):
        raise ValueError(f"invalid NBody timings: {result}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get(
        "AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=2, help="fresh processes per implementation and size")
    parser.add_argument("--warmup", type=int, default=3, help="untimed integrations after validation")
    parser.add_argument("--samples", type=int, default=3, help="timed integrations per process")
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    if missing := [tool for tool in TOOLS if not shutil.which(tool)]:
        parser.error("missing toolchain: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    verify_upstream(upstream)
    versions = {tool: common.output(tool, "--version").splitlines()[0]
                for tool in (*COMPILERS, "rustc", "node")}
    versions["zig"] = common.output("zig", "version")
    versions.update({tool: common.output(tool, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for tool in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    files = [*(HERE / name for name in PORT_FILES), ROOT / "bench/harness/bench_host.c"]
    report = {
        "upstream": common.UPSTREAM,
        "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "sha256": {str(file.relative_to(ROOT)): hashlib.sha256(file.read_bytes()).hexdigest() for file in files},
        "tools": versions,
        "native_flags": {"c": common.C_FLAGS[2], "rust": common.RUST_FLAGS,
                         "zig": common.ZIG_FLAGS, "zig_modes": common.ZIG_MODES},
        "cpu": args.cpu, "rounds": args.rounds, "warmup": args.warmup, "samples_per_round": args.samples,
        "time_unit": "ns per complete simulation",
        "tolerance": TOLERANCE,
        "cases": {},
    }
    with tempfile.TemporaryDirectory(prefix="al-nbody-") as temporary:
        os.sched_setaffinity(0, {args.cpu})
        out = Path(temporary)
        native, managed, report["bundles"], report["go"] = build(out, upstream, args.agentlang.resolve())
        versions["go"] = report["go"]["version"]
        report["conditions_before"] = common.conditions(args.cpu)
        commands = {**native, **managed}
        for steps, expected in ENERGIES.items():
            runs = {label: [] for label in commands}
            order = []
            for round_number in range(args.rounds):
                labels = list(commands)
                offset = (round_number // 2) % len(labels)
                labels = labels[offset:] + labels[:offset]
                if round_number % 2:
                    labels.reverse()
                order.append(labels)
                for label in labels:
                    launcher = out / "storage_rss" if label == "Go" else None
                    runs[label].append(measure(commands[label], label in native, steps,
                                               expected, args.warmup, args.samples, launcher))
            report["cases"][steps] = {
                "expected": expected,
                "order": order,
                "implementations": {
                    label: {"latency_ns": common.stats([ns for sample in samples for ns in sample["ns_per_batch"]]),
                            "runs": samples}
                    for label, samples in runs.items()
                },
            }
            for metric in ("cold_startup_ns", "cold_process_ns", "peak_rss_kib"):
                report["cases"][steps]["implementations"]["Go"][metric] = common.stats(
                    [run[metric] for run in runs["Go"]])
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
    print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    if len(sys.argv) == 8 and sys.argv[1] == "--python-sample":
        _, _, upstream, steps, expected, tolerance, warmup, samples = sys.argv
        print(json.dumps(python_sample(Path(upstream), int(steps), float(expected), float(tolerance),
                                       int(warmup), int(samples))))
    else:
        main()
