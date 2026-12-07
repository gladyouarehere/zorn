#!/usr/bin/env python3
"""Archive benchmark captures and report regressions between comparable revisions."""

import argparse
from collections import Counter, defaultdict
from datetime import datetime, timezone
from hashlib import sha256
from itertools import combinations
import json
import math
from pathlib import Path
import random
from statistics import median
import sys
import tempfile

CAPTURE = "agentlang.benchmark-capture/v1"
HISTORY = "agentlang.benchmark-history/v1"
MIN_RUNS = 8
ALPHA = 0.05
ALIASES = {"amd64": "x86_64", "arm64": "aarch64"}


def steady(doc):
    for row in doc["steady_state"]:
        if row["result_matches_reference"] is not True:
            raise ValueError(f"{row['workload']} failed its C reference check")
        case = (row["workload"], row["compiler"], row["steps_per_sample"], row["samples"], row["result"])
        for variant, value in row["ns_per_step"].items():
            yield (*case, variant), "ns/step", value
        yield (*case, "checked/C"), "ratio", row["ratio_vs_c"]
    for row in doc["guard"]:
        ns = row["ns_per_call"]
        if not isinstance(ns, dict):
            yield ("guard", row["compiler"], "legacy"), "ns/call", ns
            continue
        case = ("guard", row["compiler"], row["abi_version"], row["calls_per_sample"], row["samples"])
        yield (*case, "thread CPU"), "ns/call", ns["median"]
        if "wall_ns_per_call" in row:
            yield (*case, "wall"), "ns/call", row["wall_ns_per_call"]["median"]
    for row in doc["snapshot_clone"]:
        case = ("snapshot clone", row["state"], row["clone_bytes"], row["runs"])
        yield (*case, "median"), "ns", row["clone_ns_median"]
        yield (*case, "p95"), "ns", row["clone_ns_p95"]


def latency(doc):
    if "owned_state" in doc or "restart" in doc:
        agentlang = doc.get("agentlang", doc)
        for row in agentlang["owned_state"]:
            case = ("owned state", row["state"], row["runs"])
            for part in ("isolated_host", "live_patch", "pause"):
                yield from timing_summaries(row[part], (*case, part))
        for section in ("restart", "hot_reload"):
            for row in doc.get(section, []):
                case = (section, row["language"], row["state"], row["runs"])
                yield from timing_summaries(row, case)
        return
    for row in doc["patch_latency"]:
        case = ("patch", row["kind"], row["state"], row["runs"])
        for phase, stats in row["phases_ms"].items():
            for stat in ("median", "p95"):
                yield (*case, phase, stat), "ms", stats[stat]
        if row["cli_patch_ms_median"] is not None:
            yield (*case, "CLI", "median"), "ms", row["cli_patch_ms_median"]
    for row in doc["pause"]:
        yield ("max tick gap", row["case"], row["state"], row["tick_ms"], row["repeats"]), "ms", row["max_gap_ms"]
    for metric in ("cli_roundtrip_ms", "host_roundtrip_ms"):
        for stat in ("median", "p95"):
            yield ("eval", metric, doc["eval"]["runs"], stat), "ms", doc["eval"][metric][stat]
    for row in doc["checkpoint"]:
        for metric in ("write_ms", "restore_ms", "fresh_start_ms"):
            for stat in ("median", "p95"):
                yield ("checkpoint", row["state"], row["runs"], metric, stat), "ms", row[metric][stat]


def timing_summaries(value, case):
    """Walk timing summaries in the mixed owned-state report."""
    if isinstance(value, list):
        for row in value:
            yield from timing_summaries(row, (*case, row["kind"]))
    elif isinstance(value, dict):
        for metric, stat in value.items():
            if isinstance(stat, dict) and "p50" in stat and metric.endswith(("_ns", "_ms")):
                unit = metric.rsplit("_", 1)[-1]
                for key in ("p50", "p95", "max"):
                    yield (*case, metric, key), unit, stat[key]
            else:
                yield from timing_summaries(stat, (*case, metric))


def linux_application(doc):
    for metric, value in doc["observed"].items():
        unit = ("requests/s" if metric.endswith("_requests_s") else
                "KiB" if metric.endswith("_kib") else "ms")
        yield (metric,), unit, value


