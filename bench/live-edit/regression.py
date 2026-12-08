#!/usr/bin/env python3
"""Run model-free live-edit gates and retain paired native benchmark evidence."""

import argparse
import copy
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import secrets
import subprocess
import sys

import score
import scale_run

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FIXTURES = HERE / "fixtures"
SCHEMA = "zorn.live-edit-regression/v1"
# Each registered game supplies a driver implementing the frozen plan/trace protocol.
GAMES = {"grid": "bench/live-edit/driver.py", "sandbox": "bench/live-edit/driver.py"}
SIZES = ((320, 200), (1920, 1080), (3840, 2160), (7680, 4320))
STAGES = ("host_accepted", "provider_presented", "image_observed")


def load(path):
    return score.decode(Path(path).read_bytes())


def write(path, value):
    path = Path(path)
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(json.dumps(value, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")
    os.replace(temporary, path)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"),
                                     allow_nan=False).encode()).hexdigest()


def smoke():
    reference = load(HERE / "reference-run.json")
    plan_bytes = (FIXTURES / "plan.json").read_bytes()
    trace = load(FIXTURES / "trace.json")
    good = score.score(plan_bytes, trace)
    row = next(row for row in good["rows"] if row["id"] == reference["row"])
    checks = {"reference_schema": reference["schema"] == "zorn.live-edit-regression-reference/v1",
              "reference_plan": good["plan_sha256"] == reference["plan_sha256"],
              "reference_accepted": good["accepted"]}
    for group, expected in reference["groups"].items():
        summary = row["groups"][group]["summary"]
        checks[f"reference_{group}"] = all(summary[key] == value for key, value in expected.items())
    wrong = copy.deepcopy(trace)
    sample = next(sample for sample in wrong["samples"] if sample["id"] == reference["wrong_scope"]["trial"])
    sample["binding"]["scope"] = reference["wrong_scope"]["scope"]
    bad = score.score(plan_bytes, wrong)
    verdict = next(sample for row in bad["rows"] for group in row["groups"].values()
                   for sample in group["samples"] if sample["id"] == reference["wrong_scope"]["trial"])
    checks["wrong_scope_rejected"] = not bad["accepted"] and "wrong_scope" in verdict["reasons"]
    try:
        score.score(plan_bytes, load(FIXTURES / "missing-samples.json"))
    except score.InvalidReport as error:
        checks["missing_samples_rejected"] = "missing" in str(error)
    else:
        checks["missing_samples_rejected"] = False
    commands = [
        [sys.executable, "-B", "-m", "unittest", "test_score", "test_scale_run",
         "test_blind_driver.SceneTests", "test_blind_driver.GraderTests", "test_blind_driver.ScopeTests"],
        [sys.executable, "-B", str(HERE / "frame-pacing-tests.py")],
    ]
    suites = []
    for command in commands:
        result = subprocess.run(command, cwd=HERE, capture_output=True, text=True, check=False)
        suites.append({"command": command[2:], "exit_code": result.returncode,
                       "output": (result.stdout + result.stderr).strip()})
    return {"schema": SCHEMA, "profile": "smoke", "ok": all(checks.values()) and all(
            suite["exit_code"] == 0 for suite in suites), "checks": checks, "suites": suites,
            "reference_score": good}


def live_run(directory):
    directory = Path(directory)
    plan_bytes = (directory / "plan.json").read_bytes()
    plan = score.decode(plan_bytes)
    result = score.score(plan_bytes, load(directory / "trace.json"))
    rows = []
    for row in plan["rows"]:
        settings = {key: value for key, value in row["settings"].items() if key != "binaries"}
        rows.append({**{key: row[key] for key in ("id", "mode", "index", "implementation",
                                                    "workload_sha256", "permissions")}, "settings": settings})
    fingerprint = {"hardware": plan["hardware"], "observer": plan["observer"],
                   "rows": sorted(rows, key=lambda row: row["id"]),
                   "trials": sorted(plan["trials"], key=lambda trial: trial["id"])}
    revisions = sorted({row["revision"] for row in plan["rows"]})
    return {"fingerprint": fingerprint, "revisions": revisions, "score": result}


