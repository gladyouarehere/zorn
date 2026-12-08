"""Columnar query oracle, result checks and cross-language ports."""
from itertools import groupby
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
columnar_dir = str(HERE / "columnar")
sys.path.insert(0, columnar_dir)
import columnar_bench
sys.path.remove(columnar_dir)

oracle = columnar_bench.oracle

PINNED = {
    1: {"filter": (0, 0, 0), "aggregate": (1, 456773, 3034775345), "join": (1, 7308368, 1068557926)},
    100: {"filter": (19, 85956458, 1950594117), "aggregate": (100, 452435566, 3655638619),
          "join": (75, 4236070387, 946182939)},
    1000: {"filter": (148, 658946806, 3262202553), "aggregate": (996, 4826607854, 4006499935),
           "join": (802, 51665200270, 4277075278)},
}


def output(mode, count, total, digest, iterations=2, elapsed=5):
    return json.dumps({"rows": 1000, "mode": mode, "generate_ns": 7, "elapsed_ns": [elapsed] * iterations,
                       "counts": [count] * iterations, "totals": [total] * iterations,
                       "digests": [digest] * iterations})


def process(stdout, stderr="__ZORN_PEAK_RSS_KIB__=1\n"):
    return subprocess.CompletedProcess([], 0, stdout=stdout, stderr=stderr)


