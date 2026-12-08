"""Checked TextMap mixed hit/miss lookups against an open-addressed C17 map (ns per lookup)."""
import ast
import math
from pathlib import Path

from steady import steady

REPO = Path(steady.REPO)
HASHMAP = REPO / "bench" / "cross-language" / "hashmap"
oracle_path = HASHMAP.parent / "hashmap_bench.py"
tree = ast.parse(oracle_path.read_bytes(), str(oracle_path))
body = [node for node in tree.body
        if (isinstance(node, ast.FunctionDef) and node.name == "expected") or
        (isinstance(node, ast.Assign) and any(getattr(t, "id", None) == "MASK" for t in node.targets))]
names = {}
exec(compile(ast.Module(body=body, type_ignores=[]), str(oracle_path), "exec"), names)  # noqa: S102
expected = names["expected"]

N = 2048
RUNS = 32
OP = 3


def prepare(ctx):
    out = ctx.out
    source = HASHMAP / "workload.zornproj"
    bundle, host, control = out / "map.zornbundle", out / "bench_host", out / "map-c"
    cflags = [*steady.HOST_FLAGS, "-fPIC", "-fno-strict-aliasing", "-ffp-contract=off"]
    host_build = [*ctx.cc, *steady.HOST_FLAGS, "-I", REPO / "runtime/include", "-I", REPO / "bench/ref",
                  REPO / "bench/harness/bench_host.c",
                  *(REPO / "runtime/src" / f"{s}.c" for s in steady.HOST_SOURCES),
                  *(REPO / "providers" / s for s in steady.PROVIDER_SOURCES),
                  "-o", host, "-pthread", "-ldl", "-lm"]
    ctx.run_all([(ctx.zorn_build_command(source, bundle), "zorn build hashmap workload"),
                 (host_build, "benchmark host build"),
                 ([*ctx.cc, *cflags, HASHMAP / "map_c.c", "-o", control], "C map control build")])
    _, manifest, cell = ctx.cell(source, bundle)
    if "-ffp-contract=off" not in manifest["build"]["flags"].split():
        raise ValueError("the Zorn bundle permits floating-point contraction")
    ctx.fingerprint(HASHMAP / "workload.zorn", HASHMAP / "map_c.c", HASHMAP.parent / "hashmap_bench.py",
                    REPO / "stdlib/textmap/counts.zornproj", REPO / "stdlib/textmap/map.zorn",
                    REPO / "bench/harness/bench_host.c")
    return {
        "unit": "lookup", "units": RUNS * N,
        "phase": f"{RUNS} fresh maps x {N} seeded alternating hit/miss lookups",
        "setup": {"workload": "lookup_mixed_zipf", "keys": N, "key_bytes": 8, "seed": 1,
                  "runs_per_sample": RUNS, "capacity": {"zorn": 4096, "c": 4096},
                  "timed": {"zorn": "one guarded step containing the lookup loop",
                            "c": "the lookup loop; preparation and fingerprinting excluded"},
                  "representation": "Zorn: owned String entries and Seq<usize> buckets; "
                                    "C: fixed eight-byte keys, uint64 values and uint32 buckets; "
                                    "both use FNV-1a, linear probing and 50% occupancy",
                  "flags": {"c": cflags, "host": steady.HOST_FLAGS}, "build": manifest["build"]},
        "expected": expected(N)["lookup_mixed_zipf"],
        "commands": {"zorn": [host, "step", cell, "--size", str(OP * 1000000 + N),
                              "--steps", "1", "--samples", "1", "--warmup", "0",
                              "--validate", "1", "--post-validate", "1"],
                     "c": [control]},
    }


def check(prep, side, sample):
    want_result, want_fingerprint = prep["expected"]
    if (sample.get("result"), sample.get("result_final")) != (want_result, want_fingerprint):
        raise ValueError(f"{side} lookup or final fingerprint fails independent oracle")


def sample(ctx, prep, side):
    total = 0
    for run in range(RUNS):
        data = ctx.run_json(prep["commands"][side], f"{side} map lookup run {run + 1}")
        if side == "zorn":
            packed = data["result_final"]
            times = data["ns_per_step"]
            if len(times) != 1:
                raise ValueError("zorn reported an incorrect number of samples")
            ns = times[0]
            result, fingerprint = packed & 0xffffffff, packed >> 32
        else:
            ns, result, fingerprint = data["ns"], data["result"], data["fingerprint"]
            if data["initial_fingerprint"] != prep["expected"][1]:
                raise ValueError("C initial fingerprint fails independent oracle")
        if type(ns) not in (int, float) or not math.isfinite(ns) or ns <= 0:
            raise ValueError(f"{side} reported an invalid elapsed time")
        row = {"result": result, "result_final": fingerprint}
        check(prep, side, row)
        total += ns
    return {**row, "ns_per_unit": total / (RUNS * N)}
