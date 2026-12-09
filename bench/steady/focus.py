#!/usr/bin/env python3
"""Measure one checked Zorn case against hand-written C; optionally compare a saved run.

A case is a trusted file bench/steady/cases/<name>.py; see bench/steady/cases/README.md.
Prints exactly one JSON object. Exit 0 on success, 1 on a setup, oracle or baseline error,
3 when the machine is not prepared, 124 when the deadline expired.
"""
import argparse
import ast
from concurrent.futures import ThreadPoolExecutor
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import re
import signal
from statistics import median
import subprocess
import sys
import tempfile
import time

BENCH = Path(__file__).resolve().parents[1]
REPO = BENCH.parent
CASES = BENCH / "steady" / "cases"
sys.path.insert(0, str(BENCH))
from steady import steady

if __name__ == "__main__":
    sys.modules.setdefault("steady.focus", sys.modules[__name__])  # Cases share these classes.

FORMAT = "zorn.focus/v2"
PAIRS = 6
SELECTOR = re.compile(r"[a-z0-9][a-z0-9-]*")


class Timeout(Exception):
    """The deadline expired; no speed result may be reported."""


class NotPrepared(Exception):
    """One-time preparation (image, toolchain, release build) is missing."""


def case_files():
    """Selectors are case files; helpers (_*.py) and tests (test_*.py) are not."""
    return sorted(p for p in CASES.glob("*.py")
                  if SELECTOR.fullmatch(p.stem) and not p.stem.startswith("test_"))


def list_cases():
    """Selectors and the first docstring line, read without importing or compiling the case."""
    rows = []
    for path in case_files():
        doc = ast.get_docstring(ast.parse(path.read_bytes(), str(path))) or ""
        rows.append({"case": path.stem, "description": doc.strip().split("\n")[0]})
    return rows


def load_case(name):
    path = CASES / f"{name}.py"
    if not SELECTOR.fullmatch(name) or path not in case_files():
        raise ValueError(f"unknown case {name!r}; list them with: bench/docker/run.sh focus -- --list")
    spec = importlib.util.spec_from_file_location(f"zorn_focus_case_{name.replace('-', '_')}", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    missing = [f for f in ("prepare", "sample", "check") if not callable(getattr(module, f, None))]
    if missing:
        raise ValueError(f"case {name} lacks {', '.join(missing)}")
    return module


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


class Context:
    """What a case may use: a private build directory, the C compiler, bounded commands."""

    def __init__(self, name, out, deadline, cpu=None, cc=None):
        self.name, self.out, self.deadline, self.cpu = name, Path(out), deadline, cpu
        self.cc = cc or os.environ.get("CC", "").split() or ["cc"]  # Same command as zorn build.
        self.io_dir = Path(os.environ["BENCH_IO_DIR"]) if os.environ.get("BENCH_IO_DIR") else None
        self.cells, self.sources = [], {}

    def remaining(self, what):
        left = self.deadline - time.monotonic()
        if left <= 0:
            raise Timeout(f"deadline expired before {what}")
        return None if math.isinf(left) else left

    def run(self, argv, what=None):
        """Run a command to completion within the deadline; return stdout. On expiry or error the
        whole process group is killed, so no helper outlives the measurement."""
        argv = [str(a) for a in argv]
        what = what or argv[0]
        proc = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                start_new_session=True)
        try:
            out, err = proc.communicate(timeout=self.remaining(what))
        except subprocess.TimeoutExpired:
            raise Timeout(f"deadline expired during {what}") from None
        finally:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            proc.wait()
        if proc.returncode:
            raise steady.BenchError(f"{what} failed (exit {proc.returncode}): {' '.join(argv)}\n"
                                    f"{out[-2000:]}{err[-4000:]}")
        return out

    def run_all(self, jobs):
        """Run independent (argv, what) commands in parallel; return their outputs in order."""
        with ThreadPoolExecutor(max(1, len(jobs))) as pool:
            return list(pool.map(lambda job: self.run(*job), jobs))

    def run_json(self, argv, what=None):
        """Run a command whose last stdout line is one JSON object without an "error" key."""
        text = self.run(argv, what)
        try:
            result = json.loads(text.strip().splitlines()[-1])
        except (ValueError, IndexError):
            raise steady.BenchError(f"{what or argv[0]} printed no JSON: {text[-500:]!r}") from None
        if not isinstance(result, dict) or "error" in result:
            raise steady.BenchError(f"{what or argv[0]} failed: {result}")
        return result

    def fingerprint(self, *paths):
        """Record the SHA-256 of fixture, source and driver files in setup.sources."""
        for path in paths:
            path = Path(path).resolve()
            key = str(path.relative_to(REPO)) if path.is_relative_to(REPO) else str(path)
            self.sources[key] = sha256(path)

    def zorn_build_command(self, source, bundle):
        return [steady.find_zorn(None), "--json", "build", source, "-o", bundle]

    def build_cell(self, source, bundle=None):
        """Build a production checked -O2 Zorn bundle; return (bundle dir, manifest, cell .so)."""
        source = Path(source)
        bundle = Path(bundle or self.out / f"{source.stem}.zornbundle")
        self.run(self.zorn_build_command(source, bundle), f"zorn build {source.name}")
        return self.cell(source, bundle)

    def cell(self, source, bundle):
        """Record a bundle built by zorn_build_command (for example in run_all)."""
        manifest = json.loads((Path(bundle) / "manifest.json").read_bytes())
        self.fingerprint(source)
        self.cells.append({"source": str(Path(source).resolve().relative_to(REPO)),
                           "bundle_hash": manifest["bundle_hash"], "build": manifest["build"]})
        return Path(bundle), manifest, Path(bundle) / manifest["binary"]


