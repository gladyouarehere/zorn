import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import corpus
import scale_local


class LocalScalingTests(unittest.TestCase):
    def run_monitor_race(self, failures):
        stop, ready, reached_race = threading.Event(), threading.Event(), threading.Event()
        events = iter((stop, ready))
        clock = [10_000]
        queue_calls, accepted, ticks = [], [], []
        cursor = 0
        frame = [0] * (corpus.WIDTH * corpus.HEIGHT)

        def command(verb, target, *args):
            nonlocal cursor
            if verb == "state":
                if args[1] == "cursor":
                    return {"value": cursor}
                return {"value": {"room": 3, "frame": frame}}
            if verb == "call":
                queue_calls.append(args)
                failure_index = len(queue_calls) - 2
                if 0 <= failure_index < len(failures):
                    if failure_index == 0:
                        reached_race.set()
                        if not stop.wait(2):
                            raise ValueError("operation did not stop the monitor")
                        clock[0] += 1000
                    raise corpus.ToolFailure("call", "error", "queue failed", code=failures[failure_index])
                accepted.append(args)
                cursor = 0
                return {}
            if verb == "tick":
                cursor += 1
                ticks.append(cursor)
                return {"ticks_run": 1}
            raise ValueError(f"unexpected command: {verb}")

        def operation():
            if not reached_race.wait(2):
                raise ValueError("monitor did not reach the queue race")
            return "published"

        trial = {"missed_frames": None, "dropped_inputs": None}
        settings = {"logical_frame_cadence_ns": 100, "logical_frame_stall_ns": 250}
        threads = SimpleNamespace(Event=lambda: next(events), Thread=threading.Thread)
        with patch.object(scale_local, "threading", threads), \
             patch.object(scale_local, "time", SimpleNamespace(monotonic_ns=lambda: clock[0])), \
             patch.object(corpus, "QUEUE_LENGTH", 1):
            receipt = scale_local._monitored(command, trial, "target", operation, settings, 2)
        self.assertEqual(receipt, "published")
        return trial, queue_calls, accepted, ticks

    def test_monitor_retries_stale_queue_without_losing_time_or_duplicating_input(self):
        trial, calls, accepted, ticks = self.run_monitor_race(["E_UNIT_STALE_BASE"])
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls, [calls[0]] * 3)
        self.assertEqual(accepted, [calls[0], calls[2]])
        self.assertEqual(ticks, [1, 1])
        evidence = trial["logical_monitor"]
        self.assertIsNone(evidence["error"])
        self.assertEqual([(s["scheduled_ns"], s["completed_ns"], s["cursor"])
                          for s in evidence["samples"]], [(10_000, 10_000, 1), (10_100, 11_000, 1)])
        self.assertEqual((trial["missed_frames"], trial["dropped_inputs"]), (7, 6))

    def test_monitor_reports_unrelated_and_persistent_stale_failures(self):
        for failures, attempts in ((["E_IMPORT_UNAVAILABLE"], 2),
                                   (["E_UNIT_STALE_BASE", "E_UNIT_STALE_BASE"], 3)):
            with self.subTest(failures=failures):
                trial, calls, accepted, ticks = self.run_monitor_race(failures)
                self.assertEqual(len(calls), attempts)
                self.assertEqual(accepted, [calls[0]])
                self.assertEqual(ticks, [1])
                self.assertEqual(trial["logical_monitor"]["error"]["code"], failures[-1])
                self.assertEqual(len(trial["logical_monitor"]["samples"]), 1)
                self.assertIsNone(trial["missed_frames"])
                self.assertIsNone(trial["dropped_inputs"])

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
