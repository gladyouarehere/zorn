"""Deterministic evidence and pairing tests for the live-edit regression gate."""

import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import regression
import scale_run
import score


BASE = "a" * 40
CANDIDATE = "b" * 40


def live_fixture(directory, revision=BASE, change_plan=None, change_trace=None):
    directory.mkdir(parents=True)
    plan = score.decode((regression.FIXTURES / "plan.json").read_bytes())
    trace = regression.load(regression.FIXTURES / "trace.json")
    for row in plan["rows"]:
        row["revision"] = revision
    if change_plan:
        change_plan(plan)
    if change_trace:
        change_trace(trace)
    plan_bytes = json.dumps(plan, sort_keys=True).encode()
    trace["plan_sha256"] = hashlib.sha256(plan_bytes).hexdigest()
    (directory / "plan.json").write_bytes(plan_bytes)
    (directory / "trace.json").write_text(json.dumps(trace))


def scale_fixture(revision=BASE):
    plan = {"profile": "million", "tiers": list(scale_run.PROFILES["million"]),
            "modes": list(scale_run.MODES), "classes": list(scale_run.CLASSES),
            "effect_budget_ns": scale_run.BUDGET_NS, "seed": 7,
            "generator_sha256": "generator", "command_timeout_seconds": 120}
    tiers = []
    for name in plan["tiers"]:
        routes = []
        for mode in plan["modes"]:
            route = scale_run.empty_route(mode, "ok", "")
            route["plan"] = {"workload": name, "mode": mode, "controls": ["stale", "quota"]}
            for trial in route["trials"]:
                if trial["class"] in scale_run.EFFECTS:
                    trial.update(status="ok", correct=True, duration_ns=100)
                else:
                    trial.update(status="refused", correct=True)
            routes.append(route)
        tiers.append({"tier": name, "fixture_pin": {"program_sha256": "1" * 64,
                      "workload_sha256": "2" * 64, "trial_workload_sha256": "3" * 64}, "routes": routes})
    return {"schema": scale_run.SCHEMA, "plan": plan, "plan_sha256": regression.digest(plan),
            "revision": revision, "complete": True, "tiers": tiers}


def pacing_fixture(revision=BASE):
    interval = {"p50": 10, "p95": 20, "p99": 30, "max": 40}
    stage = {"distinct_frames": 5, "missed_60hz_slots": 0, "interval_ns": interval,
             "largest_patch_gap_ns": 40}
    rows = []
    for width, height in regression.SIZES:
        for edit in (False, True):
            for inspector in (False, True):
                rows.append({"width": width, "height": height, "edit": edit, "inspector": inspector,
                             "status": "met_target", "stages": {name: copy.deepcopy(stage)
                                                                    for name in regression.STAGES}})
    return {"profile": "native-4k-8k", "revision": revision, "target_refresh_hz": 60,
            "tick_target_hz": 60, "slots": 120, "render_path": "software", "physical_scanout": "not measured",
            "cpu": "x86_64", "cpu_model": "test CPU", "kernel": "test kernel", "affinity": [0],
            "sdl2": "test SDL", "rows": rows}


def environment():
    return {"arch": "x86_64", "cohort": "test", "cpu_model": "test CPU", "kernel": "test kernel",
            "affinity": [0], "toolchain": {"cc": "cc", "rustc": "rustc", "sdl2": "sdl2"}}


