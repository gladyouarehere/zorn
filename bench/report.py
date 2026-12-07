"""Merges the benchmark parts into one JSON document, validates it, and prints it or a table.

    python3 -I bench/report.py --format table|json --mode quick|full --elapsed-s N --root DIR \
        steady.json latency.json

Validation checks that every expected row exists with every field and unit, and that every
workload reached its reference result. It never looks at timings against budgets: a budget is a
target that is reported, not a gate. Exit status 1 on a validation error.
"""

import argparse
import json
import math
import os
import platform
import subprocess
import sys

WORKLOADS = ["arith", "particles", "calls", "arrays", "matrix"]
VARIANTS = ["checked", "no_overflow", "no_bounds", "no_backedge_safepoint", "no_entry_check", "unchecked", "c_reference"]
SHARES = ["overflow", "bounds", "backedge_safepoint", "entry_check", "unattributed"]
PAUSE_CASES = ["code_only_full_p0", "code_only_none_p0", "code_only_full_p1", "migrating_p0", "migrating_p1"]
PHASES = ["verify", "generate", "compile", "submit_to_commit", "total"]
META = ("mode", "elapsed_s", "machine", "cli_build_profile")


class Invalid(Exception):
    pass


def need(obj, key, where, kind=None):
    if not isinstance(obj, dict) or key not in obj:
        raise Invalid("%s: missing %s" % (where, key))
    v = obj[key]
    if kind == "num" and (isinstance(v, bool) or not isinstance(v, (int, float))
                          or isinstance(v, float) and not math.isfinite(v)):
        raise Invalid("%s.%s is not a finite number: %r" % (where, key, v))
    if kind == "stat":
        need(v, "median", "%s.%s" % (where, key), "num")
        need(v, "p95", "%s.%s" % (where, key), "num")
    return v


def states_for(mode):
    return ["1KiB", "1MiB"] if mode == "quick" else ["1KiB", "1MiB", "100MiB"]


def check_budget(row, key, where, target, measured, *, exact=False):
    if target is not None:
        if need(row, key, where, "num") != target:
            raise Invalid("%s.%s must be %s" % (where, key, target))
        verdict = need(row, "within_budget", where)
        if not isinstance(verdict, bool):
            raise Invalid("%s.within_budget must be a boolean" % where)
        # A rounded value right on the boundary does not identify which side the raw sample was on.
        if (exact or measured != target) and verdict != (measured <= target):
            raise Invalid("%s.within_budget contradicts the measurement" % where)
    elif row.get(key) is not None or row.get("within_budget") is not None:
        raise Invalid("%s: an unscored row cannot set %s or within_budget" % (where, key))