def scaling(doc):
    if doc.get("schema") == "agentlang.compiler-scaling/v1":
        for row in doc["cases"]:
            for stage, stats in row["stages"].items():
                case = (row["loc"], row["module_count"], row["source_sha256"], doc["rounds"], doc["warmup"], stage)
                yield (*case, "median"), "ms", stats["median_ms"]
                yield (*case, "p95"), "ms", stats["p95_ms"]
                yield (*case, "peak RSS"), "KiB", stats["peak_rss_kib"]
                yield (*case, "median throughput"), "lines/s", stats["lines_per_second"]
        return
    for workload, row in doc["cases"].items():
        for variant, samples in row["samples_ms"].items():
            # The historical audit compares two embedded binaries; retain their identities.
            case = (workload, row["source_sha256"], variant, doc["binary_sha256"][variant])
            yield case, "ms", median(samples)


def cross_language(doc):
    if "operations" in doc and "sizes_mib" in doc:
        for row in doc["cases"]:
            for implementation, runs in row["implementations"].items():
                case = ("bytes", row["operation"], row["size_bytes"], row["input_sha256"], implementation)
                yield case, "ns/invocation", median([x for run in runs for x in run["ns_per_step"]])
        return
    for workload, result in doc["workloads"].items():
        for point in result.get("points", [result]):
            case = (workload, point["size"], point["expected"])
            for implementation, value in point["median_ns"].items():
                yield (*case, implementation), "ns/invocation", value
            for label, value in point.get("agentlang_c_ratio", {}).items():
                if value is not None:
                    yield (*case, label), "ratio", value


ADAPTERS = {"steady": steady, "latency": latency, "linux-application": linux_application,
            "compiler-scaling": scaling, "cross-language": cross_language}


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(value):
    return sha256(canonical(value).encode()).hexdigest()


def utc(value):
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if parsed.utcoffset() is None:
        raise ValueError("capture time requires a timezone")
    return parsed.astimezone(timezone.utc).isoformat()


def architecture(doc):
    machine = doc.get("machine")
    if isinstance(machine, str):
        return machine
    guards = doc.get("guard", [])
    for info in (doc, machine, doc.get("conditions_before"), doc.get("conditions_after"),
                 *(row.get("conditions") for row in guards)):
        if isinstance(info, dict):
            if info.get("arch"):
                return info["arch"]
            if "system" in info:
                for arch in ("aarch64", "x86_64"):
                    if arch in info["system"]:
                        return arch
    return None


def normalize(suite, doc, revision, run_id, captured_at, environment):
    if not isinstance(doc, dict) or not isinstance(environment, dict):
        raise ValueError("benchmark and environment must be JSON objects")
    if doc.get("error"):
        raise ValueError("benchmark reported an error")
    if doc.get("instrumentation", "none") != "none":
        raise ValueError("instrumented runs are for correctness checks")
    machine = doc.get("machine")
    machine = machine if isinstance(machine, dict) else {}
    reported_revision = (doc.get("git_revision") or doc.get("project_revision")
                         or doc.get("revision") or machine.get("revision") or machine.get("commit"))
    if reported_revision and not revision.startswith(reported_revision):
        raise ValueError(f"capture revision {revision} disagrees with benchmark revision {reported_revision}")
    arch = architecture(doc)
    arch = ALIASES.get(arch, arch)
    env_arch = environment.get("arch")
    env_arch = ALIASES.get(env_arch, env_arch)
    if arch and env_arch and arch != env_arch:
        raise ValueError(f"capture architecture {env_arch} disagrees with benchmark architecture {arch}")
    env = {**environment, "arch": arch or env_arch or "unknown"}
    setup = {key: doc[key] for key in ("mode", "cli_build_profile", "build_method", "rounds",
                                       "warmup", "samples", "versions", "tools", "tool_versions", "flags", "upstream", "dataset",
                                       "java", "scripts", "dynamic", "validation_steps") if key in doc}
    if suite == "cross-language":
        setup["benchmarks"] = doc.get("sha256")
        setup["sweep"] = "sweep" in doc
    if suite == "compiler-scaling":
        setup["benchmarks"] = doc.get("benchmark_source_sha256")
    if suite == "linux-application":
        setup["benchmark"] = machine.get("benchmark_sha256")
    dirty = any(info.get(key) for info in (doc, machine, environment) for key in ("worktree_dirty", "project_worktree_dirty"))
    measurements = []
    for case, unit, value in ADAPTERS[suite](doc):
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise ValueError(f"invalid measurement {case}: {value!r}")
        measurements.append({"case": case, "unit": unit, "value": value})
    if not measurements:
        raise ValueError(f"empty {suite} report")
    if len({canonical([m["case"], m["unit"]]) for m in measurements}) != len(measurements):
        raise ValueError(f"duplicate {suite} measurements")
    return {"schema": CAPTURE, "suite": suite, "revision": revision, "run_id": run_id,
            "captured_at": utc(captured_at), "environment": env, "setup": setup,
            "dirty": dirty, "measurements": measurements}


