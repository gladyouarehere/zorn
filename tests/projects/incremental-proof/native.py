#!/usr/bin/env python3
"""Qualify and time cold/warm native patches on the generated scaling project.

Example: python3 tests/projects/incremental-proof/native.py --size 500 --pairs 1
The default builds the release CLI and a production host; --binary and --host reuse them.
"""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "bench"))
import compiler_scaling as scaling  # noqa: E402
from measure import summary  # noqa: E402


def command(args, env):
    p = subprocess.run([str(x) for x in args], env=env, text=True, capture_output=True)
    if p.returncode:
        raise RuntimeError(f"command failed ({p.returncode}): {args}\n{p.stdout}\n{p.stderr}")
    return p.stdout


def cli(binary, env, *args):
    envelope = json.loads(command([binary, "--json", *args], env))
    if not envelope.get("ok"):
        raise RuntimeError(f"CLI refused {args}: {envelope}")
    return envelope["result"]


def phases(path):
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    if len(rows) != 1:
        raise ValueError(f"expected one native timing record, got {rows}")
    row = rows[0]
    required = ("codegen_ms", "compile_ms", "link_ms", "qualify_ms", "hits", "misses")
    if any(k not in row or not isinstance(row[k], (int, float)) or row[k] < 0 for k in required):
        raise ValueError(f"invalid native timing record: {row}")
    return {k: row[k] for k in required}


def source_variant(directory, counts, extra, dependency=False, clock=False, edited=False):
    project = scaling.write_zorn(directory, counts, extra, edited=edited)
    if dependency:
        module = directory / "m0.zorn"
        text = module.read_text()
        text = text.replace("pub fn work_0(x: u64)", "pub fn work_0(input: u64)", 1)
        text = text.replace("    let mut v = x;", "    let mut v = input;", 1)
        text = text.replace("    v = work_0(v);", "    v = work_0(work_0(v));", 1)
        module.write_text(text)
    if clock:
        root = directory / "root.zorn"
        text = root.read_text()
        text = text.replace("struct State {", "extern \"C\" fn zorn_clock_now_ns() caps [clock] -> u64;\nstruct State { last_ns: u64, max_gap_ns: u64, ticks: u64,", 1)
        text = text.replace("caps: [];", "caps: [clock];", 1)
        text = text.replace("return State { value:", "return State { last_ns: 0u64, max_gap_ns: 0u64, ticks: 0u64, value:", 1)
        text = text.replace("fn workload.step(inout s: State, dt: f64) -> void {", "fn workload.step(inout s: State, dt: f64) caps [clock] -> void {\n"
            "    let now: u64 = zorn_clock_now_ns();\n"
            "    if s.last_ns != 0u64 && now > s.last_ns {\n"
            "        let gap: u64 = now - s.last_ns;\n"
            "        if gap > s.max_gap_ns { s.max_gap_ns = gap; }\n"
            "    }\n    s.last_ns = now;\n    s.ticks = wrapping_add(s.ticks, 1u64);", 1)
        root.write_text(text)
    return project


def expected_dependency(counts, extra):
    def apply(v, module, index):
        add, factor, mask, yes, no = scaling.parameters(index)
        v = (v + add + (1 if (module, index) == (0, 0) else 0)) & scaling.MASK
        v = (v * factor + (extra if (module, index) == (0, 0) else 0)) & scaling.MASK
        return (v + yes) & scaling.MASK if v & mask == 0 else v ^ no

    v = 14
    for module, count in enumerate(counts):
        if module:
            v = apply(v, module - 1, 0)
        for index in range(count):
            if (module, index) == (0, 0):
                v = apply(v, module, index)
            v = apply(v, module, index)
    return v


def environment(area, compiler, host, cold):
    runtime = area / "runtime"
    runtime.mkdir(parents=True, mode=0o700)
    env = dict(os.environ, CC=compiler, ZORN_HOST=str(host), ZORN_RUNTIME_DIR=str(runtime),
               XDG_CACHE_HOME=str(area / "cache"))
    env.pop("ZORN_NATIVE_TIMINGS", None)
    if cold:
        env["ZORN_CACHE"] = "off"
    else:
        env.pop("ZORN_CACHE", None)
    return env


def wait_for_ticks(binary, env, target, minimum):
    deadline = time.monotonic() + 30
    while cli(binary, env, "state", target, "--path", "ticks")["value"] < minimum:
        if time.monotonic() >= deadline:
            raise RuntimeError("live host did not advance")
        time.sleep(0.016)


