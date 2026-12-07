"""Regression cases for benchmark history and capture provenance."""

import json
from pathlib import Path
import tempfile
import unittest

import history

HERE = Path(__file__).resolve().parent
ENV = {"arch": "x86_64", "cohort": "lab", "cpu_model": "sample processor", "toolchain": "container-v1"}


def capture(revision, run, value, env=ENV, metric="cli_startup_p95_ms", **details):
    doc = {"observed": {metric: value}, "dataset": {"bytes": 128}, **details}
    return history.normalize("linux-application", doc, revision, f"{revision}-{run}",
                             f"2026-01-{'01' if revision == 'base' else '02'}T00:{run:02d}:00Z", env)


class HistoryTests(unittest.TestCase):
    def test_existing_reports(self):
        def read(name):
            return json.loads((HERE / name).read_bytes())

        steady = read("reference-run.json")
        examples = [
            ("steady", steady, steady["machine"]["commit"]),
            ("latency", steady, steady["machine"]["commit"]),
            ("linux-application", read("linux-application-reference.json"), None),
            ("compiler-scaling", read("check-scaling-reference.json"), "audit"),
            ("cross-language", read("cross-language/reference-run.json"), None),
        ]
        for suite, doc, revision in examples:
            with self.subTest(suite=suite):
                revision = revision or doc.get("project_revision") or doc["machine"]["revision"]
                result = history.normalize(suite, doc, revision, suite, "2026-01-01T00:00:00Z", {})
                self.assertGreater(len(result["measurements"]), 3)
        rows = history.compare([capture("base", i, x) for i, x in enumerate(range(8, 16))], None, .05)
        self.assertEqual(rows[0]["status"], "no baseline")

    def test_current_scaling_and_swept_awfy(self):
        doc = {"schema": "agentlang.compiler-scaling/v1", "rounds": 5, "warmup": 1,
               "cases": [{"loc": 500, "module_count": 3, "source_sha256": "source",
                          "stages": {"full-build-agentlang": {"median_ms": 100, "p95_ms": 120,
                                                             "peak_rss_kib": 700, "lines_per_second": 5000}}}]}
        values = list(history.scaling(doc))
        self.assertEqual([x[1] for x in values], ["ms", "ms", "KiB", "lines/s"])
        sweep = {"workloads": {"permute": {"points": [
            {"size": 6, "expected": 8660, "median_ns": {"Go": 123}},
            {"size": 7, "expected": 60621, "median_ns": {"Go": 456}},
        ]}}}
        self.assertEqual(list(history.cross_language(sweep))[1], (("permute", 7, 60621, "Go"), "ns/invocation", 456))

    def test_tied_rank_test_and_direction(self):
        self.assertEqual(history.mann_whitney([3] * 8, [3] * 8, True), 1)
        self.assertAlmostEqual(history.mann_whitney([3] * 8, [4] * 8, True), 1 / 12870)
        self.assertAlmostEqual(history.mann_whitney([4] * 8, [3] * 8, False), 1 / 12870)
        self.assertEqual(history.mann_whitney([4] * 8, [3] * 8, True), 1)
        self.assertAlmostEqual(history.mann_whitney([3] * 8, [4] * 9, True), 1 / 24310)

    def test_alert_needs_effect_consistency_and_multiple_runs(self):
        base = [capture("base", i, value) for i, value in enumerate([99, 100, 101, 100, 99, 100, 101, 100])]
        for values, expected in [
            ([120] * 8, "regression"),
            ([103] * 8, "within threshold"),
            ([100] * 7 + [300], "within threshold"),
            ([115, 115, 115, 115, 115, 87, 100, 101], "inconclusive"),
            ([120] * 7, "insufficient data"),
        ]:
            with self.subTest(values=values):
                current = [capture("head", i, value) for i, value in enumerate(values)]
                row, = history.compare([*base, *current], "head", .05)
                self.assertEqual(row["status"], expected)
        rate = "server_throughput_median_requests_s"
        rows = [capture("base", i, 100, metric=rate) for i in range(8)]
        rows += [capture("head", i, 90, metric=rate) for i in range(8)]
        self.assertEqual(history.compare(rows, "head", .05)[0]["status"], "regression")

    def test_cross_architecture_and_dirty_runs_are_separate(self):
        base = [capture("base", i, 100) for i in range(8)]
        other = [capture("head", i, 250, {**ENV, "arch": "arm64"}) for i in range(8)]
        rows = history.compare([*base, *other], None, .05)
        self.assertEqual([(r["arch"], r["status"]) for r in rows],
                         [("aarch64", "no baseline"), ("x86_64", "no baseline")])
        dirty = capture("head", 0, 250, machine={"worktree_dirty": True})
        self.assertEqual(history.compare([*base, dirty], "head", .05)[0]["status"], "unqualified environment")

    def test_holm_adjustment(self):
        rows = [{"p": .03}, {"p": .01}, {"p": .04}, {"p": .001}]
        history.adjust_p_values(rows)
        self.assertEqual([x["p_adjusted"] for x in rows], [.06, .03, .06, .004])

    def test_arch_disagreement_and_nonfinite_observation_fail(self):
        with self.assertRaisesRegex(ValueError, "architecture"):
            capture("head", 0, 100, machine={"arch": "aarch64"})
        with self.assertRaisesRegex(ValueError, "invalid measurement"):
            capture("head", 0, float("nan"))
        with self.assertRaisesRegex(ValueError, "instrumented"):
            capture("head", 0, 100, instrumentation="ubsan")

    def test_archives_are_deduplicated_and_conflicts_fail(self):
        initial = capture("base", 0, 100)
        with tempfile.TemporaryDirectory() as directory:
            first, second = [Path(directory, f"{i}.json") for i in range(2)]
            history.write_json(first, initial)
            history.write_json(second, {"schema": history.HISTORY, "captures": [initial]})
            self.assertEqual(len(history.read_captures([first, second])), 1)
            history.write_json(second, capture("base", 0, 101))
            with self.assertRaisesRegex(ValueError, "conflicting capture"):
                history.read_captures([first, second])


if __name__ == "__main__":
    unittest.main()
