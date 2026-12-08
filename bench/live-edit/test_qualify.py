"""Unit and live-small tests for bench/live-edit/qualify.py (tk-09ee38)."""

import copy
import json
from pathlib import Path
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import qualify  # noqa: E402


class QualifyProfileAndGateTests(unittest.TestCase):
    def setUp(self):
        self.profile = qualify.read_json(qualify.DEFAULT_PROFILE)

    def test_reference_profile_is_valid_and_cannot_lower_targets(self):
        validated = qualify.validate_profile(self.profile)
        self.assertEqual(validated["budgets"]["warm_binding_p95_ns"], 50_000_000)
        self.assertEqual(validated["budgets"]["warm_edit_effect_ns"], 1_000_000_000)

        for mutate in (
            lambda p: p["budgets"].update(warm_binding_p95_ns=100_000_000),
            lambda p: p["budgets"].update(warm_edit_effect_ns=2_000_000_000),
            lambda p: p["budgets"].update(qualifying_tiers=["100k"]),
            lambda p: p["budgets"].update(qualifying_edit_classes=["state"]),
            lambda p: p["budgets"].update(standard_case_gate_requires_all_correct_and_within_budget=False),
            lambda p: p["storage_profile"].update(prebuilt_candidate_patches_allowed=True),
        ):
            bad = copy.deepcopy(self.profile)
            mutate(bad)
            with self.assertRaises(ValueError):
                qualify.validate_profile(bad)

    def test_scorer_negative_controls_all_five_classes(self):
        nc = qualify.run_scorer_negative_controls()
        for name in ("wrong_scope", "stale_target", "lost_inputs", "missing_outputs", "restarting"):
            with self.subTest(control=name):
                self.assertTrue(nc[name]["ok"], nc[name])

    def test_anti_gaming_checks_all_pass(self):
        ag = qualify.run_anti_gaming_checks(self.profile)
        self.assertTrue(ag["ok"], ag)

    def test_strict_budget_boundaries_and_standard_case_gate(self):
        plan, raw, env = qualify._synthetic_green_inputs(self.profile)
        ok_rep = qualify.evaluate_qualification(self.profile, plan, raw, env, env)
        self.assertEqual(ok_rep["decision"], "go")
        self.assertTrue(ok_rep["ok"])
        self.assertIsNone(ok_rep["miss_report"])
        self.assertTrue(ok_rep["gates"]["standard_case_gate"]["ok"])

        # Exact boundary: binding p95 == 50_000_000 ns MUST miss (<50 ms)
        bind_miss = copy.deepcopy(raw)
        for sample in bind_miss["corpus_tiers"]["100k"]["candidate_warm"]["binding"]:
            sample["binding_ns"] = 50_000_000
        rep_b = qualify.evaluate_qualification(self.profile, plan, bind_miss, env, env)
        self.assertEqual(rep_b["decision"], "no-go")
        self.assertFalse(rep_b["gates"]["warm_large_workloads"]["100k"]["candidate_warm"]["binding"]["budget_met"])
        self.assertTrue(rep_b["miss_report"]["reproducible_failing_cases"])

        # Exact boundary: edit duration == 1_000_000_000 ns MUST miss (<1000 ms)
        edit_miss = copy.deepcopy(raw)
        edit_miss["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["duration_ns"] = 1_000_000_000
        edit_miss["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["stages_ns"]["c_compilation_ns"] = 700_000_000
        rep_e = qualify.evaluate_qualification(self.profile, plan, edit_miss, env, env)
        self.assertEqual(rep_e["decision"], "no-go")
        self.assertEqual(
            rep_e["miss_report"]["stage_attribution"]["100k.code_local"]["dominant_stage"],
            "c_compilation_ns",
        )

        # Single deterministic standard case over budget flips standard-case gate red
        std_miss = copy.deepcopy(raw)
        std_miss["sandbox_blind"]["paired"]["s1/brighter_sun"]["warm"]["latency_ns"] = 1_500_000_000
        rep_s = qualify.evaluate_qualification(self.profile, plan, std_miss, env, env)
        self.assertEqual(rep_s["decision"], "no-go")
        self.assertFalse(rep_s["gates"]["standard_case_gate"]["ok"])

    def test_rejects_lost_inputs_restarts_duplicate_candidate_and_bundle_mismatch(self):
        plan, raw, env = qualify._synthetic_green_inputs(self.profile)

        # Lost input on warm state edit
        lost = copy.deepcopy(raw)
        lost["corpus_tiers"]["100k"]["candidate_warm"]["state"][0]["monitor"]["dropped_inputs"] = 1
        rep_lost = qualify.evaluate_qualification(self.profile, plan, lost, env, env)
        self.assertEqual(rep_lost["decision"], "no-go")
        self.assertEqual(rep_lost["gates"]["warm_large_workloads"]["100k"]["candidate_warm"]["state"]["dropped_inputs"], 1)

        # Restart on warm code_local edit
        restarted = copy.deepcopy(raw)
        restarted["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["restarts"] = 1
        rep_rs = qualify.evaluate_qualification(self.profile, plan, restarted, env, env)
        self.assertEqual(rep_rs["decision"], "no-go")

        # Duplicate candidate ir_hash across warm code_local samples (prebuilt candidate)
        dup = copy.deepcopy(raw)
        dup["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][1]["ir_hash"] = (
            dup["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["ir_hash"]
        )
        rep_dup = qualify.evaluate_qualification(self.profile, plan, dup, env, env)
        self.assertEqual(rep_dup["decision"], "no-go")
        self.assertTrue(rep_dup["gates"]["warm_large_workloads"]["100k"]["candidate_warm"]["code_local"]["prebuilt_patch_detected"])

        # Cold vs warm bundle hash mismatch
        mismatch = copy.deepcopy(raw)
        mismatch["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["bundle_hash"] = "f" * 64
        rep_mm = qualify.evaluate_qualification(self.profile, plan, mismatch, env, env)
        self.assertEqual(rep_mm["decision"], "no-go")
        self.assertFalse(rep_mm["gates"]["warm_large_workloads"]["100k"]["cold_warm_bundle_parity"])

        # Dirty git checkout and hardware drift
        dirty_env = copy.deepcopy(env)
        dirty_env["git_dirty"] = True
        rep_dirty = qualify.evaluate_qualification(self.profile, plan, raw, dirty_env, dirty_env)
        self.assertEqual(rep_dirty["decision"], "no-go")
        self.assertFalse(rep_dirty["gates"]["hardware_and_provenance"]["git_clean"])

        drifted_env = copy.deepcopy(env)
        drifted_env["kernel"] = "different-kernel"
        rep_drift = qualify.evaluate_qualification(self.profile, plan, raw, env, drifted_env)
        self.assertEqual(rep_drift["decision"], "no-go")
        self.assertFalse(rep_drift["gates"]["hardware_and_provenance"]["environment_stable"])

    def test_separate_tracks_marked_non_substitutable_and_compare_checks_host(self):
        plan, raw, env = qualify._synthetic_green_inputs(self.profile)
        rep = qualify.evaluate_qualification(self.profile, plan, raw, env, env)
        for track in ("low_effort_agent", "migrations_and_high_fanout", "cold_builds", "native_game_performance"):
            self.assertIs(rep["tracks"][track]["substitutable_for_primary_gate"], False)
        with tempfile.TemporaryDirectory() as tmp:
            extra = qualify.run_low_effort_agent(self.profile, tmp, "http://127.0.0.1:11434", "qwen3.5:4b")
            self.assertEqual(extra["status"], "unavailable")
            self.assertIn("claude-haiku-5-5", extra["reason"])

        with tempfile.TemporaryDirectory() as tmp:
            d1, d2 = Path(tmp) / "base", Path(tmp) / "cand"
            qualify.write_json(d1 / "qualification.json", rep)
            rep2 = copy.deepcopy(rep)
            rep2["revision"] = "e" * 40
            qualify.write_json(d2 / "qualification.json", rep2)
            comp = qualify.compare_qualification_dirs(d1, d2)
            self.assertTrue(comp["comparable"], comp)

            rep2["hardware_software"]["before"]["cpu_model"] = "Different CPU"
            qualify.write_json(d2 / "qualification.json", rep2)
            comp_bad = qualify.compare_qualification_dirs(d1, d2)
            self.assertFalse(comp_bad["comparable"])
            self.assertTrue(any("cpu_model" in r for r in comp_bad["reasons"]))

            plan["profile_sha256"] = qualify.sha256_file(qualify.DEFAULT_PROFILE)
            # Test --evaluate on saved raw-bundle.json
            qualify.write_json(d1 / "raw-bundle.json", {
                "schema": qualify.SCHEMA, "plan": plan, "env_before": env, "env_after": env, "raw_data": raw
            })
            reeval = qualify.evaluate_saved_dir(d1, qualify.DEFAULT_PROFILE)
            self.assertEqual(reeval["decision"], "go")
            different = d1 / "different-profile.json"
            qualify.write_json(different, self.profile)
            with self.assertRaisesRegex(ValueError, "exact frozen profile"):
                qualify.evaluate_saved_dir(d1, different)

    def test_verify_native_report_rejects_stale_source_hashes(self):
        archived = qualify.ROOT / "bench/sandbox/reference/matched-report.json"
        if archived.is_file():
            doc = qualify.read_json(archived)
            mutated = copy.deepcopy(doc)
            first_key = next(iter(mutated["metadata"]["source_sha256"]))
            mutated["metadata"]["source_sha256"][first_key] = "0" * 64
            ok, reasons, summary = qualify.verify_native_report(mutated, qualify.ROOT)
            self.assertFalse(ok)
            self.assertTrue(any("differ" in r for r in reasons))
            self.assertEqual(len(summary), 8)

    def test_live_small_corpus_tier_end_to_end(self):
        bins = qualify.resolve_binaries(qualify.ROOT)
        if not bins["release_cli"].is_file() or not bins["host"].is_file():
            self.skipTest("release CLI and runtime host must be built")
        profile = copy.deepcopy(self.profile)
        profile["workloads"]["large_corpus"]["tiers"]["small"].update(
            binding_samples=3, state_pairs=1, code_local_pairs=1, fanout_pairs=1, schema_pairs=1
        )
        with tempfile.TemporaryDirectory(prefix="qualify-small-test-", dir="/var/tmp") as work:
            res = qualify.run_corpus_tier("small", profile, bins["release_cli"], bins["host"], work)
        self.assertEqual(res["status"], "ok", res)
        self.assertEqual(res["checked_source_lines"], 1041)
        self.assertEqual(res["state_size_bytes"], 296)
        self.assertEqual(len(res["candidate_warm"]["binding"]), 3)
        self.assertTrue(all(r["correct"] for r in res["candidate_warm"]["binding"]))
        self.assertTrue(res["baseline_cold"]["state"][0]["correct"], res["baseline_cold"]["state"])
        self.assertTrue(res["candidate_warm"]["state"][0]["correct"], res["candidate_warm"]["state"])
        self.assertTrue(res["baseline_cold"]["code_local"][0]["correct"], res["baseline_cold"]["code_local"])
        self.assertTrue(res["candidate_warm"]["code_local"][0]["correct"], res["candidate_warm"]["code_local"])
        self.assertEqual(
            res["baseline_cold"]["code_local"][0]["bundle_hash"],
            res["candidate_warm"]["code_local"][0]["bundle_hash"],
        )
        self.assertEqual(res["baseline_cold"]["code_local"][0]["native_timings"]["hits"], 0)
        self.assertGreater(res["candidate_warm"]["code_local"][0]["native_timings"]["hits"], 0)
        self.assertGreater(res["candidate_warm"]["code_local"][0]["native_timings"]["misses"], 0)
        self.assertTrue(res["candidate_warm"]["code_fanout"][0]["correct"], res["candidate_warm"]["code_fanout"])
        self.assertTrue(res["candidate_warm"]["schema"][0]["correct"], res["candidate_warm"]["schema"])
        for ctrl in ("stale_patch", "stale_nav", "restart_incarnation", "lost_inputs_detection"):
            self.assertTrue(res["live_controls"][ctrl]["ok"], (ctrl, res["live_controls"]))


if __name__ == "__main__":
    unittest.main()