def ranks(values):
    """Integer twice-midranks preserve ties and make the permutation test exact."""
    counts = Counter(values)
    ranks_by_value = {}
    seen = 0
    for value, count in sorted(counts.items()):
        ranks_by_value[value] = 2 * seen + count + 1
        seen += count
    return [ranks_by_value[x] for x in values]


def mann_whitney(baseline, current, higher_is_worse):
    """One-sided rank-sum permutation p-value, including ties."""
    # Use the smaller group for sampling, inverting the tail when it is the baseline.
    if len(current) > len(baseline):
        return mann_whitney(current, baseline, not higher_is_worse)
    sign = 1 if higher_is_worse else -1
    ranked = ranks([*baseline, *current])
    observed = sign * sum(ranked[len(baseline):])
    count = len(current)
    permutations = math.comb(len(ranked), count)
    if permutations <= 50_000:
        extremes = sum(sign * sum(assignment) >= observed for assignment in combinations(ranked, count))
        return extremes / permutations
    rng = random.Random(0)
    draws = 49_999
    extremes = sum(sign * sum(rng.sample(ranked, count)) >= observed for _ in range(draws))
    return (extremes + 1) / (draws + 1)


def relative_change(baseline, current, higher_is_worse):
    return (current / baseline - 1) * (1 if higher_is_worse else -1)


def bootstrap_interval(baseline, current, higher_is_worse):
    rng = random.Random(1)
    changes = sorted(relative_change(median(rng.choices(baseline, k=len(baseline))),
                                     median(rng.choices(current, k=len(current))), higher_is_worse)
                     for _ in range(4000))
    return [changes[99], changes[3899]]


def adjust_p_values(comparisons):
    """Holm step-down adjustment across every eligible comparison in the report."""
    ordered = sorted((row for row in comparisons if "p" in row), key=lambda row: row["p"])
    previous = 0
    for remaining, row in zip(range(len(ordered), 0, -1), ordered):
        previous = max(previous, min(1.0, row["p"] * remaining))
        row["p_adjusted"] = previous


def compare(captures, current_revision, minimum_effect):
    groups = defaultdict(list)
    for capture in captures:
        env = capture["environment"]
        # Explicit environment metadata attests to capture conditions. Unknown hardware
        # and dirty trees still make useful historical observations.
        comparable = bool(env.get("cohort") and env.get("cpu_model") and env.get("toolchain")
                          and env["arch"] != "unknown" and not capture["dirty"])
        config = digest([env, capture["setup"], capture["dirty"]])
        for m in capture["measurements"]:
            key = (env["arch"], capture["suite"], config, canonical(m["case"]), m["unit"], comparable)
            groups[key].append((capture["captured_at"], capture["revision"], m["value"]))

    comparisons = []
    for (arch, suite, config, case, unit, comparable), observations in sorted(groups.items()):
        eligible = [r for r in observations if current_revision is None or r[1] == current_revision]
        if not eligible:
            continue
        _, head, _ = max(eligible)
        # Compare to the last other revision preceding this capture series.
        head_started = min(date for date, rev, _ in observations if rev == head)
        earlier = [r for r in observations if r[0] < head_started and r[1] != head]
        base = max(earlier)[1] if earlier else None
        current = [value for _, rev, value in observations if rev == head]
        baseline = [value for _, rev, value in earlier if rev == base]
        row = {"arch": arch, "suite": suite, "configuration": config,
               "case": json.loads(case), "unit": unit, "current_revision": head,
               "baseline_revision": base, "current": median(current),
               "baseline": median(baseline) if baseline else None,
               "current_runs": len(current), "baseline_runs": len(baseline)}
        comparisons.append(row)
        if not comparable:
            row["status"] = "unqualified environment"
        elif not baseline:
            row["status"] = "no baseline"
        elif min(len(baseline), len(current)) < MIN_RUNS or min([*baseline, *current]) <= 0:
            row["status"] = "insufficient data"
        else:
            higher_is_worse = unit not in {"requests/s", "lines/s"}
            change = relative_change(row["baseline"], row["current"], higher_is_worse)
            row.update(status="within threshold", worsening=change, p=1.0)
            if change > minimum_effect:
                row["status"] = "inconclusive"
                row["p"] = mann_whitney(baseline, current, higher_is_worse)
                row["worsening_ci95"] = bootstrap_interval(baseline, current, higher_is_worse)
    adjust_p_values(comparisons)
    for row in comparisons:
        if (row.get("p_adjusted", 1.0) <= ALPHA
                and row["worsening_ci95"][0] > minimum_effect):
            row["status"] = "regression"
    return comparisons