def validate(doc, mode):
    if need(doc, "cli_build_profile", "document") not in ("debug", "release", "unknown"):
        raise Invalid("document.cli_build_profile must be debug, release or unknown")
    rows = need(doc, "steady_state", "document")
    compilers = sorted({r.get("compiler") for r in rows})
    if not compilers:
        raise Invalid("steady_state: no rows")
    for cc in compilers:
        for w in WORKLOADS:
            match = [r for r in rows if r.get("workload") == w and r.get("compiler") == cc]
            if len(match) != 1:
                raise Invalid("steady_state: %d rows for %s/%s" % (len(match), w, cc))
            r = match[0]
            where = "steady_state[%s/%s]" % (w, cc)
            if need(r, "result_matches_reference", where) is not True:
                raise Invalid("%s: result %r does not match the C reference" % (where, r.get("result")))
            need(r, "result", where)
            for k in ("steps_per_sample", "samples", "ratio_vs_c"):
                need(r, k, where, "num")
            ns = need(r, "ns_per_step", where)
            for v in VARIANTS:
                need(ns, v, where + ".ns_per_step", "num")
            share = need(r, "overhead_share", where)
            for s in SHARES:
                need(share, s, where + ".overhead_share", "num")
            check_budget(r, "budget_ratio", where, 1.5, r["ratio_vs_c"])
    guard = need(doc, "guard", "document")
    if sorted(g.get("compiler") for g in guard) != compilers:
        raise Invalid("guard: expected one row per compiler %s" % compilers)
    for g in guard:
        where = "guard[%s]" % g["compiler"]
        for k in ("ns_per_call", "wall_ns_per_call"):
            stats = need(g, k, where, "stat")
            for bound in ("min", "max"):
                need(stats, bound, where + "." + k, "num")
        for key in ("abi_version", "calls_per_sample", "samples"):
            need(g, key, where, "num")
        if need(g, "budget_basis", where) != "thread_cpu":
            raise Invalid("%s: expected thread_cpu budget_basis" % where)
        reference = need(g, "reference", where)
        if not isinstance(reference, bool) or (reference and mode == "quick"):
            raise Invalid("%s: invalid reference condition" % where)
        check_budget(g, "budget_ns", where, 50 if reference else None, g["ns_per_call"]["median"], exact=True)
    states = states_for(mode)
    clone = need(doc, "snapshot_clone", "document")
    for s in states:
        match = [c for c in clone if c.get("state") == s]
        if len(match) != 1:
            raise Invalid("snapshot_clone: %d rows for %s" % (len(match), s))
        for k in ("state_bytes_nominal", "elements", "runs", "clone_ns_median", "clone_ns_p95", "clone_bytes"):
            need(match[0], k, "snapshot_clone[%s]" % s, "num")
    lat = need(doc, "patch_latency", "document")
    for kind in ("code_only", "migrating"):
        for s in states:
            match = [r for r in lat if r.get("kind") == kind and r.get("state") == s]
            if len(match) != 1:
                raise Invalid("patch_latency: %d rows for %s/%s" % (len(match), kind, s))
            where = "patch_latency[%s/%s]" % (kind, s)
            need(match[0], "runs", where, "num")
            need(match[0], "cli_patch_ms_median", where, "num")
            phases = need(match[0], "phases_ms", where)
            for p in PHASES:
                need(phases, p, where + ".phases_ms", "stat")
            scored = kind == "code_only" and s in ("1KiB", "1MiB")
            check_budget(match[0], "budget_submit_to_commit_ms", where, 5 if scored else None, phases["submit_to_commit"]["median"])
    pause = need(doc, "pause", "document")
    for case in PAUSE_CASES:
        for s in states:
            match = [r for r in pause if r.get("case") == case and r.get("state") == s]
            if len(match) != 1:
                raise Invalid("pause: %d rows for %s/%s" % (len(match), case, s))
            where = "pause[%s/%s]" % (case, s)
            for k in ("tick_ms", "repeats", "max_gap_ms", "median_max_gap_ms", "pause_ms"):
                need(match[0], k, where, "num")
            check_budget(match[0], "budget_ms", where, 16 if s in ("1KiB", "1MiB") else None, match[0]["pause_ms"])
    ev = need(doc, "eval", "document")
    for k in ("cli_roundtrip_ms", "host_roundtrip_ms"):
        need(ev, k, "eval", "stat")
    cp = need(doc, "checkpoint", "document")
    for s in states:
        match = [r for r in cp if r.get("state") == s]
        if len(match) != 1:
            raise Invalid("checkpoint: %d rows for %s" % (len(match), s))
        where = "checkpoint[%s]" % s
        need(match[0], "bytes", where, "num")
        for k in ("write_ms", "restore_ms", "fresh_start_ms"):
            need(match[0], k, where, "stat")


def first_line(cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=10).stdout
        return out.splitlines()[0].strip() if out else None
    except (OSError, subprocess.SubprocessError):
        return None


def machine(root):
    cpu = None
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    cpu = line.split(":", 1)[1].strip()
                    break
    except OSError:
        pass
    return {
        "cpu": cpu or platform.processor() or None,
        "cores": os.cpu_count(),
        "os": "%s %s" % (platform.system(), platform.release()),
        "arch": platform.machine(),
        "gcc": first_line(["gcc", "--version"]),
        "clang": first_line(["clang", "--version"]),
        "rustc": first_line(["rustc", "--version"]),
        "commit": first_line(["git", "-C", root, "rev-parse", "--short=12", "HEAD"]),
    }


def ok(flag):
    return "-" if flag is None else ("ok" if flag else "OVER")


