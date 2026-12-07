import json
from pathlib import Path
import unittest

from report import Invalid, validate
from steady.steady import guard_row


class ReportValidation(unittest.TestCase):
    def setUp(self):
        self.doc = json.loads(Path(__file__).with_name("reference-run.json").read_text())
        # Synthetic guard samples: the saved run predates separate wall and CPU timings.
        self.conditions = dict(cpu=5, model="Intel(R) Core(TM) Ultra 7 255H", arch="x86_64", os="Linux",
                               ac_online="1", driver="intel_pstate", governor="powersave", epp="performance",
                               operator_confirmed=True)
        self.batch = dict(abi_version=1, calls=1000000, ns_per_call=[60] * 9, wall_ns_per_call=[80] * 9,
                          khz=[0] * 9, user_cycles=[None] * 9)
        self.doc["guard"] = [guard_row(g["compiler"], self.batch, self.conditions) for g in self.doc["guard"]]
        self.guard = self.doc["guard"][0]
        # The saved run predates scoping the code-only submit budget to states up to 1 MiB.
        for row in self.doc["patch_latency"]:
            if row["state"] == "100MiB":
                row["budget_submit_to_commit_ms"] = row["within_budget"] = None

    def test_complete_even_when_over_budget(self):
        validate(self.doc, "full")
        self.doc["mode"] = "quick"
        self.doc["guard"] = [guard_row(g["compiler"], dict(self.batch, calls=200000), self.conditions)
                             for g in self.doc["guard"]]
        for key in ("pause", "snapshot_clone", "patch_latency", "checkpoint"):
            self.doc[key] = [row for row in self.doc[key] if row["state"] != "100MiB"]
        validate(self.doc, "quick")

    def test_full_requires_each_large_pause(self):
        rows = self.doc["pause"]
        for row in [r for r in rows if r["state"] == "100MiB"]:
            with self.subTest(case=row["case"]):
                rows.remove(row)
                with self.assertRaisesRegex(Invalid, row["case"] + "/100MiB"):
                    validate(self.doc, "full")
                rows.append(row)

    def test_eval_requires_both_statistics_in_ms(self):
        ev = self.doc["eval"]
        for key in ("host_roundtrip_ms", "cli_roundtrip_ms"):
            stats = ev.pop(key)
            with self.assertRaisesRegex(Invalid, key):
                validate(self.doc, "full")
            ev[key] = stats
            for stat in ("median", "p95"):
                value = stats.pop(stat)
                with self.assertRaisesRegex(Invalid, key + ": missing " + stat):
                    validate(self.doc, "full")
                stats[stat] = value

    def test_guard_requires_current_measurements(self):
        for key in ("wall_ns_per_call", "budget_basis", "reference", "calls_per_sample"):
            value = self.guard.pop(key)
            with self.assertRaisesRegex(Invalid, "missing " + key):
                validate(self.doc, "full")
            self.guard[key] = value

    def test_guard_scores_only_median_thread_time(self):
        for khz in ([0] * 9, [5100000] * 9, [1800000, 5100000, 2800000] * 3):
            for ns, verdict in ((50, True), (50.000001, False)):
                batch = dict(self.batch, khz=khz, ns_per_call=[ns] * 5 + [70] * 4)
                self.assertIs(guard_row("gcc 16.2.1", batch, self.conditions)["within_budget"], verdict)
                self.assertIsNone(guard_row("gcc 16.2.1", batch, dict(self.conditions, ac_online="0"))["within_budget"])
        counter = dict(cycles=200000000, enabled_ns=60000000, running_ns=30000000)
        row = guard_row("gcc 16.2.1", dict(self.batch, user_cycles=[counter] * 9), self.conditions)
        self.assertIs(row["within_budget"], False)
        self.assertAlmostEqual(row["effective_mhz_estimate"][0], 400000 / 60)

    def test_guard_reference_toolchain(self):
        for compiler, expected in (
            ("gcc 16.2.1", True), ("gcc 16.2.2", True),
            ("clang 23.1.3", True), ("clang 23.1.5", True),
            ("gcc 16.3.1", False), ("gcc 17.2.1", False),
            ("clang 23.2.5", False), ("clang 24.1.5", False),
            ("clang 23.1", False), ("clang 23.1.5git", False), ("other 23.1.5", False),
        ):
            with self.subTest(compiler=compiler):
                row = guard_row(compiler, self.batch, self.conditions)
                self.assertEqual(row["compiler"], compiler)
                self.assertIs(row["reference"], expected)
                self.assertEqual(row["budget_ns"], 50 if expected else None)
                self.assertIs(row["within_budget"], False if expected else None)

    def test_guard_reference_requires_conditions_and_full_batch(self):
        conditions = (
            dict(operator_confirmed=False), dict(cpu=6), dict(model="other"),
            dict(arch="aarch64"), dict(os="other"), dict(ac_online="0"),
            dict(driver="other"), dict(governor="other"), dict(epp="other"),
        )
        for changes in conditions:
            with self.subTest(changes=changes):
                row = guard_row("clang 23.1.5", self.batch, dict(self.conditions, **changes))
                self.assertIs(row["reference"], False)
                self.assertIsNone(row["within_budget"])
        batches = (
            dict(abi_version=2), dict(calls=200000), dict(ns_per_call=[60] * 8),
        )
        for changes in batches:
            with self.subTest(changes=changes):
                row = guard_row("clang 23.1.5", dict(self.batch, **changes), self.conditions)
                self.assertIs(row["reference"], False)
                self.assertIsNone(row["within_budget"])
        row = guard_row("clang 23.1.5", self.batch,
                        dict(self.conditions, driver=None, governor=None, epp=None))
        self.assertIs(row["reference"], True)

    def test_nonfinite_samples_do_not_count_as_measurements(self):
        for value in (float("nan"), float("inf"), -float("inf")):
            with self.subTest(value=value), self.assertRaisesRegex(Invalid, "finite"):
                self.doc["eval"]["cli_roundtrip_ms"]["p95"] = value
                validate(self.doc, "full")

    def test_scored_rows_cannot_claim_the_opposite_verdict(self):
        for section in ("steady_state", "guard", "patch_latency", "pause"):
            row = next(r for r in self.doc[section] if r["within_budget"] is not None)
            row["within_budget"] = not row["within_budget"]
            with self.subTest(section=section), self.assertRaisesRegex(Invalid, "contradicts"):
                validate(self.doc, "full")
            row["within_budget"] = not row["within_budget"]

    def test_scored_rows_require_a_boolean_verdict(self):
        for section in ("steady_state", "guard", "patch_latency", "pause"):
            row = next(r for r in self.doc[section] if r["within_budget"] is not None)
            original = row["within_budget"]
            for value in ("false", 0, None):
                with self.subTest(section=section, value=value):
                    row["within_budget"] = value
                    with self.assertRaisesRegex(Invalid, "within_budget"):
                        validate(self.doc, "full")
            row["within_budget"] = original

    def test_unscored_rows_cannot_claim_a_verdict(self):
        for section in ("patch_latency", "pause"):
            row = next(r for r in self.doc[section] if r["within_budget"] is None)
            with self.subTest(section=section):
                row["within_budget"] = True
                with self.assertRaisesRegex(Invalid, "within_budget"):
                    validate(self.doc, "full")
            row["within_budget"] = None

    def test_latency_requires_measured_cli_time_and_scored_budget(self):
        row = next(r for r in self.doc["patch_latency"] if r["kind"] == "code_only")
        for key in ("cli_patch_ms_median", "budget_submit_to_commit_ms"):
            with self.subTest(key=key):
                value = row.pop(key)
                with self.assertRaisesRegex(Invalid, key):
                    validate(self.doc, "full")
                row[key] = value

    def test_latency_scores_code_only_budget_up_to_1mib(self):
        for row in self.doc["patch_latency"]:
            scored = row["kind"] == "code_only" and row["state"] in ("1KiB", "1MiB")
            self.assertEqual(row["within_budget"] is not None, scored)
        row = next(r for r in self.doc["patch_latency"] if r["kind"] == "code_only" and r["state"] == "100MiB")
        row["budget_submit_to_commit_ms"], row["within_budget"] = 5.0, False
        with self.assertRaisesRegex(Invalid, "code_only/100MiB"):
            validate(self.doc, "full")


if __name__ == "__main__":
    unittest.main()