class RegressionTests(unittest.TestCase):
    def test_fixed_good_bad_and_missing_evidence(self):
        reference = regression.load(regression.HERE / "reference-run.json")
        raw = (regression.FIXTURES / "plan.json").read_bytes()
        trace = regression.load(regression.FIXTURES / "trace.json")
        report = score.score(raw, trace)
        self.assertTrue(report["accepted"])
        group = next(row for row in report["rows"] if row["id"] == reference["row"])["groups"]["state"]
        self.assertEqual({key: group["summary"][key] for key in reference["groups"]["state"]},
                         reference["groups"]["state"])
        self.assertEqual(group["summary"]["outcomes"]["timeout"], 1)
        trace["samples"][0]["binding"]["scope"] = reference["wrong_scope"]["scope"]
        bad = score.score(raw, trace)
        self.assertFalse(bad["accepted"])
        self.assertIn("wrong_scope", bad["rows"][0]["groups"]["state"]["samples"][0]["reasons"])
        with self.assertRaises(score.InvalidReport):
            score.score(raw, regression.load(regression.FIXTURES / "missing-samples.json"))

    def test_pairing_keeps_classes_outcomes_and_rejects_mismatches(self):
        with tempfile.TemporaryDirectory() as work:
            work = Path(work)
            live_fixture(work / "base", BASE)
            live_fixture(work / "candidate", CANDIDATE)
            before = regression.live_run(work / "base")
            after = regression.live_run(work / "candidate")
            compared = regression.live_compare(before, after, [])
            self.assertTrue(compared["comparable"])
            state = next(g for g in compared["groups"] if g["row"] == "structured-warm" and g["class"] == "state")
            self.assertEqual(state["candidate"]["summary"]["eligible"], 2)
            self.assertEqual(state["candidate"]["summary"]["outcomes"]["timeout"], 1)
            self.assertEqual(state["candidate"]["summary"]["latency_ns"]["p99"], 1_000_000_000)
            mutations = [
                lambda p: p["hardware"].update(cpu="other host"),
                lambda p: p["trials"][0].update(seed=999),
                lambda p: p["rows"][0].update(index="cold"),
                lambda p: p["rows"][0]["settings"].update(model="different model"),
                lambda p: p["rows"][0]["settings"].update(quality_control="different"),
            ]
            for mutate in mutations:
                with self.subTest(mutate=mutate):
                    import shutil
                    shutil.rmtree(work / "candidate")
                    live_fixture(work / "candidate", CANDIDATE, change_plan=mutate)
                    changed = regression.live_run(work / "candidate")
                    self.assertFalse(regression.live_compare(before, changed, [])["comparable"])
            self.assertFalse(regression.live_compare(before, after, ["unqualified host"])["comparable"])

    def test_wrong_scope_blocks_comparison_even_if_pixels_match(self):
        with tempfile.TemporaryDirectory() as work:
            work = Path(work)
            live_fixture(work / "base", BASE)
            def wrong(trace):
                trace["samples"][0]["binding"]["scope"] = "unrelated"
            live_fixture(work / "candidate", CANDIDATE, change_trace=wrong)
            comparison = regression.live_compare(regression.live_run(work / "base"),
                                                  regression.live_run(work / "candidate"), [])
            self.assertFalse(comparison["comparable"])
            self.assertIn("live integrity or control failed", comparison["reasons"])

    def test_large_routes_keep_missing_timeouts_and_unsupported(self):
        before = scale_fixture()
        after = scale_fixture(CANDIDATE)
        after["tiers"][1]["routes"][0]["trials"][0].update(status="limited", correct=None,
                                                               duration_ns=None, reason="deadline")
        after["tiers"][1]["routes"][1]["trials"][0].update(status="unsupported", correct=None,
                                                               duration_ns=None, reason="managed API")
        after["tiers"].pop()
        compared = regression.scale_compare(regression.scale_evidence(before), regression.scale_evidence(after), [])
        missing = [row for row in compared if row["tier"] == "million"]
        self.assertEqual(len(missing), 2)
        self.assertTrue(all(not row["comparable"] for row in missing))
        self.assertTrue(all(row["candidate"]["status"] == "missing" for row in missing))
        local = next(row for row in compared if row["tier"] == "100k" and row["mode"] == "local")
        self.assertEqual(local["candidate"]["trials"][0]["reason"], "deadline")
        self.assertFalse(local["comparable"])
        self.assertFalse(local["classes"]["state"]["comparable"])
        self.assertTrue(local["classes"]["code_local"]["comparable"])
        self.assertEqual(local["candidate"]["summary"]["state"]["within_1s_rate"], 0)
        managed = next(row for row in compared if row["tier"] == "100k" and row["mode"] == "managed")
        self.assertEqual(managed["candidate"]["trials"][0]["status"], "unsupported")
        self.assertFalse(managed["classes"]["state"]["comparable"])
        self.assertTrue(managed["classes"]["schema"]["comparable"])
        bad_control = scale_fixture(CANDIDATE)
        bad_control["tiers"][0]["routes"][0]["trials"][-1].update(status="ok", correct=False)
        row = next(row for row in regression.scale_compare(regression.scale_evidence(before),
                   regression.scale_evidence(bad_control), []) if row["tier"] == "small" and row["mode"] == "local")
        self.assertFalse(row["comparable"])

    def test_frame_gap_counts_and_missing_8k_are_not_passes(self):
        base = regression.pacing_evidence(pacing_fixture())
        candidate = pacing_fixture(CANDIDATE)
        candidate["rows"].pop()
        candidate["rows"][-1] = {**candidate["rows"][-1], "status": "missing_proof", "issues": ["display"]}
        comparison = regression.pacing_compare(base, regression.pacing_evidence(candidate), [])
        self.assertEqual(len(comparison), 16)
        self.assertEqual(comparison[-1]["candidate"]["status"], "missing")
        self.assertEqual(comparison[-2]["candidate"]["status"], "missing_proof")
        self.assertFalse(comparison[-1]["comparable"])
        self.assertEqual(comparison[0]["base"]["stages"]["image_observed"]["distinct_frames"], 5)
        self.assertEqual(comparison[0]["base"]["stages"]["image_observed"]["interval_ns"]["p99"], 30)
        self.assertEqual(comparison[0]["base"]["gap_summaries"]["image_observed"]["sample_count"], 4)
        other = pacing_fixture(CANDIDATE)
        other["cpu_model"] = "another CPU"
        self.assertTrue(all(not row["comparable"] for row in regression.pacing_compare(
            base, regression.pacing_evidence(other), [])))

    def test_nightly_runs_all_lanes_after_scale_failure_and_keeps_raw_evidence(self):
        with tempfile.TemporaryDirectory() as work:
            work = Path(work)
            base, candidate, out = work / "base-checkout", work / "candidate-checkout", work / "out"
            base.mkdir()
            candidate.mkdir()
            def command(root, argv, stdout, stderr):
                rev = BASE if root == base else CANDIDATE
                if "--game" in argv:
                    live_fixture(Path(argv[-1]), rev)
                elif "bench/live-edit/scale_run.py" in argv:
                    Path(argv[-1]).write_text(json.dumps(scale_fixture(rev)))
                elif "bench/live-edit/frame-pacing.py" in argv:
                    stdout.write_text(json.dumps(pacing_fixture(rev)))
                stderr.write_text("")
                return {"argv": argv, "exit_code": 1 if "bench/live-edit/scale_run.py" in argv else 0,
                        "stdout": str(stdout), "stderr": str(stderr)}
            with patch.object(regression, "machine", return_value=environment()), \
                    patch.object(regression, "revision", side_effect=[BASE, CANDIDATE]), \
                    patch.object(regression.subprocess, "check_output", return_value=""), \
                    patch.object(regression, "run_command", side_effect=command):
                report = regression.nightly(base, candidate, out, "grid", 120, 12345)
            self.assertFalse(report["ok"])
            self.assertTrue(report["live"]["comparable"])
            self.assertEqual(len(report["scale"]), 6)
            self.assertEqual(len(report["pacing"]), 16)
            self.assertTrue((out / "base/scale.json").exists())
            self.assertTrue((out / "candidate/pacing.json").exists())
            run = regression.load(out / "run.json")
            self.assertEqual(set(run["runs"]["candidate"]["commands"]),
                             {"build", "window", "sound", "grid", "scale", "pacing"})
            self.assertEqual(report["history"]["status"], "written")
            archive = regression.load(out / "history.json")
            self.assertEqual(len(archive["captures"]), 2)
            self.assertTrue(all(row["status"] == "insufficient data" for row in archive["comparisons"]))
            self.assertTrue(any(m["case"][0] == "scale_hit_latency"
                                for m in archive["captures"][0]["measurements"]))
            run["runs"]["candidate"]["environment_after"]["cpu_model"] = "different CPU"
            regression.write(out / "run.json", run)
            unpaired = regression.report(out)
            self.assertFalse(unpaired["live"]["comparable"])
            self.assertEqual(unpaired["history"]["status"], "unavailable")


if __name__ == "__main__":
    unittest.main()