def read_captures(paths):
    captures = {}
    for path in paths:
        doc = json.loads(path.read_bytes())
        records = doc["captures"] if doc["schema"] == HISTORY else [doc]
        for record in records:
            if record["schema"] != CAPTURE:
                raise ValueError(f"{path}: unsupported capture schema")
            key = record["suite"], record["run_id"]
            if key in captures and canonical(captures[key]) != canonical(record):
                raise ValueError(f"{path}: conflicting capture {key}")
            captures[key] = record
    if not captures:
        raise ValueError("no benchmark captures")
    return sorted(captures.values(), key=lambda row: (row["captured_at"], row["suite"], row["run_id"]))


def markdown(report):
    rows = report["comparisons"]
    alerts = sum(r["status"] == "regression" for r in rows)
    lines = ["# Benchmark history", "",
             f"{alerts} regression alert(s) across {len(rows)} series.",
             f"Alert threshold {report['minimum_worsening']:.1%}, Holm-adjusted p ≤ {ALPHA}.",
             "", "| Architecture | Suite | Series | Unit | Baseline | Current | Worsening | Status |",
             "|---|---|---|---|---:|---:|---:|---|"]
    for row in sorted(rows, key=lambda row: (row["status"] != "regression", row["suite"],
                                            canonical(row["case"]), row["arch"])):
        label = " / ".join(map(str, row["case"])).replace("|", "&#124;").replace("\n", " ")
        old = "—" if row["baseline"] is None else f"{row['baseline']:.5g} ({row['baseline_runs']})"
        new = f"{row['current']:.5g} ({row['current_runs']})"
        change = f"{row['worsening']:+.1%}" if "worsening" in row else "—"
        lines.append(f"| {row['arch']} | {row['suite']} | {label} | {row['unit']} | {old} | {new} | {change} | {row['status']} |")
    lines.extend(["", "Each value is the median across captures. Parentheses show the capture count.",
                  "The JSON archive includes revisions, environments, configuration IDs and individual observations.", ""])
    return "\n".join(lines)


def write_text(path, content):
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            stream.write(content)
            stream.close()
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


def write_json(path, value):
    write_text(path, json.dumps(value, sort_keys=True, indent=2, allow_nan=False) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    capture = commands.add_parser("capture", help="normalize one completed benchmark run")
    capture.add_argument("suite", choices=ADAPTERS)
    capture.add_argument("input", type=Path)
    capture.add_argument("--revision", required=True)
    capture.add_argument("--run-id", required=True)
    capture.add_argument("--captured-at", help="ISO 8601 timestamp (defaults to UTC now)")
    capture.add_argument("--environment", type=Path, help="JSON with arch, cohort, cpu_model and toolchain")
    capture.add_argument("--output", type=Path, required=True)
    report = commands.add_parser("report", help="merge captures and render the regression dashboard")
    report.add_argument("inputs", nargs="+", type=Path)
    report.add_argument("--revision", help="revision to show (defaults to the most recent in each series)")
    report.add_argument("--minimum-worsening", type=float, default=0.05)
    report.add_argument("--json", type=Path, required=True)
    report.add_argument("--markdown", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "capture":
            raw = args.input.read_bytes()
            doc = json.loads(raw)
            env = json.loads(args.environment.read_bytes()) if args.environment else {}
            capture_time = args.captured_at or datetime.now(timezone.utc).isoformat()
            result = normalize(args.suite, doc, args.revision, args.run_id, capture_time, env)
            write_json(args.output, {**result, "source_sha256": sha256(raw).hexdigest()})
        else:
            if not 0 < args.minimum_worsening < 1:
                raise ValueError("minimum worsening must be between zero and one")
            captures = read_captures(args.inputs)
            comparisons = compare(captures, args.revision, args.minimum_worsening)
            if not comparisons:
                raise ValueError(f"no measurements at revision {args.revision}")
            result = {"schema": HISTORY, "minimum_worsening": args.minimum_worsening,
                      "minimum_runs_per_revision": MIN_RUNS, "alpha": ALPHA,
                      "captures": captures, "comparisons": comparisons}
            write_json(args.json, result)
            write_text(args.markdown, markdown(result))
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"benchmark history: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