def live_compare(base, candidate, reasons):
    reasons = list(reasons)
    if base["fingerprint"] != candidate["fingerprint"]:
        reasons.append("live workload, host, seed, model, index condition or controls differ")
    if not base["score"]["accepted"] or not candidate["score"]["accepted"]:
        reasons.append("live integrity or control failed")
    old = {row["id"]: row for row in base["score"]["rows"]}
    new = {row["id"]: row for row in candidate["score"]["rows"]}
    groups = []
    for row_id in sorted(old.keys() | new.keys()):
        before, after = old.get(row_id), new.get(row_id)
        for kind in sorted(set(before["groups"] if before else ()) | set(after["groups"] if after else ())):
            b = before["groups"].get(kind) if before else None
            c = after["groups"].get(kind) if after else None
            groups.append({"row": row_id, "class": kind, "base": b, "candidate": c})
    return {"comparable": not reasons, "reasons": reasons, "groups": groups}


def scale_evidence(doc):
    if doc.get("schema") != scale_run.SCHEMA or digest(doc.get("plan")) != doc.get("plan_sha256"):
        raise ValueError("invalid scaling schema or frozen plan digest")
    plan = doc["plan"]
    if (plan.get("profile") != "million" or plan.get("tiers") != list(scale_run.PROFILES["million"])
            or plan.get("modes") != list(scale_run.MODES) or plan.get("classes") != list(scale_run.CLASSES)
            or plan.get("effect_budget_ns") != scale_run.BUDGET_NS):
        raise ValueError("scaling plan does not contain every required tier, mode and class")
    tiers = {}
    for tier in doc.get("tiers", []):
        name = tier.get("tier")
        if name not in plan["tiers"] or name in tiers:
            raise ValueError("unknown or duplicate scaling tier")
        tiers[name] = tier
    result = []
    for name in plan["tiers"]:
        tier = tiers.get(name)
        routes = {} if tier is None else {route.get("mode"): route for route in tier.get("routes", [])}
        if tier is not None and (len(routes) != len(tier.get("routes", []))
                                 or any(mode not in plan["modes"] for mode in routes)):
            raise ValueError(f"{name}: unknown or duplicate route")
        for mode in plan["modes"]:
            route = routes.get(mode)
            if route is None:
                result.append({"tier": name, "mode": mode, "status": "missing", "reason": "route not recorded",
                               "fingerprint": None, "trials": [], "summary": {}})
                continue
            scale_run.validate_route(route, mode)
            pin = tier.get("fixture_pin")
            fingerprint = {"seed": plan["seed"], "timeout": plan["command_timeout_seconds"],
                           "generator": plan.get("generator_sha256"), "fixture": pin and {
                               key: pin.get(key) for key in ("program_sha256", "workload_sha256", "trial_workload_sha256")},
                           "route_plan": route.get("plan")}
            summary = scale_run.summarize(route)
            for trial in route["trials"]:
                if trial["class"] in scale_run.EFFECTS:
                    good = trial["status"] == "ok" and trial["correct"] is True and trial["duration_ns"] is not None
                    summary[trial["class"]]["hit_latency_ns"] = score.distribution(
                        [trial["duration_ns"]] if good else [])
                    summary[trial["class"]]["within_1s_rate"] = int(good and trial["duration_ns"] <= scale_run.BUDGET_NS)
            result.append({"tier": name, "mode": mode, "status": route["status"],
                           "reason": route.get("reason"), "fingerprint": fingerprint,
                           "trials": route["trials"], "summary": summary})
    return {"revision": doc.get("revision"), "complete": doc.get("complete"), "routes": result}


