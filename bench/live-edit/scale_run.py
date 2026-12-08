#!/usr/bin/env python3
"""Run the frozen live-edit scaling experiment on the generated game corpus."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import threading
import time

import corpus
import scale_local
import scale_managed

SCHEMA = "zorn.live-edit-scale/v1"
EFFECTS = ("state", "code_local", "code_fanout", "schema")
CONTROLS = ("stale_base", "resource_pressure")
CLASSES = EFFECTS + CONTROLS
MODES = ("local", "managed")
PROFILES = {"smoke": ("small",), "million": ("small", "100k", "million")}
BUDGET_NS = 1_000_000_000


def encoded(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")


def frozen_plan(profile, seed, timeout):
    return {
        "profile": profile,
        "tiers": list(PROFILES[profile]),
        "seed": seed,
        "initial_room": 0,
        "modes": list(MODES),
        "classes": list(CLASSES),
        "effect_budget_ns": BUDGET_NS,
        "command_timeout_seconds": timeout,
        "scratch_parent": "/var/tmp",
        "clock": {"source": "CLOCK_MONOTONIC", "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                  "time_namespace": os.readlink("/proc/self/ns/time")},
        "frozen_ns": time.monotonic_ns(),
    }


def empty_route(mode, status, reason):
    return {"mode": mode, "status": status, "reason": reason, "stages": {},
            "trials": [{"class": kind, "status": status, "duration_ns": None,
                        "correct": None, "reason": reason} for kind in CLASSES]}


def validate_route(route, mode):
    if not isinstance(route, dict) or route.get("mode") != mode or not isinstance(route.get("stages"), dict):
        raise ValueError(f"{mode}: invalid route record")
    trials = route.get("trials")
    if not isinstance(trials, list) or len(trials) != len(CLASSES):
        raise ValueError(f"{mode}: one record per planned trial is required")
    found = set()
    for trial in trials:
        if not isinstance(trial, dict) or trial.get("class") not in CLASSES or trial["class"] in found:
            raise ValueError(f"{mode}: invalid or duplicate trial class")
        found.add(trial["class"])
        duration = trial.get("duration_ns")
        correct = trial.get("correct")
        if (duration is not None and (type(duration) is not int or duration < 0)) or (correct is not None and type(correct) is not bool):
            raise ValueError(f"{mode}: invalid trial measurement")
        if trial.get("status") not in ("ok", "refused", "unsupported", "failed", "limited", "not_run", "unobserved"):
            raise ValueError(f"{mode}: invalid trial status")
    return route


def summarize(route):
    by_class = {trial["class"]: trial for trial in route["trials"]}
    summary = {}
    for kind in EFFECTS:
        trial = by_class[kind]
        success = trial["status"] == "ok" and trial["correct"] is True and trial["duration_ns"] is not None
        summary[kind] = {"eligible": 1, "successful": int(success),
                         "within_1s": int(success and trial["duration_ns"] <= BUDGET_NS)}
    for kind in CONTROLS:
        trial = by_class[kind]
        summary[kind] = {"trials": 1, "passed": int(trial["status"] == "refused" and trial["correct"] is True)}
    return summary


class Resources:
    """Sample process-tree RSS and scratch logical file bytes; both are sampled lower bounds."""

    def __init__(self, directory):
        self.directory = directory
        self.stop = threading.Event()
        self.peak_rss_bytes = None
        self.peak_disk_bytes = None
        self.samples = 0
        self.disk_samples = 0
        self.disk_incomplete = False
        self.thread = threading.Thread(target=self.monitor, daemon=True)

    def rss(self):
        table = {}
        for entry in Path("/proc").iterdir():
            if not entry.name.isdigit():
                continue
            try:
                fields = (entry / "stat").read_text().rsplit(")", 1)[1].split()
                table[int(entry.name)] = int(fields[1])
            except (OSError, ValueError, IndexError):
                continue
        pids = {os.getpid()}
        while True:
            children = {pid for pid, parent in table.items() if parent in pids} - pids
            if not children:
                break
            pids.update(children)
        total = 0
        for pid in pids:
            try:
                total += int(Path(f"/proc/{pid}/statm").read_bytes().split()[1]) * os.sysconf("SC_PAGE_SIZE")
            except (OSError, ValueError, IndexError):
                pass
        return total

    def disk(self):
        total = 0
        def error(_):
            self.disk_incomplete = True
        for root, _, files in os.walk(self.directory, onerror=error):
            for name in files:
                try:
                    total += (Path(root) / name).stat().st_size
                except FileNotFoundError:
                    pass
                except OSError:
                    self.disk_incomplete = True
        return total

    def sample(self, *, disk=False):
        try:
            rss = self.rss()
        except OSError:
            rss = None
        if rss is not None:
            self.peak_rss_bytes = max(self.peak_rss_bytes or 0, rss)
            self.samples += 1
        if disk:
            disk_bytes = self.disk()
            self.peak_disk_bytes = max(self.peak_disk_bytes or 0, disk_bytes)
            self.disk_samples += 1

    def monitor(self):
        last_disk = 0
        while not self.stop.wait(0.25):
            now = time.monotonic()
            disk = now - last_disk >= 2
            self.sample(disk=disk)
            if disk:
                last_disk = now

    def __enter__(self):
        self.sample(disk=True)
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join()
        self.sample(disk=True)

    def result(self):
        return {"sampled_peak_rss_bytes": self.peak_rss_bytes, "rss_samples": self.samples,
                "rss_scope": "launcher and visible descendants; shared pages counted per process; detached processes excluded",
                "sampled_peak_disk_bytes": self.peak_disk_bytes, "disk_samples": self.disk_samples,
                "disk_scope": "logical file sizes under tier scratch, sampled every two seconds",
                "disk_scan_incomplete": self.disk_incomplete}


def generate(project, tier, seed):
    index_time = None
    original = corpus.build_index

    def timed_index(*args):
        nonlocal index_time
        start = time.monotonic_ns()
        try:
            return original(*args)
        finally:
            index_time = time.monotonic_ns() - start

    start = time.monotonic_ns()
    corpus.build_index = timed_index
    try:
        manifest, names, replays = corpus.generate(project, tier, seed)
    finally:
        corpus.build_index = original
    del names
    elapsed = time.monotonic_ns() - start
    return manifest, replays, {"total_ns": elapsed, "fixture_index_ns": index_time}


def trial_replays(seed, initial_room, replays):
    upper, lower = replays
    room = corpus.make_room(seed, initial_room)
    return (corpus.Replay(upper.name, room, ("west",) + ("east",) * (room.xs[0] - 1), upper.task), lower)


def pin_fixture(manifest, historical, replays):
    return {"program_sha256": manifest["program_sha256"], "workload_sha256": manifest["workload_sha256"],
            "index_sha256": manifest["index_sha256"],
            "trial_workload_sha256": corpus.digest([replay.public() for replay in replays]),
            "historical_recipe_matches": {key: manifest[key] == expected for key, expected in historical.items()},
            "pinned_ns": time.monotonic_ns()}


def run_tier(tier, plan, recipe, directory):
    project = directory / "project"
    project.mkdir()
    result = {"tier": tier, "fixture": None, "fixture_generation": None, "routes": []}
    with Resources(directory) as resources:
        try:
            manifest, replays, generation = generate(project, tier, plan["seed"])
            result["fixture"] = manifest
            result["fixture_generation"] = generation
            replays = trial_replays(plan["seed"], plan["initial_room"], replays)
            result["fixture_pin"] = pin_fixture(manifest, recipe["tiers"][tier], replays)
        except (OSError, ValueError, corpus.IndexFailure) as error:
            reason = f"fixture generation failed: {error}"
            result["failure"] = reason
            result["routes"] = [empty_route(mode, "not_run", reason) for mode in MODES]
        else:
            for mode, runner in (("local", scale_local.run_local), ("managed", scale_managed.run_managed)):
                scratch = directory / mode
                scratch.mkdir()
                try:
                    route = validate_route(runner(project, scratch, manifest, replays, timeout=plan["command_timeout_seconds"]), mode)
                except (OSError, ValueError, KeyError, TypeError, corpus.ToolFailure) as error:
                    route = empty_route(mode, "failed", f"{type(error).__name__}: {error}")
                route["summary"] = summarize(route)
                result["routes"].append(route)
    result["resources"] = resources.result()
    for route in result["routes"]:
        route.setdefault("summary", summarize(route))
    return result


def revision():
    try:
        child = subprocess.run(["git", "rev-parse", "HEAD"], cwd=corpus.ROOT, capture_output=True, text=True, timeout=5, check=True)
        return child.stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return None


def file_hash(path):
    try:
        with Path(path).open("rb") as stream:
            digest = hashlib.sha256()
            while chunk := stream.read(1024 * 1024):
                digest.update(chunk)
            return digest.hexdigest()
    except OSError:
        return None


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, required=True)
    parser.add_argument("--timeout", type=int, default=120, help="per-command timeout in seconds (default: 120)")
    parser.add_argument("--output", type=Path, help="also save the report, including partial results")
    args = parser.parse_args(argv)
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    recipe = json.loads((corpus.SEEDS / "default.json").read_bytes())
    plan = frozen_plan(args.profile, recipe["seed"], args.timeout)
    plan["generator_sha256"] = file_hash(corpus.__file__)
    plan["historical_recipe_digests"] = {tier: recipe["tiers"][tier] for tier in plan["tiers"]}
    plan["frozen_ns"] = time.monotonic_ns()
    cli, host = corpus.toolchain()
    report = {"schema": SCHEMA, "plan": plan, "plan_sha256": hashlib.sha256(encoded(plan)).hexdigest(),
              "revision": revision(),
              "artifact_sha256": {name: file_hash(path) for name, path in {
                  "driver": __file__, "local": scale_local.__file__, "managed": scale_managed.__file__,
                  "corpus": corpus.__file__, "phases": scale_local.phase_trace.__file__, "cli": cli, "host": host}.items()},
              "platform": {"system": platform.system(), "release": platform.release(), "machine": platform.machine(),
                           "python": platform.python_version(),
                           "cpu_affinity": sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else None},
              "tiers": [], "complete": False}

    def save():
        if args.output:
            temporary = args.output.with_name(args.output.name + ".tmp")
            temporary.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            os.replace(temporary, args.output)

    save()
    with tempfile.TemporaryDirectory(prefix="zs-", dir=plan["scratch_parent"]) as work:
        for tier in plan["tiers"]:
            print(f"{tier}: generating and exercising the frozen corpus", file=sys.stderr, flush=True)
            directory = Path(work) / tier
            directory.mkdir()
            report["tiers"].append(run_tier(tier, plan, recipe, directory))
            save()
    report["complete"] = all(route["status"] == "ok" for tier in report["tiers"] for route in tier["routes"])
    save()
    print(json.dumps(report, indent=2))
    return 0 if report["complete"] else 1


if __name__ == "__main__":
    sys.exit(main())
