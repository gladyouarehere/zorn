#!/usr/bin/env python3
"""Measure cold versus warm patch verification on the scaling workload (DESIGN.md §5.6, A90).

Generates the deterministic multi-module project of bench/compiler_scaling.py, builds the
`reuse_bench` example of zorn-check and runs alternating cold/warm pairs of the one-constant edit
of `m0::work_0`, each from the same verified base, on one pinned CPU. Prints a JSON report.

    python3 tests/projects/incremental-proof/measure.py --cpu 5 --pairs 30 --size 50000
"""

import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "bench"))
import compiler_scaling  # noqa: E402


def summary(values):
    ordered = sorted(values)
    rank = max(1, -(-95 * len(ordered) // 100))
    return {"median": statistics.median(ordered), "p95": ordered[rank - 1], "max": ordered[-1], "n": len(ordered)}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--pairs", type=int, default=30)
    parser.add_argument("--size", type=int, choices=compiler_scaling.SIZES, default=50000)
    parser.add_argument("--binary", type=Path, help="a prebuilt reuse_bench example (default: build it)")
    args = parser.parse_args(argv)
    binary = args.binary
    if binary is None:
        cargo = os.environ.get("CARGO", "cargo")
        subprocess.run([cargo, "build", "--release", "--locked", "-p", "zorn-check", "--example", "reuse_bench"],
                       cwd=ROOT / "compiler", check=True, stdout=sys.stderr)
        binary = ROOT / "compiler/target/release/examples/reuse_bench"
    with tempfile.TemporaryDirectory(prefix="incremental-proof-") as scratch:
        counts, extra = compiler_scaling.project_shape(args.size)
        base = compiler_scaling.write_zorn(Path(scratch) / "base", counts, extra)
        edited = compiler_scaling.write_zorn(Path(scratch) / "edited", counts, extra, edited=True)
        output = subprocess.run(["taskset", "-c", str(args.cpu), binary, base["config"], edited["config"], str(args.pairs)],
                                check=True, capture_output=True, text=True).stdout
    records = [json.loads(line) for line in output.splitlines()]
    meta = records.pop()
    by_mode = {mode: [r for r in records if r["mode"] == mode] for mode in ("cold", "warm")}
    report = {"loc": args.size, "cpu": args.cpu, "pairs": args.pairs, "source_sha256": base["source_sha256"],
              "load_average": os.getloadavg(), **meta}
    for mode, samples in by_mode.items():
        phases = {}
        for sample in samples:
            for name, ms in sample["reuse"]["phases_ms"].items():
                phases.setdefault(name, []).append(ms)
        report[mode] = {
            "verify_ms": summary([s["elapsed_ns"] / 1e6 for s in samples]),
            "peak_rss_kib": max(s["peak_rss_kib"] for s in samples),
            "phases_ms_median": {name: statistics.median(v) for name, v in sorted(phases.items())},
            "check": samples[0]["reuse"]["check"],
            "finalize": samples[0]["reuse"]["finalize"],
        }
    warm, cold = report["warm"], report["cold"]
    report["warm_to_cold_median"] = warm["verify_ms"]["median"] / cold["verify_ms"]["median"]
    units = warm["check"]["units"]
    report["bodies_rechecked_fraction"] = warm["check"]["units_checked"] / units if units else None
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
