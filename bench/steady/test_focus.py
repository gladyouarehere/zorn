"""Run from bench: python3 -B -m unittest steady.test_focus"""
from copy import deepcopy
import unittest

from steady import focus


class BaselineIdentity(unittest.TestCase):
    def setUp(self):
        pairs = [[20, 10]] * focus.PAIRS
        self.base = {"format": focus.FORMAT, "case": "arrays", "phase": "kernel", "unit": "step",
                     "units": 40, "result": 1, "result_final": 2, "pairs_ns_per_unit": pairs,
                     "summary": focus.summarize(pairs), "setup": {
                         "sources": {"a.zorn": "src-a", "b.zorn": "src-b", "ref.c": "control"},
                         "cells": [{"source": name, "build": {"flags": "-O2"}, "bundle_hash": name + "-old"}
                                   for name in ("a.zorn", "b.zorn")],
                         "conditions": {"cpu": 3}, "toolchain": {"cc": "gcc"}, "n": 32}}
        self.current = deepcopy(self.base)
        for cell in self.current["setup"]["cells"]:
            cell["bundle_hash"] = cell["source"] + "-new"

    def test_artifacts_can_change_and_both_runs_remain_identifiable(self):
        comparison = focus.compare(self.base, self.current)
        self.assertEqual(comparison["decision"], "hold")
        self.assertEqual(comparison["baseline_bundle_hashes"], ["a.zorn-old", "b.zorn-old"])
        self.assertEqual([cell["bundle_hash"] for cell in self.current["setup"]["cells"]],
                         ["a.zorn-new", "b.zorn-new"])

    def test_artifact_changes_do_not_mask_input_or_result_changes(self):
        for path, replacement in [(("setup", "sources", "b.zorn"), "edited"),
                                  (("setup", "sources", "ref.c"), "different control"),
                                  (("setup", "cells", 1, "build", "flags"), "-O3"),
                                  (("setup", "cells", 0, "source"), "b.zorn"),
                                  (("setup", "toolchain", "cc"), "clang"),
                                  (("setup", "conditions", "cpu"), 4), (("setup", "n"), 64),
                                  (("case",), "calls"), (("units",), 41), (("phase",), "startup"),
                                  (("result",), 3), (("result_final",), 4)]:
            with self.subTest(path=path):
                candidate = deepcopy(self.current)
                parent = candidate
                for key in path[:-1]:
                    parent = parent[key]
                parent[path[-1]] = replacement
                with self.assertRaisesRegex(ValueError, "workload, measurement setup or checksums"):
                    focus.compare(self.base, candidate)
