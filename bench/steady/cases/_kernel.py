"""Shared adapter of the five steady kernels: bench/programs/<case>.zorn against bench/ref/<case>.c."""
import hashlib
from pathlib import Path

from steady import steady

BENCH = Path(steady.BENCH)

STEPS, WARMUP = 40, 5


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def prepare(ctx):
    name = ctx.name
    source = BENCH / "programs" / f"{name}.zorn"
    control = BENCH / "ref" / f"{name}.c"
    harness = BENCH / "harness" / "bench_host.c"
    bundle, host, ref = ctx.out / "kernel.zornbundle", ctx.out / "bench_host", ctx.out / "reference.so"
    ctx.run_all([(ctx.zorn_build_command(source, bundle), f"zorn build {name}"),
                 (steady.host_command(ctx.cc, host), "harness build"),
                 ([*ctx.cc, *steady.REF_FLAGS, control, "-o", ref], "C control build")])
    _, manifest, cell = ctx.cell(source, bundle)
    ctx.fingerprint(control, harness)
    args = ["--validate", steady.VALIDATE_STEPS, "--warmup", WARMUP, "--steps", STEPS, "--samples", 1]
    return {"unit": "step", "units": STEPS,
            "phase": f"{STEPS} steps after {steady.VALIDATE_STEPS} validated and {WARMUP} warm-up steps",
            "setup": {"workload": name, "source_sha256": sha256(source), "c_sha256": sha256(ref),
                      "build": manifest["build"], "harness_sha256": sha256(harness),
                      "flags": {"c_control": steady.REF_FLAGS, "harness": steady.HOST_FLAGS},
                      "steps": STEPS, "warmup": WARMUP, "validate": steady.VALIDATE_STEPS},
            "commands": {"zorn": [host, "step", cell, *args], "c": [host, "ref", ref, *args]}}


def sample(ctx, prep, side):
    out = ctx.run_json(prep["commands"][side], f"{side} sample")
    return {"ns_per_unit": out["ns_per_step"][0], "result": out["result"], "result_final": out["result_final"]}


def check(prep, side, sample):
    """The checksum after the validated steps must equal the independent Python model."""
    name = prep["setup"]["workload"]
    if sample["result"] != steady.EXPECTED[name]:
        raise ValueError(f"{name}: {side} checksum {sample['result']} != oracle {steady.EXPECTED[name]}")
