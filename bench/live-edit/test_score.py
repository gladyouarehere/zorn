"""Contract tests for the scorer. The report fixtures use synthetic clocks and evidence."""

import hashlib
import json
import subprocess
import sys
import unittest
from pathlib import Path

from score import BINDING_BUDGET_NS, InvalidReport, decode, distribution, score

HERE = Path(__file__).resolve().parent
FIXTURES = HERE / "fixtures"
PLAN = FIXTURES / "plan.json"
TRACE = FIXTURES / "trace.json"
MS = 1_000_000


class ScoreTests(unittest.TestCase):
    def setUp(self):
        self.plan = PLAN.read_bytes()
        self.trace = decode(TRACE.read_bytes())
        self.samples = {sample["id"]: sample for sample in self.trace["samples"]}

    def refreeze(self, plan):
        self.plan = json.dumps(plan).encode()
        self.trace["plan_sha256"] = hashlib.sha256(self.plan).hexdigest()

    def group(self, report, row, task_class):
        return next(item["groups"][task_class] for item in report["rows"] if item["id"] == row)

    def verdict(self, report, trial_id):
        return next(sample for row in report["rows"] for group in row["groups"].values()
                    for sample in group["samples"] if sample["id"] == trial_id)

    def test_primary_uses_every_eligible_trial_and_keeps_classes_apart(self):
        report = score(self.plan, self.trace)
        self.assertTrue(report["accepted"])
        state = self.group(report, "structured-warm", "state")["summary"]
        self.assertEqual((state["trials"], state["eligible"], state["successful"]), (3, 2, 1))
        self.assertEqual((state["within_1000ms"], state["score"]), (1, 0.5))
        self.assertEqual(state["outcomes"], {"ok": 1, "timeout": 1, "refused": 1})
        self.assertEqual(state["controls_passed"], 1)
        self.assertEqual(state["latency_ns"]["max"], 1000 * MS)
        self.assertEqual(state["metrics"]["dropped_inputs"]["total"], 1)
        self.assertEqual(state["metrics"]["stalls"]["total"], 2)
        self.assertEqual(state["metrics"]["index_update_ns"]["max"], 12 * MS)
        self.assertEqual(state["binding_ns"]["count"], 2)
        self.assertTrue(state["warm_binding_budget_met"])
        self.assertEqual(self.verdict(report, "miss")["outcome"], "timeout")
        code = self.group(report, "structured-warm", "code")["summary"]
        self.assertEqual((code["eligible"], code["success_rate"], code["score"]), (1, 1, 0))
        self.assertEqual(code["ambiguity_rate"], 0.5)
        self.assertEqual(code["latency_ns"]["p95"], 1060 * MS)

    def test_schedule_and_agent_time_remain_in_latency(self):
        report = score(self.plan, self.trace)
        schema = self.group(report, "agent-cold", "schema")["summary"]
        verdict = self.verdict(report, "new-note")
        self.assertEqual(verdict["scheduled_ns"], 250 * MS)
        self.assertEqual(schema["scheduled_delay_ns"]["max"], 300 * MS)
        self.assertEqual(verdict["observer_lag_ns"], 3 * MS)
        self.assertEqual(verdict["latency_ns"], 805 * MS)
        self.assertEqual(schema["stages_ns"]["built"]["p95"], 450 * MS)
        self.assertEqual(schema["metrics"]["agent_elapsed_ns"]["total"], 300 * MS)
        self.assertIsNone(schema["metrics"]["agent_wait_ns"]["total"])
        self.assertIsNone(schema["warm_binding_budget_met"])

    def test_apply_latency_starts_at_submission_and_excludes_agent_time(self):
        report = score(self.plan, self.trace)
        agent = self.verdict(report, "new-note")
        self.assertEqual(agent["latency_ns"], 805 * MS)
        self.assertEqual(agent["apply_latency_ns"], 505 * MS)
        self.assertTrue(agent["apply_within_1000ms"])
        late = self.verdict(report, "slow-rule")
        self.assertFalse(late["within_1000ms"])
        self.assertEqual(late["apply_latency_ns"], 760 * MS)
        self.assertTrue(late["apply_within_1000ms"])
        miss = self.verdict(report, "miss")
        self.assertIsNone(miss["apply_latency_ns"])
        self.assertFalse(miss["apply_within_1000ms"])
        code = self.group(report, "structured-warm", "code")["summary"]
        self.assertEqual((code["within_1000ms"], code["apply_within_1000ms"], code["apply_score"]), (0, 1, 1))
        self.assertEqual(code["apply_latency_ns"]["max"], 760 * MS)

    def test_scheduled_effect_cannot_precede_trigger(self):
        sample = self.samples["new-note"]
        sample["watch"]["readings"][1]["presented_ns"] = sample["watch"]["triggered_ns"] - 1
        verdict = self.verdict(score(self.plan, self.trace), "new-note")
        self.assertIn("effect_order", verdict["reasons"])
        self.assertFalse(verdict["success"])

    def test_warm_target_budget_is_strict(self):
        sample = self.samples["wall"]
        sample["binding"]["at_ns"] = sample["request_ns"] + BINDING_BUDGET_NS
        state = self.group(score(self.plan, self.trace), "structured-warm", "state")["summary"]
        self.assertFalse(state["warm_binding_budget_met"])

    def test_matched_throughput_has_separate_engine_rows_and_checks_output(self):
        report = score(self.plan, self.trace)
        zorn = self.group(report, "game-zorn", "throughput")["summary"]
        native = self.group(report, "game-c", "throughput")["summary"]
        self.assertEqual(zorn["units_per_second"]["p50"], 1000)
        self.assertEqual(native["units_per_second"]["p50"], 2000)
        self.assertNotIn("score", native)
        self.samples["ticks-c"]["units"] -= 1
        bad = score(self.plan, self.trace)
        self.assertFalse(bad["accepted"])
        self.assertIn("wrong_workload_output", self.verdict(bad, "ticks-c")["reasons"])

    def test_throughput_requires_same_seed_and_workload(self):
        plan = decode(self.plan)
        plan["trials"][-1]["seed"] += 1
        self.refreeze(plan)
        with self.assertRaisesRegex(InvalidReport, "seed"):
            score(self.plan, self.trace)

    def test_index_conditions_keep_separate_rows(self):
        plan = decode(self.plan)
        for index, trial_id in (("none", "miss"), ("post_edit", "slow-rule")):
            plan["rows"].append(dict(plan["rows"][0], id=index, index=index))
            next(trial for trial in plan["trials"] if trial["id"] == trial_id)["row"] = index
        self.refreeze(plan)
        report = score(self.plan, self.trace)
        self.assertEqual(self.group(report, "structured-warm", "state")["summary"]["score"], 1)
        self.assertEqual(self.group(report, "none", "state")["summary"]["score"], 0)
        self.assertIsNone(self.group(report, "post_edit", "code")["summary"]["warm_binding_budget_met"])

    def test_wrong_scope_and_edit_class_cannot_pass_even_with_correct_pixels(self):
        sample = self.samples["wall"]
        sample["binding"]["scope"] = "scene/shared-material/fill"
        sample["watch"]["edits"][0]["class"] = "code"
        report = score(self.plan, self.trace)
        self.assertFalse(report["accepted"])
        verdict = self.verdict(report, "wall")
        self.assertFalse(verdict["success"])
        self.assertIn("wrong_scope", verdict["reasons"])
        self.assertIn("wrong_edit_class", verdict["reasons"])
        self.assertIsNone(verdict["binding_ns"])

    def test_restarted_window_cannot_pass(self):
        watch = self.samples["wall"]["watch"]
        watch["readings"][1]["session"] = "window-from-another-launch"
        report = score(self.plan, self.trace)
        self.assertFalse(report["accepted"])
        self.assertIn("restart", self.verdict(report, "wall")["reasons"])

    def test_false_visible_ack_rejected_with_or_without_later_correct_pixels(self):
        sample = self.samples["wall"]
        sample["visible_ack_ns"] = sample["stages"]["committed"]
        for has_effect in (True, False):
            with self.subTest(has_effect=has_effect):
                if not has_effect:
                    readings = sample["watch"]["readings"]
                    readings.pop(1)
                    readings[-1]["sha256"] = readings[0]["sha256"]
                report = score(self.plan, self.trace)
                self.assertFalse(report["accepted"])
                self.assertIn("false_visible_ack", self.verdict(report, "wall")["reasons"])

    def test_lost_runner_reply_retains_independently_proved_effect(self):
        sample = self.samples["wall"]
        sample["outcome"] = "error"
        sample["finished_ns"] = sample["binding"]["at_ns"]
        verdict = self.verdict(score(self.plan, self.trace), "wall")
        self.assertEqual(verdict["outcome"], "error")
        self.assertTrue(verdict["within_1000ms"])

    def test_polling_has_unknown_lag_and_uses_capture_time(self):
        self.samples["wall"]["watch"]["readings"][1]["presented_ns"] = None
        verdict = self.verdict(score(self.plan, self.trace), "wall")
        self.assertTrue(verdict["within_1000ms"])
        self.assertIsNone(verdict["observer_lag_ns"])

    def test_failed_control_catches_transient_output_and_protected_changes(self):
        watch = self.samples["lookalikes"]["watch"]
        changed = dict(watch["readings"][-1], observed_ns=self.samples["lookalikes"]["finished_ns"],
                       sha256="1" * 64)
        watch["readings"].insert(1, changed)
        self.samples["stale"]["watch"]["protected_changes"] = 1
        report = score(self.plan, self.trace)
        self.assertFalse(report["accepted"])
        for trial_id in ("lookalikes", "stale"):
            with self.subTest(trial=trial_id):
                self.assertIn("failed_control_change", self.verdict(report, trial_id)["reasons"])

    def test_independent_mutation_receipt_is_required(self):
        self.samples["wall"]["watch"]["edits"] = []
        verdict = self.verdict(score(self.plan, self.trace), "wall")
        self.assertIn("commit_evidence_mismatch", verdict["reasons"])

    def test_missing_samples_do_not_change_the_denominator(self):
        missing = decode((FIXTURES / "missing-samples.json").read_bytes())
        with self.assertRaisesRegex(InvalidReport, r"missing .*miss"):
            score(self.plan, missing)
        self.samples["wall"]["watch"]["readings"].pop()
        with self.assertRaisesRegex(InvalidReport, "missing baseline or terminal reading"):
            score(self.plan, self.trace)

    def test_evidence_is_tied_to_frozen_request_plan_and_clock(self):
        with self.assertRaisesRegex(InvalidReport, "frozen plan"):
            score(self.plan + b"\n", self.trace)
        self.samples["wall"]["request_sha256"] = "1" * 64
        with self.assertRaisesRegex(InvalidReport, "request differs"):
            score(self.plan, self.trace)
        self.trace["clock"]["domain"] = "other-boot"
        with self.assertRaisesRegex(InvalidReport, "clock domain"):
            score(self.plan, self.trace)

    def test_metrics_and_stage_samples_cannot_be_omitted(self):
        del self.samples["miss"]["metrics"]["bytes_read"]
        with self.assertRaisesRegex(InvalidReport, "bytes_read"):
            score(self.plan, self.trace)
        self.samples["miss"]["metrics"]["bytes_read"] = 0
        self.samples["wall"]["stages"]["verified"] = None
        with self.assertRaisesRegex(InvalidReport, "predecessor"):
            score(self.plan, self.trace)

    def test_distributions_use_nearest_rank_and_preserve_missing_values(self):
        self.assertEqual(distribution(range(1, 101)), {"count": 100, "p50": 50, "p95": 95,
                                                        "p99": 99, "max": 100})
        self.assertEqual(distribution([None]), {"count": 0, "p50": None, "p95": None,
                                                "p99": None, "max": None})

    def test_cli_valid_and_missing_reports(self):
        for name, code in (("trace.json", 0), ("missing-samples.json", 2)):
            with self.subTest(fixture=name):
                result = subprocess.run([sys.executable, str(HERE / "score.py"), str(PLAN),
                                         str(FIXTURES / name)], capture_output=True, check=False)
                self.assertEqual(result.returncode, code)
                self.assertEqual(json.loads(result.stdout)["accepted"], code == 0)


if __name__ == "__main__":
    unittest.main()
