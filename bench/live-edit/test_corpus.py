import argparse
from contextlib import redirect_stderr
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import corpus


class CorpusTests(unittest.TestCase):
    def generate(self, directory, tier="small", seed=20261207):
        directory.mkdir()
        return corpus.generate(directory, tier, seed)

    def test_seed_reproduces_tree_and_moves_targets(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            first, _, paths = self.generate(root / "first")
            repeated, _, _ = self.generate(root / "repeated")
            other, _, other_paths = self.generate(root / "other", seed=17)
            self.assertEqual(first, repeated)
            for path in (root / "first").rglob("*"):
                if path.is_file():
                    self.assertEqual(path.read_bytes(), (root / "repeated" / path.relative_to(root / "first")).read_bytes())
            self.assertNotEqual(first["program_sha256"], other["program_sha256"])
            self.assertNotEqual(first["workload_sha256"], other["workload_sha256"])
            for index, (first_path, other_path) in enumerate(zip(paths, other_paths)):
                self.assertNotEqual(first_path.room.number, other_path.room.number)
                self.assertNotEqual(first_path.room.rule("paint", index), other_path.room.rule("paint", index))
            public = (root / "first" / "workload.json").read_text()
            for index, (trace, rule) in enumerate(zip(paths, ("paint", "award"))):
                self.assertNotIn(trace.room.rule(rule, index), public)
            self.assertNotIn('"seed"', public)
            self.assertEqual(list((root / "first").rglob("*.patch")), [])

    def test_scaled_projects_account_for_every_source_member(self):
        recipe = json.loads((corpus.SEEDS / "default.json").read_bytes())
        self.assertEqual(recipe["schema"], corpus.SCHEMA)
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            for tier, minimum in corpus.MINIMUM_LINES.items():
                with self.subTest(tier=tier):
                    directory = root / tier
                    report, names, _ = self.generate(directory, tier, recipe["seed"])
                    expected = recipe["tiers"][tier]
                    self.assertEqual({key: report[key] for key in expected}, expected)
                    manifests, members = set(), set()

                    def collect(path):
                        if path in manifests:
                            return
                        manifests.add(path)
                        data = json.loads(path.read_bytes())
                        for member in data["sources"]:
                            self.assertNotIn(path.parent / member, members)
                            members.add(path.parent / member)
                        for library in data.get("libraries", []):
                            collect(path.parent / library)

                    collect(directory / "game.zornproj")
                    self.assertEqual(members, set(directory.rglob("*.zorn")))
                    self.assertEqual(manifests, set(directory.rglob("*.zornproj")))
                    self.assertGreater(len(manifests), 4)
                    line_count = byte_count = 0
                    for member in members:
                        data = member.read_bytes()
                        byte_count += len(data)
                        line_count += sum(bool(line.strip()) and not line.lstrip().startswith(b"//")
                                          for line in data.splitlines())
                    self.assertGreaterEqual(line_count, minimum)
                    self.assertEqual(line_count, report["source_lines"])
                    self.assertEqual(byte_count, report["source_bytes"])
                    self.assertEqual(sum(path.stat().st_size for path in manifests), report["manifest_bytes"])
                    self.assertEqual(len(names), report["reachable_subgraphs"]["declarations"])
                    self.assertEqual(report["rooms"], report["reachable_subgraphs"]["from_entries"]["game.step"]["rooms"])
                    self.assertEqual(2 * report["rooms"], report["reachable_subgraphs"]["shared_crystal_material_callers"])
                    index = directory / "index.jsonl"
                    self.assertEqual(index.stat().st_size, report["index_bytes"])
                    with index.open("rb") as stream:
                        self.assertEqual(hashlib.file_digest(stream, "sha256").hexdigest(), report["index_sha256"])
                    last_room = corpus.make_room(recipe["seed"], report["rooms"] - 1)
                    self.assertIn(f"{last_room.sector}::{last_room.visit}", names)

    def test_reference_chain_reaches_same_material_candidates(self):
        with tempfile.TemporaryDirectory() as work:
            directory = Path(work) / "tree"
            _, _, (upper, _) = self.generate(directory)
            rows = {row["name"]: row for line in (directory / "index.jsonl").read_bytes().splitlines()
                    if (row := json.loads(line))}
            room = upper.room
            room_entry = f"{room.sector}::{room.visit}"
            path = ("game.step", "atlas::visit", "region_000::visit", f"{room.sector}::visit", room_entry)
            for parent, child in zip(path, path[1:]):
                self.assertIn(child, rows[parent]["references"])
            for lane in (0, 1):
                render, award = (f"{room.sector}::{room.rule(rule, lane)}" for rule in ("paint", "award"))
                self.assertIn(render, rows[room_entry]["references"])
                self.assertIn(award, rows[room_entry]["references"])
                self.assertIn("materials::crystal", rows[render]["references"])
                self.assertIn("engine::Point", rows[render]["references"])
                self.assertIn("engine::reward", rows[award]["references"])

    def test_routes_observe_independent_changes(self):
        upper, lower = corpus.workloads(17, 16)
        original = corpus.expected_frames(upper)
        recolored = corpus.expected_frames(upper, render_edit=True)
        for before, after in zip(original, recolored):
            changed_pixels = [i for i, (a, b) in enumerate(zip(before["frame"], after["frame"])) if a != b]
            expected = [] if before["upper"] else [2 * corpus.WIDTH + upper.room.xs[0]]
            self.assertEqual(changed_pixels, expected)
            self.assertEqual({**before, "frame": after["frame"]}, after)
        self.assertEqual(original[0], original[1])  # First movement hits the left wall.
        self.assertTrue(original[-1]["upper"])
        self.assertFalse(original[-1]["lower"])

        original = corpus.expected_frames(lower)
        rescored = corpus.expected_frames(lower, simulation_edit=True)
        self.assertLess(original[2]["stamina"], original[1]["stamina"])
        self.assertGreater(original[3]["stamina"], original[2]["stamina"])
        self.assertFalse(original[-1]["upper"])
        self.assertTrue(original[-1]["lower"])
        for before, after in zip(original, rescored):
            self.assertEqual({**before, "score": before["score"] + (7 if before["lower"] else 0)}, after)

    def test_limit_keeps_last_qualified_stage_and_regular_error_fails(self):
        directory = Path("/unused-project")
        args = argparse.Namespace(timeout=1, verify=True, play=False)
        checked = {"kind": "program", "errors": 0, "ir_hash": "verified"}
        for limited in (False, True):
            with self.subTest(limited=limited), tempfile.TemporaryDirectory() as work:
                report = {"status": "index-only", "tier": "million", "source_lines": 1_000_000,
                          "stages": {"compile": "not_run", "live": "not_run"}}
                error = corpus.ToolFailure("build", "timeout" if limited else "error", "test failure",
                                           limited=limited)
                with patch.object(corpus, "cli_command", side_effect=[checked, error]), redirect_stderr(io.StringIO()):
                    result = corpus.run_project(directory, Path(work), {}, (), args, report)
                self.assertEqual(result, limited)
                self.assertEqual(report["status"], "checked")
                self.assertEqual(report["stages"]["compile"], "limited" if limited else "failed")
                self.assertEqual(report["failure"]["stage"], "compile")
                self.assertEqual(report["stages"]["live"], "not_run")


if __name__ == "__main__":
    unittest.main()