def scale_compare(base, candidate, reasons):
    old = {(row["tier"], row["mode"]): row for row in base["routes"]}
    new = {(row["tier"], row["mode"]): row for row in candidate["routes"]}
    rows = []
    for key in sorted(old):
        b, c = old[key], new[key]
        problems = list(reasons)
        if b["status"] == "missing" or c["status"] == "missing":
            problems.append("required scaling route missing")
        if (not b["fingerprint"] or not c["fingerprint"] or not b["fingerprint"].get("fixture")
                or not b["fingerprint"].get("route_plan") or b["fingerprint"] != c["fingerprint"]
                or any(not isinstance(value, str) or len(value) != 64
                       for value in (b["fingerprint"].get("fixture") or {}).values())):
            problems.append("scaling fixture, seed or route controls differ or are unavailable")
        if b["status"] != "ok" or c["status"] != "ok":
            problems.append("scaling route incomplete")
        for row in (b, c):
            if any(row["summary"].get(kind, {}).get("passed") != 1 for kind in scale_run.CONTROLS):
                problems.append("scaling controls did not both pass")
                break
        classes = {}
        for kind in scale_run.EFFECTS:
            class_reasons = list(problems)
            for row in (b, c):
                trial = next((item for item in row["trials"] if item["class"] == kind), None)
                if not trial or trial["status"] != "ok" or trial["correct"] is not True or trial["duration_ns"] is None:
                    class_reasons.append("effect timed out, failed or was unsupported")
                    break
            classes[kind] = {"comparable": not class_reasons, "reasons": class_reasons}
        rows.append({"tier": key[0], "mode": key[1],
                     "comparable": all(item["comparable"] for item in classes.values()),
                     "reasons": problems, "classes": classes, "base": b, "candidate": c})
    return rows


def pacing_evidence(doc):
    if doc.get("profile") != "native-4k-8k":
        raise ValueError("expected native-4k-8k frame profile")
    dimensions = {key: doc.get(key) for key in ("target_refresh_hz", "tick_target_hz", "slots", "render_path",
                                                 "physical_scanout", "cpu", "cpu_model", "kernel", "affinity", "sdl2")}
    rows = {}
    for row in doc.get("rows", []):
        key = (row.get("width"), row.get("height"), row.get("edit"), row.get("inspector"))
        if key in rows or (key[:2] not in SIZES) or type(key[2]) is not bool or type(key[3]) is not bool:
            raise ValueError("unknown or duplicate frame-pacing case")
        if row.get("status") not in ("met_target", "missed_target", "missing_proof"):
            raise ValueError("unknown frame-pacing status")
        if row["status"] != "missing_proof":
            for stage in STAGES:
                data = row["stages"][stage]
                gaps = data["interval_ns"]
                values = [gaps[key] for key in ("p50", "p95", "p99", "max")]
                if (type(data["distinct_frames"]) is not int or data["distinct_frames"] < 2
                        or any(type(value) is not int or value < 0 for value in values)
                        or values != sorted(values)):
                    raise ValueError("invalid frame gap evidence")
            row = {**row, "gap_summaries": {
                stage: {"sample_count": row["stages"][stage]["distinct_frames"] - 1,
                        **row["stages"][stage]["interval_ns"]} for stage in STAGES}}
        rows[key] = row
    result = []
    for width, height in SIZES:
        for edit in (False, True):
            for inspector in (False, True):
                row = rows.get((width, height, edit, inspector))
                if row is None:
                    row = {"width": width, "height": height, "edit": edit, "inspector": inspector,
                           "status": "missing", "issues": ["required frame case not recorded"]}
                result.append(row)
    return {"revision": doc.get("revision"), "conditions": dimensions, "rows": result}