def one(binary, host, area, compiler, base, edited, cold, expected, clock=False, control=None, seed=None):
    env = environment(area, compiler, host, cold)
    if seed is not None:
        bundle = seed / "base.zornbundle"
        if not cold:
            shutil.copytree(seed / "cache", Path(env["XDG_CACHE_HOME"]))
    else:
        if control == "unusable":
            Path(env["XDG_CACHE_HOME"]).write_text("not a directory")
        bundle = area / "base.zornbundle"
        seed_env = dict(env)
        if control == "other_compiler":
            other = "clang" if Path(compiler).name == "gcc" else "gcc"
            seed_env["CC"] = shutil.which(other) or other
        cli(binary, seed_env, "build", base["project"], "-o", bundle)
        if control == "corrupt":
            packs = list((Path(env["XDG_CACHE_HOME"]) / "zorn/native-fragments").glob("*.pack"))
            if not packs:
                raise ValueError("seed build did not publish native packs")
            for pack in packs:
                pack.write_bytes(b"corrupt")
    flags = ("--tick-ms", "16", "--grant", "clock") if clock else ("--paused",)
    started = cli(binary, env, "run", bundle, "--detach", "--step-deadline-ms", "60000", *flags)
    target = started["id"]
    try:
        if clock:
            wait_for_ticks(binary, env, target, 2)
        timings = area / "native.jsonl"
        patch_env = dict(env, ZORN_NATIVE_TIMINGS=str(timings))
        measurement, output = scaling.timed([binary, "--json", "apply", target, edited["project"],
            "--base", started["ir_hash"], "--probation-ticks", "1", "--deadline-ms", "60000"], env=patch_env)
        envelope = json.loads(output)
        if not envelope.get("ok"):
            raise RuntimeError(f"apply refused: {envelope}")
        result = envelope["result"]
        elapsed = measurement["elapsed_ns"] / 1e6
        stats = phases(timings)
        if clock:
            ticks = cli(binary, env, "state", target, "--path", "ticks")["value"]
            wait_for_ticks(binary, env, target, ticks + 2)
        state = cli(binary, env, "state", target, "--depth", "10")["value"]
        if not clock and (state["value"] != expected or state["mode"] != {"Ready": expected}
                          or state["metrics"] != {"events": 1, "status": {"Active": expected}}):
            raise ValueError(f"incorrect edited behavior: {state}, expected {expected}")
        if clock and (state["ticks"] < 2 or state["max_gap_ns"] == 0):
            raise ValueError(f"live host did not record step gaps: {state}")
        source = cli(binary, env, "source", target)
        return {"elapsed_ms": elapsed, "peak_rss_kib": measurement["peak_rss_kib"],
                "native": stats, "state": state, "source": source,
                "result": result, "gap_ms": state["max_gap_ns"] / 1e6 if clock else None}
    finally:
        cli(binary, env, "stop", target)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--size", type=int, choices=scaling.SIZES, default=500)
    parser.add_argument("--pairs", type=int, default=1)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--compiler", choices=("gcc", "clang"), action="append")
    parser.add_argument("--controls-only", action="store_true", help="run real native cache fallback controls")
    parser.add_argument("--scenario", choices=("body", "dependency", "live_probation"), action="append",
                        help="run only the selected scenario (repeatable)")
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be positive")
    os.sched_setaffinity(0, {args.cpu})
    binary = args.binary
    if binary is None:
        subprocess.run([os.environ.get("CARGO", "cargo"), "build", "--release", "--locked", "-p", "zorn-cli", "--bin", "zorn"], cwd=ROOT / "compiler", check=True, stdout=sys.stderr)
        binary = ROOT / "compiler/target/release/zorn"
    binary = binary.resolve()
    with tempfile.TemporaryDirectory(prefix="native-proof-") as tmp:
        scratch = Path(tmp)
        host = args.host.resolve() if args.host else scaling.build_host(scratch)
        counts, extra = scaling.project_shape(args.size)
        report = {"size": args.size, "pairs": args.pairs, "cpu": args.cpu, "load_average": os.getloadavg(),
                  "limits": ["step gaps include scheduling, compilation and probation; they are not display frame presentation gaps",
                             "aggregate fragment counts do not identify which dependency invalidated a fragment"], "compilers": {}}
        for compiler in args.compiler or ["gcc", "clang"]:
            executable = shutil.which(compiler)
            if not executable:
                raise RuntimeError(f"compiler not found: {compiler}")
            version = command([executable, "--version"], os.environ).splitlines()[0]
            results = {}
            for scenario in (() if args.controls_only else (args.scenario or ("body", "dependency", "live_probation"))):
                fixture = scratch / f"{compiler}-{scenario}-fixture"
                fixture.mkdir()
                clock = scenario == "live_probation"
                base = source_variant(fixture / "base", counts, extra, clock=clock)
                edited = source_variant(fixture / "edited", counts, extra, dependency=scenario == "dependency", clock=clock, edited=True)
                expected = expected_dependency(counts, extra) if scenario == "dependency" else scaling.expected_value(counts, extra, edited=True)
                seeds = {}
                for mode in ("cold", "warm"):
                    seed = fixture / mode
                    seed.mkdir()
                    seed_env = environment(seed, executable, host, mode == "cold")
                    cli(binary, seed_env, "build", base["project"], "-o", seed / "base.zornbundle")
                    seeds[mode] = seed
                samples = {"cold": [], "warm": []}
                for pair in range(args.pairs):
                    for mode in (("cold", "warm") if pair % 2 == 0 else ("warm", "cold")):
                        area = scratch / f"{compiler}-{scenario}-{pair}-{mode}"
                        area.mkdir()
                        sample = one(binary, host, area, executable, base, edited, mode == "cold", expected, clock, seed=seeds[mode])
                        shutil.rmtree(area)
                        samples[mode].append(sample)
                    cold, warm = samples["cold"][-1], samples["warm"][-1]
                    if cold["source"] != warm["source"]:
                        raise ValueError("cold and warm canonical source differ")
                    if scenario != "live_probation" and cold["state"] != warm["state"]:
                        raise ValueError("cold and warm committed state differs")
                    if warm["native"]["misses"] == 0 or (scenario != "dependency" and warm["native"]["hits"] == 0):
                        raise ValueError(f"unexpected native reuse for {scenario}: {warm['native']}")
                    if cold["result"]["bundle_hash"] != warm["result"]["bundle_hash"]:
                        raise ValueError("cold and warm generated C bundle hashes differ")
                results[scenario] = {mode: {"elapsed_ms": summary([s["elapsed_ms"] for s in rows]),
                    "peak_rss_kib": max(s["peak_rss_kib"] for s in rows),
                    "native": {k: summary([s["native"][k] for s in rows]) for k in rows[0]["native"]},
                    **({"max_step_gap_ms": summary([s["gap_ms"] for s in rows])} if scenario == "live_probation" else {})}
                    for mode, rows in samples.items()}
                results[scenario]["evidence"] = {
                    "base_source_sha256": base["source_sha256"] if not clock else None,
                    "ir_hash": samples["warm"][0]["source"]["ir_hash"],
                    "bundle_hash": samples["warm"][0]["result"]["bundle_hash"],
                    "expected_first_step_value": expected if not clock else None,
                }
            if args.controls_only:
                controls = {}
                reference = None
                for control in ("cold", "corrupt", "unusable", "other_compiler"):
                    area = scratch / f"{compiler}-control-{control}"
                    area.mkdir()
                    base = source_variant(area / "base", counts, extra)
                    edited = source_variant(area / "edited", counts, extra, edited=True)
                    expected = scaling.expected_value(counts, extra, edited=True)
                    sample = one(binary, host, area, executable, base, edited, control == "cold", expected,
                                 control=None if control == "cold" else control)
                    if sample["native"]["hits"] != 0 or sample["native"]["misses"] == 0:
                        raise ValueError(f"{control} did not take the cold native path: {sample['native']}")
                    if reference is None:
                        reference = sample
                    elif (sample["source"] != reference["source"] or sample["state"] != reference["state"]
                          or sample["result"]["bundle_hash"] != reference["result"]["bundle_hash"]):
                        raise ValueError(f"{control} differs from cold native output")
                    controls[control] = {"native": sample["native"], "elapsed_ms": sample["elapsed_ms"],
                                         "peak_rss_kib": sample["peak_rss_kib"]}
                results["fallback_controls"] = controls
            report["compilers"][compiler] = {"version": version, "scenarios": results}
        print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
