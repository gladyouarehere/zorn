import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import corpus
import scale_local


class LocalScalingTests(unittest.TestCase):
    def test_logical_pacing_counts_late_and_undelivered_inputs(self):
        counts = scale_local.pacing_counts
        self.assertEqual(counts(0, 250, 100, 250, 1, 1), (0, 0))
        self.assertEqual(counts(0, 251, 100, 250, 1, 1), (1, 0))
        self.assertEqual(counts(0, 551, 100, 250, 1, 1), (4, 3))
        self.assertEqual(counts(0, 551, 100, 250, 0, 1), (4, 4))

    def test_compiler_failure_preserves_frozen_trials_and_diagnostics(self):
        replays = corpus.workloads(17, 16)
        failure = corpus.ToolFailure("check", "error", "compiler rejected project", code="E_CHECK")
        with tempfile.TemporaryDirectory() as work, patch.object(corpus, "cli_command", side_effect=failure):
            root = Path(work)
            (root / "scratch").mkdir()
            result = scale_local.run_local(root, root / "scratch", {"workload_sha256": "abc", "project": "game.zornproj"}, replays, timeout=1)
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["failure"]["code"], "E_CHECK")
        self.assertEqual(result["stages"]["check"]["status"], "failed")
        self.assertEqual(result["stages"]["build"]["status"], "not_run")
        self.assertEqual(result["plan_sha256"], corpus.digest(result["plan"]))
        self.assertEqual([trial["class"] for trial in result["trials"]], list(scale_local.CLASSES))
        self.assertTrue(all(not trial["attempted"] and trial["duration_ns"] is None for trial in result["trials"]))


if __name__ == "__main__":
    unittest.main()