def table(doc):
    out = []
    m = doc["machine"]
    out.append("agentlang benchmarks (%s mode, CLI %s, %s s) on %s, %s cores; %s; %s" % (
        doc["mode"], doc["cli_build_profile"], doc["elapsed_s"], m["cpu"], m["cores"], m["gcc"], m["clang"]))
    out.append("")
    out.append("Steady state: ns per step (median); share of the overhead over C per check")
    out.append("%-10s %-14s %12s %12s %7s %8s %8s %8s %8s  %s" % (
        "workload", "compiler", "checked", "C -O2", "ratio", "ovf", "bounds", "backedge", "entry", "<=1.5x"))
    for r in doc["steady_state"]:
        ns, sh = r["ns_per_step"], r["overhead_share"]
        out.append("%-10s %-14s %12.0f %12.0f %7.2f %7.0f%% %7.0f%% %7.0f%% %7.0f%%  %s" % (
            r["workload"], r["compiler"][:14], ns["checked"], ns["c_reference"], r["ratio_vs_c"],
            100 * sh["overflow"], 100 * sh["bounds"], 100 * sh["backedge_safepoint"], 100 * sh["entry_check"],
            ok(r["within_budget"])))
    out.append("")
    for g in doc["guard"]:
        times = ["%s %.3f / %.3f [%.3f–%.3f]" % (label, s["median"], s["p95"], s["min"], s["max"])
                 for label, s in (("CPU", g["ns_per_call"]), ("wall", g["wall_ns_per_call"]))]
        verdict = ("≤ %d ns: %s" % (g["budget_ns"], ok(g["within_budget"]))
                   if g["reference"] else "not a reference measurement")
        out.append("Guard (%s), ns/call median / p95 [min–max]: %s; %s; %s" %
                   (g["compiler"], *times, verdict))
    out.append("")
    out.append("Patch latency in ms (median / p95)")
    out.append("%-10s %-7s %15s %15s %15s %17s %15s  %s" % (
        "kind", "state", "verify", "generate", "cc", "submit-to-commit", "total", "<=5ms"))
    for r in doc["patch_latency"]:
        p = r["phases_ms"]
        cell = lambda k: "%7.2f/%7.2f" % (p[k]["median"], p[k]["p95"])
        out.append("%-10s %-7s %15s %15s %15s %17s %15s  %s" % (
            r["kind"], r["state"], cell("verify"), cell("generate"), cell("compile"), cell("submit_to_commit"),
            cell("total"), ok(r.get("within_budget"))))
    out.append("")
    out.append("Pause across a patch (longest tick gap; pause = gap - tick period)")
    out.append("%-20s %-7s %8s %12s %10s  %s" % ("case", "state", "tick ms", "max gap ms", "pause ms", "<=tick"))
    for r in doc["pause"]:
        out.append("%-20s %-7s %8d %12.2f %10.2f  %s" % (
            r["case"], r["state"], r["tick_ms"], r["max_gap_ms"], r["pause_ms"], ok(r.get("within_budget"))))
    out.append("")
    out.append("Snapshot clone, checkpoint write / restore (ms, median)")
    out.append("%-7s %12s %14s %12s %14s %12s %12s" % (
        "state", "clone ms", "clone bytes", "ckpt write", "ckpt bytes", "restore", "fresh start"))
    cp = {r["state"]: r for r in doc["checkpoint"]}
    for c in doc["snapshot_clone"]:
        k = cp.get(c["state"], {})
        out.append("%-7s %12.3f %14d %12.2f %14d %12.2f %12.2f" % (
            c["state"], c["clone_ns_median"] / 1e6, c["clone_bytes"], k["write_ms"]["median"], k["bytes"],
            k["restore_ms"]["median"], k["fresh_start_ms"]["median"]))
    out.append("")
    ev = doc["eval"]
    cli, host = ev["cli_roundtrip_ms"], ev["host_roundtrip_ms"]
    out.append("eval round trip: CLI %.1f ms median (p95 %.1f); host only %.2f ms median (p95 %.2f)" % (
        cli["median"], cli["p95"], host["median"], host["p95"]))
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--format", choices=["table", "json"], default="table")
    ap.add_argument("--mode", choices=["quick", "full"], required=True)
    ap.add_argument("--cli-build-profile", choices=["debug", "release", "unknown"], default="unknown")
    ap.add_argument("--elapsed-s", type=int, default=0)
    ap.add_argument("--root", default=".")
    ap.add_argument("parts", nargs="+")
    args = ap.parse_args()
    doc = {"mode": args.mode, "elapsed_s": args.elapsed_s, "machine": machine(args.root),
           "cli_build_profile": args.cli_build_profile}
    seen = set()
    for path in args.parts:
        try:
            with open(path) as f:
                part = json.load(f)
        except (OSError, ValueError) as e:
            print("bench: cannot read %s: %s" % (path, e), file=sys.stderr)
            return 1
        for k, v in part.items():
            # A document printed by `--format json` can be rendered again: its own run
            # description wins over this invocation's.
            if k in META and k not in seen:
                doc[k] = v
                seen.add(k)
            elif k in doc:
                print("bench: duplicate section %s in %s" % (k, path), file=sys.stderr)
                return 1
            doc[k] = v
    try:
        if doc["mode"] != args.mode:
            raise Invalid("document mode %r differs from --mode %s" % (doc["mode"], args.mode))
        validate(doc, args.mode)
    except Invalid as e:
        print("bench: invalid results: %s" % e, file=sys.stderr)
        return 1
    if args.format == "json":
        json.dump(doc, sys.stdout, indent=1, sort_keys=True)
        sys.stdout.write("\n")
    else:
        print(table(doc))
    return 0


if __name__ == "__main__":
    sys.exit(main())
