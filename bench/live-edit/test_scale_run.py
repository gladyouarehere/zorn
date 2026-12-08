import unittest

import scale_run


def route():
    return {"mode": "local", "status": "ok", "stages": {}, "trials": [
        {"class": kind, "status": "unsupported", "correct": None, "duration_ns": None}
        for kind in scale_run.CLASSES
    ]}


class ScalingScoreTests(unittest.TestCase):
    def test_unsupported_and_late_effects_stay_in_denominator(self):
        result = route()
        state, local = result["trials"][:2]
        state.update(status="unsupported", correct=True, duration_ns=1)
        local.update(status="ok", correct=True, duration_ns=scale_run.BUDGET_NS + 1)
        score = scale_run.summarize(scale_run.validate_route(result, "local"))
        self.assertEqual(score["state"], {"eligible": 1, "successful": 0, "within_1s": 0})
        self.assertEqual(score["code_local"], {"eligible": 1, "successful": 1, "within_1s": 0})
        local["duration_ns"] = scale_run.BUDGET_NS
        self.assertEqual(scale_run.summarize(result)["code_local"]["within_1s"], 1)
        local["duration_ns"] = None
        self.assertEqual(scale_run.summarize(result)["code_local"]["successful"], 0)

    def test_controls_pass_only_when_refusal_is_proved(self):
        result = route()
        stale, pressure = result["trials"][-2:]
        stale.update(status="refused", correct=True)
        pressure.update(status="ok", correct=True)
        score = scale_run.summarize(result)
        self.assertEqual(score["stale_base"]["passed"], 1)
        self.assertEqual(score["resource_pressure"]["passed"], 0)

    def test_unobserved_controls_remain_in_the_score(self):
        result = route()
        for control in result["trials"][-2:]:
            control.update(status="unobserved", correct=None, attempted=False,
                           reason="wire 3 stream unavailable")
        score = scale_run.summarize(scale_run.validate_route(result, "local"))
        self.assertEqual(score["stale_base"], {"trials": 1, "passed": 0})
        self.assertEqual(score["resource_pressure"], {"trials": 1, "passed": 0})

    def test_missing_duplicate_and_invalid_measurements_are_rejected(self):
        result = route()
        result["trials"].pop()
        with self.assertRaisesRegex(ValueError, "one record per planned trial"):
            scale_run.validate_route(result, "local")
        result = route()
        result["trials"][-1]["class"] = result["trials"][0]["class"]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            scale_run.validate_route(result, "local")
        result = route()
        result["trials"][0]["duration_ns"] = -1
        with self.assertRaisesRegex(ValueError, "invalid trial measurement"):
            scale_run.validate_route(result, "local")

    def test_profiles_keep_large_requested_tiers(self):
        self.assertEqual(scale_run.PROFILES["smoke"], ("small",))
        self.assertEqual(scale_run.PROFILES["million"], ("small", "100k", "million"))

    def test_paired_routes_share_the_live_initial_room_and_sibling(self):
        source = scale_run.corpus.workloads(17, 16)
        upper, lower = scale_run.trial_replays(17, 0, source)
        self.assertEqual(upper.room.number, 0)
        self.assertEqual(lower, source[1])
        self.assertEqual(upper.actions, ("west",) + ("east",) * (upper.room.xs[0] - 1))
        self.assertNotEqual(lower.room.number, upper.room.number)

    def test_fixture_pin_retains_actual_and_stale_historical_digests(self):
        manifest = {"program_sha256": "current", "workload_sha256": "work", "index_sha256": "index"}
        replays = scale_run.corpus.workloads(17, 16)
        pin = scale_run.pin_fixture(manifest, {"program_sha256": "old", "workload_sha256": "work"}, replays)
        self.assertEqual(pin["program_sha256"], "current")
        self.assertEqual(pin["historical_recipe_matches"], {"program_sha256": False, "workload_sha256": True})
        self.assertEqual(pin["trial_workload_sha256"], scale_run.corpus.digest([r.public() for r in replays]))


if __name__ == "__main__":
    unittest.main()
