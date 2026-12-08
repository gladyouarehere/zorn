"""Independent correctness checks and all-port integration for game kernels."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("game_runner", HERE / "game/runner.py")
game = importlib.util.module_from_spec(spec)
spec.loader.exec_module(game)
oracle = game.oracle


class GameOracleTests(unittest.TestCase):
    def test_known_connect_four_search_and_tree(self):
        alpha = oracle.alpha_beta(8, 0)
        self.assertEqual(alpha["scores"], [-101, 0, 0, 102, 102, 0, 0])
        self.assertEqual((alpha["best"], alpha["nodes"]), (3, 137443))
        tree = oracle.mcts(100, 0)
        self.assertEqual((tree["best"], tree["nodes"]), (2, 101))
        self.assertEqual(tree["visits"], [13, 14, 15, 15, 14, 15, 14])
        self.assertEqual(tree["points"], [10, 14, 20, 24, 18, 26, 14])
        self.assertEqual(sum(tree["visits"]), 100)

    def test_life_row_oracle_against_scalar_with_edges(self):
        for size in (32, 64):
            for generations in (0, 1, 2, 3):
                with self.subTest(size=size, generations=generations):
                    self.assertEqual(oracle.life_bits(size, generations), oracle.life_scalar(size, generations))
        digest = hashlib.sha256(oracle.life_bits(1024, 200)).hexdigest()
        self.assertEqual(digest, "7d15742cc3cadc3df4191055a0e769387fa94d0119b720bd490ca8dbbff94708")

    def test_rejects_mismatched_results_and_grid(self):
        expected = game.expected_result(1, 100, 0)
        result = {**expected, "elapsed_ns": 1}
        result["points"] = result["points"][:]
        result["points"][0] += 1
        process = subprocess.CompletedProcess([], 0, stdout=json.dumps(result), stderr="")
        with tempfile.TemporaryDirectory() as temp, mock.patch.object(game.subprocess, "run", return_value=process):
            with self.assertRaisesRegex(ValueError, "points mismatch"):
                game.sample(["fake"], 1, 100, 0, expected, Path(temp) / "grid")
        expected = game.expected_result(2, 1, 32)
        result = {key: value for key, value in expected.items() if key != "grid_sha256"}
        result["elapsed_ns"] = 1
        def fake_run(*args, **kwargs):
            Path(args[0][-1]).write_bytes(bytes(128))
            return subprocess.CompletedProcess([], 0, stdout=json.dumps(result), stderr="")
        with tempfile.TemporaryDirectory() as temp, mock.patch.object(game.subprocess, "run", side_effect=fake_run):
            with self.assertRaisesRegex(ValueError, "Life grid mismatch"):
                game.sample(["fake"], 2, 1, 32, expected, Path(temp) / "grid")


class GameCrossLanguageTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("ZORN"), "requires the shared benchmark container")
    def test_all_ports_and_kernels(self):
        command = [sys.executable, "-IB", str(HERE / "game/runner.py"), "--alpha-depth", "7",
                   "--mcts-iterations", "256", "--life-size", "64", "--life-generations", "3",
                   "--rounds", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(len(report["results"]), 5)
        for case, result in report["results"].items():
            mode, amount, parameter = case.split("/")
            expected = game.expected_result({"alpha": 0, "mcts": 1, "life": 2}[mode], int(amount), int(parameter))
            self.assertEqual(result["expected"], expected)
            self.assertEqual(set(result["implementations"]), set(game.IMPLEMENTATIONS))
            for language, data in result["implementations"].items():
                with self.subTest(case=case, language=language):
                    run, = data["runs"]
                    for key in ("nodes", "best", "scores", "visits", "points"):
                        self.assertEqual(run[key], expected[key])
                    self.assertGreater(run["elapsed_ns"], 0)
                    if mode == "life":
                        self.assertEqual(run["grid_sha256"], expected["grid_sha256"])
                        self.assertGreater(run["cells_per_sec"], 0)
                    else:
                        self.assertGreater(run["nodes_per_sec"], 0)


if __name__ == "__main__":
    unittest.main()