def pacing_compare(base, candidate, reasons):
    rows = []
    for b, c in zip(base["rows"], candidate["rows"]):
        problems = list(reasons)
        if base["conditions"] != candidate["conditions"] or any(
                base["conditions"].get(key) is None for key in ("cpu_model", "kernel", "affinity", "sdl2")):
            problems.append("frame host, display or measurement conditions differ or are unknown")
        if b["status"] in ("missing", "missing_proof") or c["status"] in ("missing", "missing_proof"):
            problems.append("frame result missing or lacks independent proof")
        rows.append({"width": b["width"], "height": b["height"], "edit": b["edit"],
                     "inspector": b["inspector"], "conditions": base["conditions"],
                     "comparable": not problems, "reasons": problems, "base": b, "candidate": c})
    return rows


def revision(root):
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()


def command_output(command):
    try:
        return subprocess.check_output(command, text=True, stderr=subprocess.STDOUT).splitlines()[0]
    except (OSError, subprocess.SubprocessError, IndexError):
        return None


def machine():
    cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("model name")), None)
    return {"arch": platform.machine(), "cohort": "native-live-edit", "cpu_model": cpu,
            "kernel": platform.release(), "affinity": sorted(os.sched_getaffinity(0)),
            "toolchain": {"cc": command_output([os.environ.get("CC", "cc"), "--version"]),
                          "rustc": command_output(["rustc", "--version"]),
                          "sdl2": command_output(["pkg-config", "--modversion", "sdl2"])}}


def run_command(root, argv, stdout, stderr):
    try:
        with stdout.open("wb") as out, stderr.open("wb") as err:
            result = subprocess.run(argv, cwd=root, stdout=out, stderr=err, check=False)
        return {"argv": argv, "exit_code": result.returncode, "stdout": str(stdout), "stderr": str(stderr)}
    except OSError as error:
        return {"argv": argv, "exit_code": None, "error": str(error), "stdout": str(stdout), "stderr": str(stderr)}


def nightly(base, candidate, output, game, timeout, seed):
    output = Path(output).resolve()
    output.mkdir(mode=0o700)
    environment = machine()
    manifest = {"schema": SCHEMA, "profile": "nightly", "game": game, "seed": seed,
                "environment": environment, "runs": {}}
    write(output / "run.json", manifest)
    for label, root in (("base", Path(base).resolve()), ("candidate", Path(candidate).resolve())):
        directory = output / label
        directory.mkdir(mode=0o700)
        run = {"checkout": str(root), "revision": None, "dirty": None, "commands": {},
               "environment_before": machine(), "captured_at": None}
        manifest["runs"][label] = run
        try:
            run["revision"] = revision(root)
            run["dirty"] = bool(subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"],
                                                        cwd=root, text=True).strip())
        except (OSError, subprocess.SubprocessError) as error:
            run["error"] = str(error)
            write(output / "run.json", manifest)
            continue
        commands = {
            "build": ["make", "build-compiler"],
            "window": ["make", "-C", "providers/window"],
            "sound": ["make", "-C", "providers/sound"],
            "grid": [sys.executable, "-B", GAMES[game], "--game", game, "--profile", "smoke",
                     "--seeds", f"1,{seed}", "--held-out", "0", "--output", str(directory / "grid")],
            "scale": [sys.executable, "-B", "bench/live-edit/scale_run.py", "--profile", "million",
                      "--timeout", str(timeout), "--output", str(directory / "scale.json")],
            "pacing": [sys.executable, "-B", "bench/live-edit/frame-pacing.py", "--profile", "native-4k-8k"],
        }
        for name, argv in commands.items():
            stdout = directory / ("pacing.json" if name == "pacing" else name + ".stdout")
            run["commands"][name] = run_command(root, argv, stdout, directory / (name + ".stderr"))
            write(output / "run.json", manifest)
        run["environment_after"] = machine()
        run["captured_at"] = datetime.now(timezone.utc).isoformat()
        write(output / "run.json", manifest)
    return report(output)


def read_lane(reader, path):
    try:
        return {"data": reader(path)}
    except (OSError, ValueError, KeyError, TypeError) as error:
        return {"error": f"{type(error).__name__}: {error}"}


