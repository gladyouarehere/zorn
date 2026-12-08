import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from report import Invalid, validate
from steady import focus
from steady.steady import guard_row


class FocusComparison(unittest.TestCase):
    def report(self, pairs, workload="arrays"):
        return {"format": "zorn.focus/v1", "setup": {"workload": workload}, "result": 1, "result_final": 2,
                "pairs_ns_per_step": pairs, "summary": focus.summarize(pairs)}

    def test_only_a_clear_gain_with_a_stable_c_control_advances(self):
        baseline = self.report([[200, 100]] * focus.PAIRS)
        for checked, control, decision in [(170, 100, "advance"), (195, 100, "hold"),
                                           (200, 125, "hold"), (170, 110, "hold")]:
            with self.subTest(checked=checked, control=control):
                result = focus.compare(baseline, self.report([[checked, control]] * focus.PAIRS))
                self.assertEqual(result["decision"], decision)
        noisy = self.report([[170, 100]] * (focus.PAIRS - 1) + [[204, 100]])
        self.assertEqual(focus.compare(baseline, noisy)["decision"], "hold")
        with self.assertRaisesRegex(ValueError, "setup"):
            focus.compare(baseline, self.report([[100, 100]] * focus.PAIRS, "calls"))

    def test_wrong_oracle_and_diverging_end_state_invalidate_the_pair(self):
        state = {"result": focus.steady.EXPECTED["arrays"], "result_final": 7}
        for checked, reference in [(dict(state, result=0), dict(state, result=0)),
                                   (dict(state, result_final=8), state)]:
            with self.subTest(checked=checked), self.assertRaisesRegex(ValueError, "checksum"):
                focus.check_pair("arrays", checked, reference)


class ReportValidation(unittest.TestCase):
    def setUp(self):
        self.doc = json.loads(Path(__file__).with_name("reference-run.json").read_text())
        self.doc["cli_build_profile"] = "unknown"  # The saved run predates this metadata.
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

    def test_cli_build_profile_is_required_and_recognized(self):
        for profile in ("debug", "release", "unknown"):
            self.doc["cli_build_profile"] = profile
            validate(self.doc, "full")
        for profile in (None, "optimized", ""):
            self.doc["cli_build_profile"] = profile
            with self.subTest(profile=profile), self.assertRaisesRegex(Invalid, "cli_build_profile"):
                validate(self.doc, "full")
        del self.doc["cli_build_profile"]
        with self.assertRaisesRegex(Invalid, "cli_build_profile"):
            validate(self.doc, "full")

    def test_runner_selects_and_reports_the_cli_profile(self):
        # Exercise the real shell runner and report merger without timing workloads in unit tests.
        # The fake producers record the executable they received and return valid measurements.
        for quick, override in ((True, False), (False, False), (True, True), (False, True)):
            with self.subTest(quick=quick, override=override), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                bench = root / "bench"
                (bench / "steady").mkdir(parents=True)
                (bench / "latency").mkdir()
                for name in ("run.sh", "report.py"):
                    shutil.copy2(Path(__file__).with_name(name), bench / name)

                doc = json.loads(json.dumps(self.doc))
                if quick:
                    for key in ("pause", "snapshot_clone", "patch_latency", "checkpoint"):
                        doc[key] = [row for row in doc[key] if row["state"] != "100MiB"]
                    for row in doc["guard"]:
                        row["reference"], row["budget_ns"], row["within_budget"] = False, None, None
                steady_keys = ("steady_state", "guard", "snapshot_clone")
                latency_keys = ("patch_latency", "pause", "eval", "checkpoint")
                for name, keys in (("steady", steady_keys), ("latency", latency_keys)):
                    (root / (name + ".json")).write_text(json.dumps({key: doc[key] for key in keys}))

                producer = '''import json, os, sys
from pathlib import Path
with open(os.environ["BENCH_TRACE"], "a") as trace:
    trace.write(json.dumps([os.environ["BENCH_PART"], sys.argv[sys.argv.index("--zorn") + 1]]) + "\\n")
print(Path(os.environ["BENCH_FIXTURE"]).read_text())
'''
                # The two producers have distinct fixture and trace labels.
                for name, target in (("steady", bench / "steady/steady.py"),
                                     ("latency", root / "latency_stub")):
                    target.write_text("#!" + sys.executable + "\n" +
                                      'import os\nos.environ["BENCH_PART"] = ' + repr(name) + "\n" +
                                      'os.environ["BENCH_FIXTURE"] = ' + repr(str(root / (name + ".json"))) + "\n" +
                                      producer)
                    target.chmod(0o755)

                cargo = root / "cargo"
                cargo.write_text("#!" + sys.executable + '''
import json, os, shutil, sys
from pathlib import Path
with open(os.environ["BENCH_TRACE"], "a") as trace:
    trace.write(json.dumps(["cargo", *sys.argv[1:]]) + "\\n")
profile = "release" if "--release" in sys.argv else "debug"
out = Path(os.environ["CARGO_TARGET_DIR"]) / profile
out.mkdir(parents=True, exist_ok=True)
if "--bin" in sys.argv:
    cli = out / "zorn"
    cli.write_text("#!/bin/sh\\nexit 0\\n")
    cli.chmod(0o755)
shutil.copy2(os.environ["BENCH_LATENCY_STUB"], out / "zorn-bench-latency")
''')
                cargo.chmod(0o755)
                host = root / "host"
                host.write_text("#!/bin/sh\nexit 0\n")
                host.chmod(0o755)
                debug_cli = root / "compiler/target/debug/zorn"
                debug_cli.parent.mkdir(parents=True)
                debug_cli.write_text("#!/bin/sh\nexit 0\n")
                debug_cli.chmod(0o755)
                custom_cli = root / "custom cli"
                custom_cli.write_text("#!/bin/sh\nexit 0\n")
                custom_cli.chmod(0o755)
                env = dict(os.environ, CARGO=str(cargo), ZORN_HOST=str(host),
                           BENCH_BUILD=str(root / "build"), BENCH_TRACE=str(root / "trace"),
                           BENCH_LATENCY_STUB=str(root / "latency_stub"))
                env.pop("ZORN", None)
                if override:
                    env["ZORN"] = str(custom_cli)
                run = subprocess.run([str(bench / "run.sh"), *(["--quick"] if quick else []), "--json"],
                                     env=env, text=True, capture_output=True, check=True)
                result = json.loads(run.stdout)
                expected_profile = "unknown" if override else ("debug" if quick else "release")
                expected_cli = custom_cli if override else root / "compiler/target" / expected_profile / "zorn"
                self.assertEqual(result["cli_build_profile"], expected_profile)
                saved = root / "report.json"
                saved.write_text(run.stdout)
                rendered = subprocess.run([sys.executable, "-I", str(bench / "report.py"), "--format", "json",
                                           "--mode", "quick" if quick else "full", str(saved)],
                                          text=True, capture_output=True, check=True)
                self.assertEqual(json.loads(rendered.stdout)["cli_build_profile"], expected_profile)
                trace = [json.loads(line) for line in (root / "trace").read_text().splitlines()]
                self.assertEqual([entry for entry in trace if entry[0] in ("steady", "latency")],
                                 [["steady", str(expected_cli)], ["latency", str(expected_cli)]])
                cli_builds = [entry for entry in trace if entry[0] == "cargo" and "--bin" in entry]
                self.assertEqual(len(cli_builds), int(not quick and not override))
                if cli_builds:
                    self.assertIn("--release", cli_builds[0])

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
