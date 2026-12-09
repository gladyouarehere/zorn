"""Recursive fib(25) in checked Zorn versus C17, ns per top-level invocation."""
from pathlib import Path

from steady import steady

BENCH = Path(steady.BENCH)
VALIDATE, WARMUP = 3, 5
CASES = {"calls-tree": (25, 40, 13), "calls-depth": (2000, 200000, 73)}


def oracle(name, size, steps):
    if name == "calls-tree":
        a, b = 0, 1
        for _ in range(size):
            a, b = b, a + b
        value = a
    else:
        value = sum(1 for _ in range(size))
    return value + steps * (1 << 32)


def size_args(size):
    # The host reserves --size 0; both fixtures initialize size to zero.
    return ["--size", size] if size else []


def prepare(ctx):
    name = ctx.name
    size, steps, edge = CASES[name]
    source = BENCH / "programs" / f"{name}.zorn"
    control = BENCH / "ref" / f"{name}.c"
    harness = BENCH / "harness" / "bench_host.c"
    bundle, host, ref = ctx.out / "kernel.zornbundle", ctx.out / "bench_host", ctx.out / "reference.so"
    ctx.run_all([(ctx.zorn_build_command(source, bundle), f"zorn build {name}"),
                 (steady.host_command(ctx.cc, host), "harness build"),
                 ([*ctx.cc, *steady.REF_FLAGS, control, "-o", ref], "C control build")])
    _, manifest, cell = ctx.cell(source, bundle)
    ctx.fingerprint(Path(__file__), control, harness, BENCH / "ref" / "bench_ref.h")
    commands = {"zorn": [host, "step", cell], "c": [host, "ref", ref]}
    for n in (0, 1, edge):
        for side, command in commands.items():
            out = ctx.run_json([*command, *size_args(n), "--validate", 1, "--warmup", 0,
                                "--steps", 1, "--samples", 1], f"{side} {name} size {n}")
            check({"name": name, "size": n, "validate": 1, "warmup": 0, "steps": 1}, side, out)
    args = [*size_args(size), "--validate", VALIDATE, "--warmup", WARMUP,
            "--steps", steps, "--samples", 1]
    return {"unit": "invocation", "units": steps,
            "phase": f"{steps} top-level calls after {VALIDATE} validated and {WARMUP} warm-up calls",
            "setup": {"workload": name, "size": size, "edge_sizes": [0, 1, edge],
                      "build": manifest["build"], "flags": {"c_control": steady.REF_FLAGS,
                                                          "harness": steady.HOST_FLAGS},
                      "validate": VALIDATE, "warmup": WARMUP, "steps": steps,
                      "representation": "u32 runtime size, u64 result and invocation count; Zorn calls are checked"},
            "name": name, "size": size, "validate": VALIDATE, "warmup": WARMUP, "steps": steps,
            "commands": {side: [*command, *args] for side, command in commands.items()}}


def sample(ctx, prep, side):
    out = ctx.run_json(prep["commands"][side], f"{side} sample")
    return {"ns_per_unit": out["ns_per_step"][0], "result": out["result"], "result_final": out["result_final"]}


def check(prep, side, sample):
    for field, steps in (("result", prep["validate"]),
                         ("result_final", prep["validate"] + prep["warmup"] + prep["steps"])):
        expected = oracle(prep["name"], prep["size"], steps)
        if sample[field] != expected:
            raise ValueError(f"{prep['name']}: {side} {field} {sample[field]} != oracle {expected}")