def history_module():
    spec = importlib.util.spec_from_file_location("zorn_bench_history", ROOT / "bench/history.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def history(output, manifest, live, scaling, frames):
    measurements = {"base": [], "candidate": []}
    for group in live.get("groups", []) if live.get("comparable") else []:
        for label in measurements:
            data = group[label]
            if not data or "latency_ns" not in data["summary"]:
                continue
            dist = data["summary"]["latency_ns"]
            for stat in ("p50", "p95", "p99", "max"):
                if dist[stat] is not None:
                    measurements[label].append({"case": ["hit_latency", group["row"], group["class"], stat],
                                                "unit": "ns", "value": dist[stat]})
    for row in scaling:
        for kind, comparison in row.get("classes", {}).items():
            if not comparison["comparable"]:
                continue
            for label in measurements:
                dist = row[label]["summary"][kind]["hit_latency_ns"]
                for stat in ("p50", "p95", "p99", "max"):
                    measurements[label].append({"case": ["scale_hit_latency", row["tier"], row["mode"], kind, stat],
                                                "unit": "ns", "value": dist[stat]})
    for row in frames:
        if not row["comparable"]:
            continue
        for label in measurements:
            for stage in STAGES:
                dist = row[label]["stages"][stage]["interval_ns"]
                for stat in ("p50", "p95", "p99", "max"):
                    measurements[label].append({"case": ["frame_gap", row["width"], row["height"], row["edit"],
                                                          row["inspector"], stage, stat],
                                                "unit": "ns", "value": dist[stat]})
    if not all(measurements.values()):
        return {"status": "unavailable", "reason": "no comparable measured samples"}
    module = history_module()
    run_id = secrets.token_hex(8)
    captures = []
    for label in measurements:
        run = manifest["runs"][label]
        captures.append({"schema": module.CAPTURE, "suite": "live-edit", "revision": run["revision"],
                         "run_id": run_id + "-" + label, "captured_at": run["captured_at"],
                         "environment": manifest["environment"],
                         "setup": {"profile": "nightly", "game": manifest["game"], "seed": manifest["seed"],
                                   "live_fingerprint": live.get("fingerprint"),
                                   "scaling_fingerprints": [
                                       [row["tier"], row["mode"], digest(row["base"]["fingerprint"])]
                                       for row in scaling if any(item["comparable"] for item in row.get("classes", {}).values())],
                                   "pacing_conditions": frames[0].get("conditions") if frames else None},
                         "dirty": run["dirty"], "measurements": measurements[label]})
    comparisons = module.compare(captures, manifest["runs"]["candidate"]["revision"], .05)
    archive = {"schema": module.HISTORY, "minimum_worsening": .05,
               "minimum_runs_per_revision": module.MIN_RUNS, "alpha": module.ALPHA,
               "captures": captures, "comparisons": comparisons}
    write(output / "history.json", archive)
    (output / "history.md").write_text(module.markdown(archive), encoding="utf-8")
    return {"status": "written", "archive": str(output / "history.json"),
            "note": "One paired capture is insufficient for a statistical regression alert."}


def report(output):
    output = Path(output).resolve()
    manifest = load(output / "run.json")
    reasons = []
    runs = manifest.get("runs", {})
    if set(runs) != {"base", "candidate"}:
        reasons.append("both revisions were not recorded")
    for label in ("base", "candidate"):
        run = runs.get(label, {})
        if not run.get("revision") or run.get("dirty") is not False:
            reasons.append(f"{label} revision is missing or checkout is dirty")
        if any(run.get("commands", {}).get(name, {}).get("exit_code") != 0
               for name in ("build", "window", "sound")):
            reasons.append(f"{label} build or provider setup failed")
    if runs.get("base", {}).get("revision") == runs.get("candidate", {}).get("revision"):
        reasons.append("base and candidate revisions are identical or missing")
    env = manifest.get("environment", {})
    if not all((env.get("arch"), env.get("cohort"), env.get("cpu_model"), env.get("kernel"), env.get("affinity"),
                all(env.get("toolchain", {}).get(k) for k in ("cc", "rustc", "sdl2")))):
        reasons.append("native host or toolchain provenance is incomplete")
    if any(runs.get(label, {}).get(key) != env for label in ("base", "candidate")
           for key in ("environment_before", "environment_after")):
        reasons.append("host or toolchain changed between paired measurements")
    lanes = {}
    for label in ("base", "candidate"):
        directory = output / label
        lanes[label] = {"live": read_lane(live_run, directory / "grid"),
                        "scale": read_lane(lambda p: scale_evidence(load(p)), directory / "scale.json"),
                        "pacing": read_lane(lambda p: pacing_evidence(load(p)), directory / "pacing.json")}
        for lane in ("live", "scale", "pacing"):
            data = lanes[label][lane].get("data")
            expected = runs.get(label, {}).get("revision")
            actual = data.get("revisions") if lane == "live" and data else [data.get("revision")] if data else None
            if data and actual != [expected]:
                lanes[label][lane] = {"error": "recorded revision does not match the checkout"}
    result = {"schema": SCHEMA, "profile": "nightly", "reasons": reasons, "lanes": lanes}
    if all("data" in lanes[label]["live"] for label in lanes):
        b, c = (lanes[label]["live"]["data"] for label in ("base", "candidate"))
        live_reasons = list(reasons)
        if any(runs.get(label, {}).get("commands", {}).get("grid", {}).get("exit_code") != 0
               for label in ("base", "candidate")):
            live_reasons.append("live workload exited unsuccessfully")
        result["live"] = live_compare(b, c, live_reasons)
        result["live"]["fingerprint"] = digest(b["fingerprint"]) if result["live"]["comparable"] else None
    else:
        result["live"] = {"comparable": False, "reasons": [*reasons, "live evidence missing or invalid"], "groups": []}
    for name, fn in (("scale", scale_compare), ("pacing", pacing_compare)):
        if all("data" in lanes[label][name] for label in lanes):
            b, c = (lanes[label][name]["data"] for label in ("base", "candidate"))
            result[name] = fn(b, c, reasons)
        else:
            result[name] = [{"comparable": False, "reasons": [*reasons, f"{name} evidence missing or invalid"]}]
    valid_commands = all(command.get("exit_code") == 0 for run in runs.values()
                         for command in run.get("commands", {}).values()) and all(
        len(runs.get(label, {}).get("commands", {})) == 6 for label in ("base", "candidate"))
    result["ok"] = (not reasons and valid_commands and result["live"]["comparable"]
                    and all(row["comparable"] for row in result["scale"] + result["pacing"]))
    result["history"] = history(output, manifest, result["live"], result["scale"], result["pacing"])
    write(output / "report.json", result)
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("smoke")
    run = commands.add_parser("nightly")
    run.add_argument("--base", type=Path, required=True)
    run.add_argument("--candidate", type=Path, required=True)
    run.add_argument("--output", type=Path, required=True, help="new evidence directory")
    run.add_argument("--game", choices=sorted(GAMES), default="grid")
    run.add_argument("--timeout", type=int, default=120, help="scaling per-command limit in seconds")
    run.add_argument("--seed", type=int, help="paired held-out scene seed; default is randomly drawn once")
    saved = commands.add_parser("report")
    saved.add_argument("output", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "smoke":
            result = smoke()
        elif args.command == "nightly":
            if args.timeout <= 0 or (args.seed is not None and not 1000 <= args.seed < 2**31):
                parser.error("timeout must be positive and seed must be in [1000, 2^31)")
            seed = args.seed if args.seed is not None else secrets.randbelow(2**31 - 1000) + 1000
            result = nightly(args.base, args.candidate, args.output, args.game, args.timeout, seed)
        else:
            result = report(args.output)
    except (OSError, ValueError, KeyError, TypeError) as error:
        result = {"schema": SCHEMA, "ok": False, "error": f"{type(error).__name__}: {error}"}
    print(json.dumps(result, sort_keys=True, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
