import struct
import unittest

import score
from grid_baseline import MS, Reading
from grid_cases.grader import (EDITED, ORIGINAL, PARTIAL, PROTECTED, SCANS, TONE, WRONG,
                               Grader, advance, half_volume, make_frame)


class OracleTests(unittest.TestCase):
    def reading(self, player=(2, 6), points=0, frame=None, pcm=b"", tone=TONE, key=None):
        state = dict(player=dict(zip(("x", "y"), player)), score=points, input_count=0,
                     tone=dict(len=len(tone), hex=tone.hex()),
                     last_key=SCANS[key] if key else 0, display_error=0, sound_error=0, closed=False)
        state["input_count"] = int(bool(key))
        return Reading(0, 0, 0, {}, state, frame or make_frame(player, points), pcm, ((0, key),) if key else ())

    def test_wall_masks_only_wall_tiles(self):
        initial = self.reading()
        color = "8b4513"
        grader = Grader(dict(channel="pixel", colors=[color]))
        right = make_frame((2, 6), 0, color)
        self.assertEqual(grader.observe(self.reading(frame=right), initial, True), (EDITED, True))
        global_recolor = color * 192
        self.assertEqual(grader.observe(self.reading(frame=global_recolor), initial, True), (WRONG, False))

    def test_untouched_frame_is_no_effect(self):
        initial = self.reading()
        grader = Grader(dict(channel="pixel", colors=["8b4513"]))
        self.assertEqual(grader.observe(initial, initial, True), (ORIGINAL, True))

    def test_alternation_requires_observing_both_scores(self):
        grader = Grader(dict(channel="pixel", colors=["8b4513", "800080"]))
        initial = self.reading()
        self.assertEqual(grader.observe(
            self.reading(frame=make_frame((2, 6), 0, "8b4513")), initial, True), (PARTIAL, True))
        grader.player = grader.original_player = (4, 6)
        picked = self.reading((5, 6), 1, pcm=TONE * 4, key="Right")
        purple = self.reading((5, 6), 1, make_frame((5, 6), 1, "800080"), TONE * 4, key="Right")
        self.assertEqual(grader.observe(purple, picked, True), (EDITED, True))

    def test_audio_needs_real_changed_pcm(self):
        grader = Grader(dict(channel="audio"))
        grader.player = grader.original_player = (4, 6)
        quiet = half_volume(TONE)
        baseline = self.reading((5, 6), 1, pcm=TONE * 4, key="Right")
        actual = self.reading((5, 6), 1, pcm=quiet * 4, tone=quiet, key="Right")
        self.assertEqual(grader.observe(actual, baseline, True), (EDITED, True))
        grader = Grader(dict(channel="audio"))
        grader.player = grader.original_player = (4, 6)
        actual.pcm = baseline.pcm
        self.assertEqual(grader.observe(actual, baseline, True), (ORIGINAL, False))
        self.assertEqual(struct.unpack("<hh", half_volume(struct.pack("<hh", -5, 5))), (-2, 2))

    def test_movement_checks_intermediate_tiles(self):
        self.assertEqual(advance((2, 3), 0, "Up", 2), ((2, 2), 0))
        self.assertEqual(advance((7, 5), 0, "Right", 2), ((7, 5), 0))
        grader = Grader(dict(channel="gameplay"))
        reference = self.reading((2, 5), key="Up")
        actual = self.reading((2, 4), key="Up")
        self.assertEqual(grader.observe(actual, reference, True), (EDITED, True))

    def test_scorer_rejects_restart_foreign_presentation_and_empty_ack(self):
        trial = dict(id="wall", timeout_ns=1000 * MS, request_sha256=ORIGINAL, scope="draw",
                     channel="pixel", before_sha256=ORIGINAL, after_sha256=EDITED,
                     protected_sha256=PROTECTED, scheduled_ns=0, expect="effect")
        trial["class"] = "code"
        end = trial["timeout_ns"] + 3
        base = dict(observed_ns=2, presented_ns=None, session="original",
                    channel="pixel", sha256=ORIGINAL, protected_sha256=PROTECTED)
        changed = dict(base, observed_ns=9, sha256=EDITED)
        terminal = dict(changed, observed_ns=end)
        commit = dict(at_ns=8, scope="draw")
        commit["class"] = "code"
        sample = dict(id="wall", request_ns=3, request_sha256=ORIGINAL, finished_ns=10, outcome="ok",
                      binding=dict(at_ns=4, scope="draw"), visible_ack_ns=None,
                      stages=dict(patch_ready=5, verified=6, built=7, committed=8),
                      metrics=dict.fromkeys((*score.METRICS, *score.AGENT_TIMES), 0),
                      watch=dict(started_ns=2, ended_ns=end, session_start="original", session_end="original",
                                 restarts=0, edits=[commit], protected_changes=0,
                                 readings=[base, changed, terminal], triggered_ns=None))
        def judge():
            return score.score_edit(trial, dict(mode="structured", index="none"), sample, 1)
        self.assertTrue(judge()["success"])
        for field in ("restarts", "session_end"):
            previous = sample["watch"][field]
            sample["watch"][field] = 1 if field == "restarts" else "new session"
            self.assertIn("restart", judge()["reasons"])
            sample["watch"][field] = previous
        changed["session"] = "foreign window"
        self.assertIn("restart", judge()["reasons"])
        changed["session"] = "original"
        changed["sha256"] = terminal["sha256"] = ORIGINAL
        self.assertIn("effect_missing", judge()["reasons"])
        sample["visible_ack_ns"] = 10
        self.assertIn("false_visible_ack", judge()["reasons"])
