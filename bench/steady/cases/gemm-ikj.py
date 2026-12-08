"""Checked Zorn 64x64 row-major i,k,j f64 GEMM (strict FP) against bench/cross-language/numeric/native.c (ns per product)."""
# Reproducer for the historical C-vectorization gap of the numeric suite, not a claim about all
# matrix programs. It reuses that suite unchanged: workload.zorn behind agent_host.c (only the
# guarded activation is timed) against native.c behind native_host.c (only numeric_kernel is
# timed), the same binary fixture, and bench.py's exact integer dot-product oracle over every
# output element. Each process starts from a zeroed accumulator C (memset in agent_host.c,
# calloc in native_host.c) and runs exactly one GEMM, so both sides reset it equally. One sample
# sums the in-process kernel times of RUNS fresh processes; process start, input, output and
# the oracle stay outside the clock.
import ast
import array
import hashlib
import math
import sys
from pathlib import Path

from steady import steady

REPO = Path(steady.REPO)
NUMERIC = REPO / "bench" / "cross-language" / "numeric"
N = 64
MODE_GEMM = 0           # numeric_kernel mode and agent_host MODE argument
RUNS = 48               # single-GEMM processes per sample: >= ~5 ms of kernel time per side
PRODUCTS = N * N * N    # multiply-adds of one GEMM


def load_numeric(path=NUMERIC / "bench.py"):
    """Fixture, flags and oracle of the numeric suite, taken from bench.py without executing its
    module body (which imports the whole cross-language runner)."""
    tree = ast.parse(path.read_bytes(), str(path))
    wanted = {"CFLAGS", "input_data", "gemm_expected", "verify"}
    body = [node for node in tree.body
            if (isinstance(node, ast.FunctionDef) and node.name in wanted) or
            (isinstance(node, ast.Assign) and any(getattr(t, "id", None) in wanted for t in node.targets))]
    found = {getattr(n, "name", None) or n.targets[0].id for n in body}
    if found != wanted:
        raise ValueError(f"{path} no longer defines {sorted(wanted - found)}")
    names = {"array": array.array, "hashlib": hashlib, "math": math, "sys": sys}
    exec(compile(ast.Module(body=body, type_ignores=[]), str(path), "exec"), names)  # noqa: S102
    return names


NUM = load_numeric()


def digest(payload):
    return "sha256:" + hashlib.sha256(payload).hexdigest()


def prepare(ctx):
    if sys.byteorder != "little":
        raise ValueError("the numeric fixture and output format are little-endian")
    out, cflags = ctx.out, NUM["CFLAGS"]
    source = NUMERIC / "workload.zorn"
    bundle, host = out / "workload.zornbundle", out / "agent_host"
    launcher, kernel, native = out / "native_host.o", out / "native.o", out / "native"
    host_build = [*ctx.cc, *steady.HOST_FLAGS, "-ffp-contract=off",
                  "-I", REPO / "runtime" / "include", "-I", REPO / "bench" / "ref", NUMERIC / "agent_host.c",
                  *(REPO / "runtime" / "src" / f"{s}.c" for s in steady.HOST_SOURCES),
                  *(REPO / "providers" / s for s in steady.PROVIDER_SOURCES), "-o", host, "-pthread", "-ldl", "-lm"]
    ctx.run_all([(ctx.zorn_build_command(source, bundle), "zorn build workload.zorn"),
                 (host_build, "agent_host build"),
                 ([*ctx.cc, "-std=c17", *cflags, "-c", NUMERIC / "native_host.c", "-o", launcher], "native_host build"),
                 ([*ctx.cc, "-std=c17", *cflags, "-c", NUMERIC / "native.c", "-o", kernel], "C control build")])
    ctx.run([*ctx.cc, launcher, kernel, "-o", native, "-lm"], "C control link")
    _, manifest, cell = ctx.cell(source, bundle)
    if "-ffp-contract=off" not in manifest["build"]["flags"].split():
        raise ValueError("the Zorn bundle permits floating-point contraction")
    fixture = out / "gemm-64.bin"
    fixture.write_bytes(NUM["input_data"]("gemm", N))
    ctx.fingerprint(NUMERIC / "bench.py", NUMERIC / "agent_host.c", NUMERIC / "native.c",
                    NUMERIC / "native_host.c", REPO / "bench" / "harness" / "bench_host.c")
    output = out / "c.bin"
    tail = [MODE_GEMM, N, fixture, output]
    return {"unit": "product", "units": RUNS * PRODUCTS,
            "phase": f"{RUNS} fresh processes x one {N}x{N}x{N} i,k,j GEMM into a zeroed C",
            "setup": {"workload": "gemm-ikj", "n": N, "runs_per_sample": RUNS,
                      "fixture_sha256": hashlib.sha256(fixture.read_bytes()).hexdigest(),
                      "fixture": "A[i,k]=((17i+13k)%31-15)/16, B[k,j]=((19j+7k)%29-14)/16, row-major f64",
                      "algorithm": "i,k,j; c[i*n+j] += a[i*n+k] * b[k*n+j]; no transposition, BLAS or FMA",
                      "timed": {"zorn": "guarded cell activation (agent_host.c)",
                                "c": "numeric_kernel call (native_host.c)"},
                      "build": manifest["build"],
                      "flags": {"c_control": ["-std=c17", *cflags], "agent_host": [*steady.HOST_FLAGS, "-ffp-contract=off"]},
                      "representation": "Zorn: Seq<f64> fields of the cell state, checked indexing and "
                                        "safepoint polls, -fPIC shared cell with -fno-strict-aliasing; "
                                        "C: restrict-qualified double arrays in a static executable"},
            "output": output, "expected": NUM["gemm_expected"](N), "verified": {},
            "commands": {"zorn": [host, cell, *tail], "c": [native, *tail]}}


def sample(ctx, prep, side):
    total, results = 0, set()
    output = prep["output"]
    for run in range(RUNS):
        output.unlink(missing_ok=True)  # A broken run must not reuse the previous output.
        elapsed = ctx.run_json(prep["commands"][side], f"{side} GEMM run {run + 1}").get("elapsed_ns")
        if type(elapsed) is not int or elapsed <= 0:
            raise ValueError(f"{side} GEMM run {run + 1}: invalid elapsed_ns {elapsed!r}")
        payload = output.read_bytes()
        results.add(digest(payload))
        prep["verified"].setdefault(digest(payload), payload)
        total += elapsed
    if len(results) != 1:
        raise ValueError(f"{side}: GEMM output differs between runs of one sample")
    return {"ns_per_unit": total / prep["units"], "result": results.pop()}


def check(prep, side, sample):
    """Every element of C must equal the exact integer dot product (bench.py gemm_expected) within
    1e-12; byte-identical outputs are checked once."""
    verified = prep["verified"]
    payload = verified.get(sample["result"])
    if not isinstance(payload, (bytes, dict)):
        raise ValueError(f"gemm-ikj: {side} result {sample['result']} has no recorded output")
    if isinstance(payload, bytes):
        if digest(payload) != sample["result"]:
            raise ValueError(f"gemm-ikj: {side} output does not match its checksum")
        try:
            verified[sample["result"]] = NUM["verify"]("gemm", N, payload, prep["expected"])
        except ValueError as error:
            raise ValueError(f"gemm-ikj: {side} output fails the dot-product oracle: {error}") from None
