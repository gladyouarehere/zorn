#!/usr/bin/env python3
"""Measure one checked Zorn kernel against hand-written C; optionally compare a saved run."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
from statistics import median
import sys
import tempfile
import time

BENCH = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCH))
from steady import steady

PAIRS, STEPS, WARMUP = 6, 40, 5


def check_pair(name, checked, reference):
    for side, sample in (("Zorn", checked), ("C", reference)):
        if sample["result"] != steady.EXPECTED[name]:
            raise ValueError(f"{name}: {side} checksum {sample['result']} != oracle {steady.EXPECTED[name]}")
    if checked["result_final"] != reference["result_final"]:
        raise ValueError(f"{name}: final Zorn checksum {checked['result_final']} != C {reference['result_final']}")


def summarize(pairs):
    if not isinstance(pairs, list) or len(pairs) != PAIRS or any(
            not isinstance(pair, list) or len(pair) != 2 or
            any(type(n) not in (int, float) or not math.isfinite(n) or n <= 0 for n in pair)
            for pair in pairs):
        raise ValueError(f"expected {PAIRS} positive finite [Zorn, C] timing pairs")
    checked, reference = zip(*pairs)
    ratios = [z / c for z, c in pairs]
    return {"checked_ns": median(checked), "c_ns": median(reference), "ratio_vs_c": median(ratios),
            "ratio_range": [min(ratios), max(ratios)]}


def compare(base, current):
    if not isinstance(base, dict) or any(base.get(k) != current[k] for k in ("format", "setup", "result", "result_final")):
        raise ValueError("baseline has different workload, measurement setup or checksums")
    old = summarize(base.get("pairs_ns_per_step"))
    new = current["summary"]
    checked = new["checked_ns"] / old["checked_ns"]
    control = new["c_ns"] / old["c_ns"]
    ratio = new["ratio_vs_c"] / old["ratio_vs_c"]
    advance = (checked <= .90 and ratio <= .90 and .95 <= control <= 1.05 and
               new["ratio_range"][1] < old["ratio_range"][0])
    return {"decision": "advance" if advance else "hold", "checked_vs_base": checked,
            "c_vs_base": control, "paired_ratio_vs_base": ratio}


def measure(name):
    start = time.monotonic()
    source = BENCH / "programs" / f"{name}.zorn"
    cc = os.environ.get("CC", "").split() or ["cc"]  # Same command as zorn build.
    cpu = steady.pick_cpu()
    with tempfile.TemporaryDirectory(prefix="zorn-focus-") as temp:
        out = Path(temp)
        bundle, host, ref = out / "kernel.zornbundle", out / "bench_host", out / "reference.so"
        steady.run([steady.find_zorn(None), "--json", "build", source, "-o", bundle])
        manifest = json.loads((bundle / "manifest.json").read_bytes())
        steady.run(steady.host_command(cc, host))
        steady.run([*cc, *steady.REF_FLAGS, BENCH / "ref" / f"{name}.c", "-o", ref])
        modes = [("step", bundle / manifest["binary"]), ("ref", ref)]
        setup = {"workload": name, "source_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
                 "c_sha256": hashlib.sha256(ref.read_bytes()).hexdigest(), "build": manifest["build"],
                 "harness_sha256": hashlib.sha256((BENCH / "harness/bench_host.c").read_bytes()).hexdigest(),
                 "conditions": steady.guard_conditions(cpu), "steps": STEPS, "warmup": WARMUP,
                 "validate": steady.VALIDATE_STEPS}
        os.sched_setaffinity(0, {cpu})
        pairs = []
        final = None
        for i in range(PAIRS):
            samples = {}
            for mode, so in (reversed(modes) if i % 2 else modes):
                samples[mode] = json.loads(steady.run([host, mode, so, "--validate", str(steady.VALIDATE_STEPS),
                                                     "--warmup", str(WARMUP), "--steps", str(STEPS), "--samples", "1"]))
            z, c = samples["step"], samples["ref"]
            check_pair(name, z, c)
            if i and final != c["result_final"]:
                raise ValueError(f"{name}: inconsistent final checksum between rounds")
            final = c["result_final"]
            pairs.append([z["ns_per_step"][0], c["ns_per_step"][0]])
    return {"format": "zorn.focus/v1", "setup": setup, "bundle_hash": manifest["bundle_hash"],
            "result": steady.EXPECTED[name], "result_final": final, "pairs_ns_per_step": pairs,
            "summary": summarize(pairs), "elapsed_s": round(time.monotonic() - start, 3)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workload", choices=steady.WORKLOADS)
    parser.add_argument("--baseline", type=Path, help="previous focus JSON from the same setup")
    args = parser.parse_args()
    base = json.loads(args.baseline.read_bytes()) if args.baseline else None
    result = measure(args.workload)
    if args.baseline:
        result["comparison"] = compare(base, result)
    print(json.dumps(result))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, steady.BenchError) as error:
        print(json.dumps({"error": str(error)}))
        sys.exit(1)