def toolchain(ctx):
    version = ctx.run([*ctx.cc, "--version"], "C compiler version").splitlines()
    return {"cc": ctx.cc, "cc_version": version[0] if version else None,
            "image": os.environ.get("BENCH_IMAGE"), "image_id": os.environ.get("BENCH_IMAGE_ID")}


def check_prepared(prep):
    for key, kind in (("unit", str), ("phase", str), ("units", int), ("setup", dict)):
        if not isinstance(prep.get(key), kind) or (kind is int and prep[key] <= 0):
            raise ValueError(f"case prepare() must return {key!r} as {kind.__name__}")


def check_sample(name, side, sample):
    ns = sample.get("ns_per_unit") if isinstance(sample, dict) else None
    if type(ns) not in (int, float) or not math.isfinite(ns) or ns <= 0:
        raise ValueError(f"{name}: {side} sample lacks a positive finite ns_per_unit")
    if "result" not in sample:
        raise ValueError(f"{name}: {side} sample lacks its result checksum")


def collect(case, ctx, prep):
    """Six alternating pinned [Zorn, C] pairs. Every sample passes the case's independent oracle;
    results and end states must agree between sides and rounds."""
    pairs, seen = [], {}
    for i in range(PAIRS):
        samples = {}
        for side in (("c", "zorn") if i % 2 else ("zorn", "c")):
            ctx.remaining(f"{side} sample {i + 1}")
            sample = case.sample(ctx, prep, side)
            check_sample(ctx.name, side, sample)
            case.check(prep, side, sample)  # Raises on any oracle failure.
            samples[side] = sample
        for key in ("result", "result_final"):
            values = {json.dumps(samples[s].get(key), sort_keys=True) for s in ("zorn", "c")}
            values.add(seen.setdefault(key, next(iter(values))))
            if len(values) != 1:
                raise ValueError(f"{ctx.name}: {key} differs between Zorn, C or rounds: {sorted(values)}")
        pairs.append([samples["zorn"]["ns_per_unit"], samples["c"]["ns_per_unit"]])
    return pairs, samples["c"]["result"], samples["c"].get("result_final")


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


def comparison_setup(setup):
    """Generated C identifies the artifact measured, not the workload to reproduce."""
    if not isinstance(setup, dict) or "cells" not in setup:
        return setup
    return {**setup, "cells": [{k: v for k, v in cell.items() if k != "bundle_hash"}
                               for cell in setup["cells"]]}


def compare(base, current):
    if not isinstance(base, dict) or base.get("format") != current["format"]:
        raise ValueError(f"baseline format {base.get('format') if isinstance(base, dict) else None!r} "
                         f"is not {current['format']}; remeasure the baseline")
    if (any(base.get(k) != current.get(k) for k in ("case", "unit", "units", "phase", "result", "result_final"))
            or comparison_setup(base.get("setup")) != comparison_setup(current["setup"])):
        raise ValueError("baseline has different workload, measurement setup or checksums")
    old = summarize(base.get("pairs_ns_per_unit"))
    new = current["summary"]
    checked = new["checked_ns"] / old["checked_ns"]
    control = new["c_ns"] / old["c_ns"]
    ratio = new["ratio_vs_c"] / old["ratio_vs_c"]
    advance = (checked <= .90 and ratio <= .90 and .95 <= control <= 1.05 and
               new["ratio_range"][1] < old["ratio_range"][0])
    return {"decision": "advance" if advance else "hold", "checked_vs_base": checked,
            "c_vs_base": control, "paired_ratio_vs_base": ratio,
            "baseline_bundle_hashes": [cell["bundle_hash"] for cell in base["setup"].get("cells", [])]}


def epoch(name):
    value = os.environ.get(name)
    return float(value) if value else None


def phases(start_epoch, built, timed_end):
    """Wall-clock phases since the wrapper started (when it passed its start time)."""
    t0, b0, b1 = epoch("BENCH_FOCUS_T0"), epoch("BENCH_FOCUS_T_BUILD0"), epoch("BENCH_FOCUS_T_BUILD1")
    row = {"case_build_s": built - start_epoch, "timed_s": timed_end - built}
    if t0 and b0 and b1:
        row.update(container_start_s=b0 - t0, compiler_build_s=b1 - b0, runner_start_s=start_epoch - b1)
    return {k: round(v, 3) for k, v in row.items()}