class ColumnarOracleTests(unittest.TestCase):
    def test_oracle_does_not_reuse_another_suite_module(self):
        other = object()
        with mock.patch.dict(sys.modules, {"oracle": other}):
            loaded = columnar_bench.load_oracle()
            self.assertEqual(loaded.solve(1)["join"]["count"], 1)
            self.assertIs(sys.modules["oracle"], other)

    def test_pinned_results(self):
        for rows, modes in PINNED.items():
            result = oracle.solve(rows)
            for mode, (count, total, digest) in modes.items():
                self.assertEqual(result[mode], {"count": count, "total": total, "digest": digest}, (rows, mode))

    def test_generator_and_keys(self):
        draw = oracle.generator()
        self.assertEqual([next(draw) for _ in range(3)], [723471715, 2497366906, 2064144800])
        keys = {oracle.dimension_key(j) for j in range(1 << 16)}
        self.assertEqual(len(keys), 1 << 16)
        self.assertTrue(all(key < (1 << 31) for key in keys))
        self.assertEqual(oracle.fold(oracle.FNV_BASIS, 0), (oracle.FNV_BASIS * oracle.FNV_PRIME) & oracle.MASK)
        with self.assertRaises(ValueError):
            oracle.solve(0)

    def test_queries_against_brute_force(self):
        rows = 1000
        dimension, facts = oracle.table(rows)
        facts = list(facts)
        self.assertEqual(len(dimension), 125)
        revenue = [price * (100 - discount) for _, _, _, price, discount, _ in facts]
        result = oracle.solve(rows)
        chosen = [i for i, (_, _, q, _, d, t) in enumerate(facts) if 365 <= t < 1460 and 2 <= d <= 8 and q < 30]
        self.assertEqual(result["filter"]["count"], len(chosen))
        self.assertEqual(result["filter"]["total"], sum(revenue[i] for i in chosen))
        self.assertEqual(result["filter"]["digest"],
                         sum(oracle.fold(oracle.FNV_BASIS, i, revenue[i]) for i in chosen) & oracle.MASK)
        ordered = sorted(range(rows), key=lambda i: facts[i][1])
        digest = total = groups = 0
        for key, members in groupby(ordered, key=lambda i: facts[i][1]):
            members = list(members)
            prices = [facts[i][3] for i in members]
            revenues = sum(revenue[i] for i in members)
            groups += 1
            total += revenues
            digest += oracle.fold(oracle.FNV_BASIS, key, len(members), sum(facts[i][2] for i in members),
                                  revenues & oracle.MASK, revenues >> 32, min(prices), max(prices))
        self.assertEqual(result["aggregate"], {"count": groups, "total": total, "digest": digest & oracle.MASK})
        pairs = [(i, j) for i, fact in enumerate(facts) for j, (key, _) in enumerate(dimension) if key == fact[0]]
        self.assertEqual(result["join"]["count"], len(pairs))
        self.assertEqual(result["join"]["total"], sum(revenue[i] * (dimension[j][1] + 1) for i, j in pairs))
        self.assertEqual(result["join"]["digest"],
                         sum(oracle.fold(oracle.FNV_BASIS, i, j, dimension[j][1]) for i, j in pairs) & oracle.MASK)
        self.assertGreater(len(pairs), rows * 7 // 10)
        self.assertLess(len(pairs), rows * 9 // 10)


class ColumnarSampleTests(unittest.TestCase):
    expected = {"count": 3, "total": 40, "digest": 9}

    def run_sample(self, stdout, stderr="__ZORN_PEAK_RSS_KIB__=1\n", counters=False, iterations=2):
        with mock.patch.object(columnar_bench.subprocess, "run", return_value=process(stdout, stderr)):
            return columnar_bench.sample(["fake"], "launcher", counters, 1000, "join", 1, iterations, self.expected)

    def test_accepts_matching_iterations(self):
        result = self.run_sample(output("join", 3, 40, 9))
        self.assertEqual(result, {"generate_ns": 7, "elapsed_ns": [5, 5], "peak_rss_kib": 1, "counters": None})

    def test_rejects_any_mismatching_iteration(self):
        bad = json.loads(output("join", 3, 40, 9))
        bad["digests"][1] = 10
        with self.assertRaisesRegex(ValueError, "digest mismatch in iteration 1"):
            self.run_sample(json.dumps(bad))
        with self.assertRaisesRegex(ValueError, "count mismatch"):
            self.run_sample(output("join", 4, 40, 9))
        with self.assertRaisesRegex(ValueError, "total mismatch"):
            self.run_sample(output("join", 3, 41, 9))
        with self.assertRaisesRegex(ValueError, "expected 1000 join"):
            self.run_sample(output("filter", 3, 40, 9))
        with self.assertRaisesRegex(ValueError, "for 2 iterations, expected 3"):
            self.run_sample(output("join", 3, 40, 9), iterations=3)
        with self.assertRaisesRegex(ValueError, "invalid elapsed time"):
            self.run_sample(output("join", 3, 40, 9, elapsed=0))
        with self.assertRaisesRegex(ValueError, "missing measurement markers"):
            self.run_sample(output("join", 3, 40, 9), stderr="")

    def test_counter_scaling_and_unscheduled_event(self):
        counts = {name: {"value": 10, "enabled_ns": 20, "running_ns": 10} for name in columnar_bench.COUNTERS}

        def stderr():
            return "__GRAPH_PERF__=" + json.dumps(counts) + "\n__ZORN_PEAK_RSS_KIB__=1\n"
        result = self.run_sample(output("join", 3, 40, 9), stderr(), counters=True)
        self.assertEqual(result["counters"]["cache_misses"]["scaled"], 20)
        counts["branches"]["running_ns"] = 0
        with self.assertRaisesRegex(ValueError, "invalid branches counter"):
            self.run_sample(output("join", 3, 40, 9), stderr(), counters=True)
        del counts["cache_misses"]
        with self.assertRaisesRegex(ValueError, "incomplete hardware counters"):
            self.run_sample(output("join", 3, 40, 9), stderr(), counters=True)

    def test_summary_percentiles_and_counter_difference(self):
        def run(elapsed, scaled):
            return {"generate_ns": 3, "elapsed_ns": elapsed, "peak_rss_kib": len(elapsed),
                    "counters": {c: {"scaled": scaled} for c in columnar_bench.COUNTERS}}
        runs = [run(list(range(1, 11)), 100), run(list(range(11, 21)), 140)]
        summary = columnar_bench.summarize(1000, runs, [run([], 20), run([], 40)], 4)
        self.assertEqual(summary["median_ns"], 10.5)
        self.assertEqual(summary["p95_ns"], 19)
        self.assertEqual(summary["rows_per_second"], 1000 * 1e9 / 10.5)
        self.assertEqual(summary["peak_rss_kib"], 10)
        self.assertEqual(summary["query_counters_per_iteration"]["cache_misses"], (120 - 30) / 4)
        self.assertIsNone(columnar_bench.summarize(1000, runs, None, 4)["query_counters_per_iteration"])


class ColumnarCrossLanguageTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("ZORN"), "requires the shared benchmark container")
    def test_all_ports_and_queries_at_two_sizes(self):
        command = [sys.executable, "-IB", str(HERE / "columnar/columnar_bench.py"),
                   "--sizes", "1", "1000", "--rounds", "1", "--warmup", "1", "--iterations", "2"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(len(report["results"]), 6)
        for name, result in report["results"].items():
            mode, size = name.split("/")
            self.assertEqual(result["expected"], oracle.solve(int(size))[mode])
            self.assertEqual(set(result["implementations"]), set(columnar_bench.IMPLEMENTATIONS))
            for language, data in result["implementations"].items():
                with self.subTest(case=name, language=language):
                    run, = data["runs"]
                    self.assertEqual(len(run["elapsed_ns"]), 2)
                    self.assertGreater(data["rows_per_second"], 0)
                    self.assertGreaterEqual(data["p95_ns"], data["median_ns"])
                    self.assertGreater(run["peak_rss_kib"], 0)
                    self.assertIsNone(run["counters"])


if __name__ == "__main__":
    unittest.main()
