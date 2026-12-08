#!/usr/bin/env python3
"""Check the B+ tree oracle, the harness's rejection of bad results, and every implementation."""
import argparse
import copy
import json
import os
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import btree_bench as bench  # noqa: E402
oracle = bench.oracle


def config(**overrides):
    values = dict(n=300, rounds=1, warmup_rounds=1, sync_n=300)
    values.update(overrides)
    return argparse.Namespace(**values)


class OracleTests(unittest.TestCase):
    def test_the_model_keeps_every_invariant_under_random_operations(self):
        rng = random.Random(7)
        model, present = oracle.Model(), {}
        for step in range(30000):
            k = rng.randrange(4000)
            if rng.random() < 0.55:
                self.assertEqual(model.put(k, step), k not in present)
                present[k] = step
            else:
                self.assertEqual(model.delete(k), present.pop(k, None) is not None)
            if step % 1499 == 0:
                oracle.check_invariants(model)
        oracle.check_invariants(model)
        self.assertEqual(list(model.items()), sorted(present.items()))

    def test_keys_are_distinct_and_checks_are_consistent(self):
        n = 5000
        self.assertEqual(len({oracle.key_of(i) for i in range(2 * n)}), 2 * n)
        check = oracle.memory_check(n)
        self.assertEqual(check["inserted"]["count"], n)
        self.assertEqual(check["lookup"]["hits"], n - n // 4)
        self.assertEqual(check["delete"]["removed"], (n + 1) // 2)
        self.assertEqual(check["deleted"]["count"], n // 2)
        self.assertEqual((check["full_scan"]["count"], check["full_scan"]["fnv"]),
                         (check["inserted"]["count"], check["inserted"]["fnv"]))

    def test_wal_records_and_torn_tail(self):
        data = oracle.wal_bytes(10)
        self.assertEqual(len(data), 15 * oracle.RECORD + oracle.TORN)
        first = oracle.record(oracle.OP_PUT, oracle.key_of(0), oracle.val_of(oracle.key_of(0)), 0)
        self.assertEqual(data[:32], first)
        self.assertEqual(int.from_bytes(data[32 * 14 + 24:32 * 14 + 28], "little"), 14)
        self.assertEqual(oracle.wal_check(10, 4, {})["written"]["fsyncs"], 4)


class HarnessTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="zorn-btree-test-")
        cls.out = Path(cls.temp.name)
        cls.io = cls.out / "io"
        cls.io.mkdir()
        flags = ["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
        cls.launcher = cls.out / "storage_rss"
        subprocess.run(["gcc", *flags, str(HERE / "storage_rss.c"), "-o", str(cls.launcher)], check=True)
        cls.c = cls.out / "btree-c"
        subprocess.run(["gcc", *flags, str(bench.SRC / "btree.c"), "-o", str(cls.c)], check=True)
        cls.memory = oracle.memory_check(300)
        cls.deleted = {300: cls.memory["deleted"]}

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def memory_report(self):
        report, _, _ = bench.execute("C", [self.c], ["memory", "300", "2"], self.launcher, dict(os.environ), self.io)
        return report

    def test_a_correct_report_passes(self):
        result = bench.memory_run("C", [self.c], config(), self.launcher, dict(os.environ), self.io, self.memory)
        self.assertEqual(set(result["phases"]), set(bench.MEMORY_PHASES))
        self.assertGreater(result["peak_rss_kib"], 0)
        wal = bench.wal_run("C", [self.c], config(), self.launcher, dict(os.environ), self.io, self.deleted, 16)
        self.assertEqual(wal["wal_sha256"], oracle.wal_sha256(300))
        self.assertIn("fsync", wal["latency_ns"])

    def test_a_wrong_digest_or_shape_is_rejected(self):
        for path in (("check", "deleted", "fnv"), ("check", "inserted", "nodes"), ("check", "scan", "entries")):
            with self.subTest(field=path):
                report = self.memory_report()
                place = report["rounds"][1]
                for key in path[:-1]:
                    place = place[key]
                place[path[-1]] += 1
                with self.assertRaisesRegex(ValueError, "differs from the oracle"):
                    bench.check_report("C", report, "memory", 300, 0, 2, self.memory, bench.MEMORY_PHASES,
                                       ("insert", "lookup", "scan", "delete"))

    def test_bad_latencies_and_missing_rounds_are_rejected(self):
        report = self.memory_report()
        broken = copy.deepcopy(report)
        broken["latency_round"]["latency"]["lookup"]["p95"] = broken["latency_round"]["latency"]["lookup"]["max"] + 1
        with self.assertRaisesRegex(ValueError, "bad lookup latency"):
            bench.check_report("C", broken, "memory", 300, 0, 2, self.memory, bench.MEMORY_PHASES,
                               ("insert", "lookup", "scan", "delete"))
        with self.assertRaisesRegex(ValueError, "expected 3 rounds"):
            bench.check_report("C", report, "memory", 300, 0, 3, self.memory, bench.MEMORY_PHASES,
                               ("insert", "lookup", "scan", "delete"))

    def test_a_corrupted_wal_file_is_rejected(self):
        # Runs the C program, then flips the last byte of the torn tail it left behind.
        script = 'set -e; "$0" "$@"; printf x | dd of="$4/btree.wal" bs=1 seek=$(( $(stat -c %s "$4/btree.wal") - 1 )) conv=notrunc 2>/dev/null'
        fake = ["sh", "-c", script, self.c]
        with self.assertRaisesRegex(ValueError, "WAL file SHA-256"):
            bench.wal_run("C", fake, config(), self.launcher, dict(os.environ), self.io, self.deleted, 0)

    def test_rounds_use_the_median_and_zero_is_below_resolution(self):
        report = self.memory_report()
        report["rounds"].append(copy.deepcopy(report["rounds"][0]))
        for r in [*report["rounds"], report["latency_round"]]:
            r["ns"]["scan"] = 0
        for r, value in zip(report["rounds"], (0, 1_000_000, 9_000_000)):
            r["ns"]["full_scan"] = value
        for name in ("zorn", "C"):
            bench.check_report(name, report, "memory", 300, 0, 3, self.memory, bench.MEMORY_PHASES,
                               ("insert", "lookup", "scan", "delete"))
        phases = bench.summarize(report, 0, {"scan": 3, "full_scan": 300})
        self.assertIsNone(phases["scan"]["per_second"])
        self.assertEqual(phases["full_scan"]["per_second"], 300 * 1e9 / 1_000_000)
        bench.per(phases["full_scan"], "entries_per_second", 300)
        self.assertEqual(phases["full_scan"]["entries_per_second"], phases["full_scan"]["per_second"])

    def test_every_implementation_passes_every_check(self):
        command = [sys.executable, "-IB", str(HERE / "btree_bench.py"), "--zorn", os.environ["ZORN"],
                   "--n", "3000", "--rounds", "1", "--warmup-rounds", "1", "--sync-groups", "64"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(set(report["runs"]), set(bench.IMPLEMENTATIONS))
        for name, runs in report["runs"].items():
            with self.subTest(implementation=name):
                self.assertEqual(set(runs["memory"]["phases"]), set(bench.MEMORY_PHASES))
                self.assertEqual(runs["wal"]["buffered"]["wal_sha256"], oracle.wal_sha256(3000))
                self.assertEqual(runs["wal"]["group_64"]["wal_sha256"], oracle.wal_sha256(3000))
                self.assertEqual(set(runs["memory"]["latency_ns"]), {"insert", "lookup", "scan", "delete"})
                self.assertEqual(set(runs["wal"]["buffered"]["latency_ns"]), {"wal_write"})
                self.assertEqual(set(runs["wal"]["group_64"]["latency_ns"]), {"wal_write", "fsync"})
                self.assertEqual(runs["memory"]["phases"]["insert"]["throughput_statistic"], "median")
                if name == "zorn":
                    self.assertGreater(runs["memory"]["latency_ns"]["insert"]["p50"], 0)
                    self.assertGreater(runs["wal"]["buffered"]["latency_ns"]["wal_write"]["p50"], 0)
                    self.assertGreater(runs["wal"]["group_64"]["latency_ns"]["fsync"]["p50"], 0)

    def test_zorn_group_boundaries_match_oracle(self):
        commands, launcher, _, env = bench.build(self.out, os.environ["ZORN"], ["zorn"])
        n = 100
        deleted = {n: oracle.memory_check(n)["deleted"]}
        for group, syncs in ((0, 0), (1, 150), (128, 2), (150, 1), (151, 1)):
            with self.subTest(group=group):
                result = bench.wal_run("zorn", commands["zorn"], config(n=n, sync_n=n),
                                       launcher, env, self.io, deleted, group)
                self.assertEqual(result["wal_sha256"], oracle.wal_sha256(n))
                self.assertEqual(result["rounds"][0]["check"], oracle.wal_check(n, group, deleted[n]))
                self.assertEqual(result["rounds"][0]["check"]["written"]["fsyncs"], syncs)
                latency = result["latency_ns"]
                self.assertEqual(set(latency), {"wal_write", "fsync"} if group else {"wal_write"})


if __name__ == "__main__":
    unittest.main()
