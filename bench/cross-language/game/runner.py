#!/usr/bin/env python3
"""Build and compare deterministic Connect Four and Game of Life kernels."""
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
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
import run as common


def load_oracle():
    spec = importlib.util.spec_from_file_location("game_benchmark_oracle", HERE / "oracle.py")
    if spec is None or spec.loader is None:
        raise ImportError("cannot load game benchmark oracle")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


oracle = load_oracle()
IMPLEMENTATIONS = ("zorn (gcc)", "zorn (clang)", "C", "C++", "Rust", "Go", "Zig", "Java", "Node.js", "Python")
CFLAGS = ["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
CPPFLAGS = ["-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
RUSTFLAGS = ["--edition=2024", "-C", "opt-level=2", "--crate-type=staticlib"]
ZIGFLAGS = ["-O", "ReleaseFast", "-lc"]


def build(out, cli, native_only=False):
    commands = {}
    bundles = {}
    if not native_only:
        host = out / "agent_host"
        steady = common.steady
        sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
        providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
        common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                      HERE / "agent_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
        for cc in ("gcc", "clang"):
            bundle = out / (cc + ".zornbundle")
            common.output(cli, "--json", "build", HERE / "workload.zorn", "-o", bundle, env={**os.environ, "CC": cc})
            manifest = json.loads((bundle / "manifest.json").read_text())
            commands[f"zorn ({cc})"] = [str(host), str(bundle / manifest["binary"])]
            bundles[cc] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    c, cpp, rustobj, rust, go, zigobj, zig, classes = (out / name for name in
        ("c", "cpp", "rust.a", "rust", "go", "zig.o", "zig", "classes"))
    common.output("gcc", *CFLAGS, HERE / "native.c", HERE / "native_main.c", "-o", c)
    # Compile the shared launcher as C and the measured C++ kernel as C++.
    launcher = out / "main.o"
    common.output("gcc", *CFLAGS, "-c", HERE / "native_main.c", "-o", launcher)
    common.output("g++", *CPPFLAGS, HERE / "native.c", launcher, "-o", cpp)
    common.output("rustc", *RUSTFLAGS, HERE / "kernel.rs", "-o", rustobj)
    common.output("gcc", launcher, rustobj, "-o", rust, "-ldl", "-lpthread", "-lm")
    common.output("go", "build", "-o", go, HERE / "bench.go")
    common.output("zig", "build-obj", *ZIGFLAGS, f"-femit-bin={zigobj}", HERE / "kernel.zig")
    common.output("gcc", launcher, zigobj, "-o", zig)
    classes.mkdir()
    common.output("javac", "-d", classes, HERE / "Game.java")
    commands.update({"C": [str(c)], "C++": [str(cpp)], "Rust": [str(rust)], "Go": [str(go)],
                     "Zig": [str(zig)], "Java": ["java", "-cp", str(classes), "Game"],
                     "Node.js": ["node", str(HERE / "bench.js")], "Python": [sys.executable, "-B", str(HERE / "bench.py")]})
    return commands, bundles


def sample(command, mode, amount, parameter, expected, output):
    if output.exists():
        output.unlink()
    process = subprocess.run([*map(str, command), str(mode), str(amount), str(parameter), str(output)],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if process.returncode:
        raise RuntimeError(f"{command[0]} failed ({process.returncode}): {process.stderr}")
    result = json.loads(process.stdout)
    if not isinstance(result.get("elapsed_ns"), int) or result["elapsed_ns"] <= 0:
        raise ValueError(f"{command[0]} invalid elapsed time")
    for key in ("nodes", "best", "scores", "visits", "points"):
        if result.get(key) != expected[key]:
            raise ValueError(f"{command[0]} {key} mismatch: {result.get(key)} != {expected[key]}")
    if mode == 2:
        data = output.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if len(data) != parameter * parameter // 8 or digest != expected["grid_sha256"]:
            raise ValueError(f"{command[0]} Life grid mismatch: length={len(data)} sha256={digest}")
        result["grid_sha256"] = digest
        result["cells_per_sec"] = parameter * parameter * amount * 1_000_000_000 / result["elapsed_ns"]
    else:
        result["nodes_per_sec"] = result["nodes"] * 1_000_000_000 / result["elapsed_ns"]
        if mode == 1:
            result["simulations_per_sec"] = amount * 1_000_000_000 / result["elapsed_ns"]
    return result


def summarize(runs, mode):
    rate = "cells_per_sec" if mode == 2 else "nodes_per_sec"
    summary = {"median_ns": statistics.median(run["elapsed_ns"] for run in runs),
               "median_" + rate: statistics.median(run[rate] for run in runs), "runs": runs}
    if mode == 1:
        summary["median_simulations_per_sec"] = statistics.median(run["simulations_per_sec"] for run in runs)
    return summary


def expected_result(mode, amount, parameter):
    if mode == 0:
        return oracle.alpha_beta(amount, parameter)
    if mode == 1:
        return oracle.mcts(amount, parameter)
    return {"nodes": 0, "best": 0, "scores": [0] * 7, "visits": [0] * 7, "points": [0] * 7,
            "grid_sha256": hashlib.sha256(oracle.life_bits(parameter, amount)).hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zorn", type=Path, default=Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--alpha-depth", type=int, default=8)
    parser.add_argument("--mcts-iterations", type=int, default=4096)
    parser.add_argument("--life-size", type=int, default=1024)
    parser.add_argument("--life-generations", type=int, default=200)
    parser.add_argument("--fixtures", nargs="+", type=int, choices=[0, 1], default=[0, 1])
    parser.add_argument("--rounds", type=int, default=1)
    args = parser.parse_args()
    if not (1 <= args.alpha_depth <= 12 and 1 <= args.mcts_iterations <= 1_000_000 and
            32 <= args.life_size <= 1024 and args.life_size % 32 == 0 and
            1 <= args.life_generations <= 1_000_000 and args.rounds > 0 and args.cpu in os.sched_getaffinity(0)):
        parser.error("invalid workload parameters or CPU")
    os.sched_setaffinity(0, {args.cpu})
    tools = {}
    for tool in ("gcc", "g++", "clang", "rustc", "go", "zig", "java", "javac", "node"):
        flag = "-version" if tool in ("java", "javac") else ("version" if tool in ("go", "zig") else "--version")
        tools[tool] = common.output(tool, flag, stderr=subprocess.STDOUT).splitlines()[0]
    tools["python"] = platform.python_implementation() + " " + platform.python_version()
    sources = sorted(p for p in HERE.iterdir() if p.is_file()) + [ROOT / "bench/harness/bench_host.c"]
    report = {"schema_version": 1, "revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "worktree_dirty": bool(common.output("git", "-C", ROOT, "status", "--porcelain")),
              "started_utc": datetime.now(timezone.utc).isoformat(), "cpu": args.cpu, "rounds": args.rounds,
              "tools": tools, "kernel": platform.release(),
              "flags": {"c": CFLAGS, "cpp": CPPFLAGS, "rust": RUSTFLAGS, "zig": ZIGFLAGS,
                        "zorn": "see bundle build flags", "go": ["build"]},
              "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources},
              "results": {}}
    cases = [("alpha", 0, args.alpha_depth, f) for f in args.fixtures]
    cases += [("mcts", 1, args.mcts_iterations, f) for f in args.fixtures]
    cases += [("life", 2, args.life_generations, args.life_size)]
    with tempfile.TemporaryDirectory(prefix="zorn-game-") as temp:
        out = Path(temp)
        commands, report["bundles"] = build(out, args.zorn.resolve())
        if tuple(commands) != IMPLEMENTATIONS:
            raise AssertionError("unexpected implementations")
        report["conditions_before"] = common.conditions(args.cpu)
        for name, mode, amount, parameter in cases:
            print(f"game: {name} amount={amount} parameter={parameter}", file=sys.stderr, flush=True)
            expected = expected_result(mode, amount, parameter)
            results = {language: [] for language in IMPLEMENTATIONS}
            orders = []
            for round_number in range(args.rounds):
                rotation = common.rotation(list(IMPLEMENTATIONS), round_number)
                orders.append(rotation)
                for language in rotation:
                    results[language].append(sample(commands[language], mode, amount, parameter, expected, out / "grid.bin"))
            report["results"][f"{name}/{amount}/{parameter}"] = {
                "expected": expected, "order": orders,
                "implementations": {language: summarize(runs, mode) for language, runs in results.items()}}
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during benchmark")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