def measure(name, deadline):
    start, start_epoch = time.monotonic(), time.time()
    case = load_case(name)
    cpu = steady.pick_cpu()
    with tempfile.TemporaryDirectory(prefix="zorn-focus-") as temp:
        ctx = Context(name, temp, deadline, cpu)
        tools = toolchain(ctx)
        prep = case.prepare(ctx)
        check_prepared(prep)
        built = time.time()
        os.sched_setaffinity(0, {cpu})  # Timed children inherit the single CPU.
        pairs, result, final = collect(case, ctx, prep)
        timed_end = time.time()
    # The case file and every helper it loaded from the case directory.
    ctx.fingerprint(CASES / f"{name}.py", *{Path(m.__file__).resolve() for m in list(sys.modules.values())
                      if getattr(m, "__file__", None) and Path(m.__file__).resolve().parent == CASES})
    setup = {**prep["setup"], "case": name, "toolchain": tools, "conditions": steady.guard_conditions(cpu),
             "pairs": PAIRS, "sources": dict(sorted(ctx.sources.items())), "cells": ctx.cells}
    record = {"format": FORMAT, "case": name, "unit": prep["unit"], "units": prep["units"],
              "phase": prep["phase"], "setup": setup,
              "bundle_hash": ctx.cells[0]["bundle_hash"] if len(ctx.cells) == 1 else None,
              "result": result, "result_final": final, "pairs_ns_per_unit": pairs,
              "summary": summarize(pairs),
              "timed_kernel_s": round(sum(sum(p) for p in pairs) * prep["units"] / 1e9, 6),
              "phases_s": phases(start_epoch, built, timed_end),
              "elapsed_s": round(time.monotonic() - start, 3)}
    if prep["unit"] == "step":
        record["pairs_ns_per_step"] = pairs  # Field of the first focus format.
    return record


def prepare_once(name):
    """Untimed one-time preparation of a case (release builds, large fixtures), if it has one."""
    case = load_case(name)
    hook = getattr(case, "prepare_once", None)
    if hook:
        with tempfile.TemporaryDirectory(prefix="zorn-focus-") as temp:
            hook(Context(name, temp, math.inf))
    return {"case": name, "prepared": hook is not None}


def deadline_from_env():
    """BENCH_FOCUS_DEADLINE is an absolute Unix time set by bench/docker/run.sh."""
    at = epoch("BENCH_FOCUS_DEADLINE")
    return math.inf if at is None else time.monotonic() + (at - time.time())


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("case", nargs="?", help="case selector (see --list)")
    parser.add_argument("--baseline", type=Path, help="previous focus JSON from the same setup")
    parser.add_argument("--list", action="store_true", help="list the case selectors and exit")
    parser.add_argument("--prepare", action="store_true", help="run the case's untimed preparation")
    args = parser.parse_args()
    if args.list:
        if args.case or args.baseline or args.prepare:
            parser.error("--list takes no other arguments")
        print(json.dumps({"cases": list_cases()}))
        return
    if args.prepare:
        if args.baseline:
            parser.error("--prepare takes no --baseline")
        started = time.monotonic()
        rows = [prepare_once(args.case)] if args.case else []
        t0, b0, b1 = (epoch(f"BENCH_FOCUS_T{k}") for k in ("0", "_BUILD0", "_BUILD1"))
        cold = {"image_and_container_s": round(b0 - t0, 3), "compiler_build_s": round(b1 - b0, 3)} if t0 else {}
        print(json.dumps({"prepared": True, "cases": rows, "preparation_s": cold,
                          "case_preparation_s": round(time.monotonic() - started, 3)}))
        return
    if not args.case:
        parser.error("a case selector is required")
    base = json.loads(args.baseline.read_bytes()) if args.baseline else None
    if args.baseline and (not isinstance(base, dict) or base.get("format") != FORMAT):
        raise ValueError(f"baseline is not a {FORMAT} record; remeasure the baseline")  # Before any build.
    result = measure(args.case, deadline_from_env())
    if args.baseline:
        result["comparison"] = compare(base, result)
    print(json.dumps(result))


if __name__ == "__main__":
    try:
        main()
    except Timeout as error:
        print(json.dumps({"error": str(error), "kind": "timeout"}))
        sys.exit(124)
    except NotPrepared as error:
        print(json.dumps({"error": str(error), "kind": "not_prepared",
                          "prepare": "bench/docker/run.sh focus --prepare -- CASE"}))
        sys.exit(3)
    except Exception as error:  # Also a defect in a case: one JSON diagnostic, never a result.
        print(json.dumps({"error": str(error).split("\n")[0], "kind": "error", "details": str(error)}))
        sys.exit(1)
