import unittest

import phase_trace


def event(phase, start, end, ok=True, base="base", candidate="new"):
    return {"phase": phase, "start_ns": start, "end_ns": end, "ok": ok,
            "base_ir_hash": base, "ir_hash": candidate}


class PhaseTraceTests(unittest.TestCase):
    def test_build_excludes_generation_and_commit_requires_receipt(self):
        events = [event("verification", 1, 2), event("c_build", 3, 10),
                  event("c_generation", 4, 7), event("snapshot_clone", 11, 12),
                  event("publication", 13, 14)]
        phases = phase_trace.summarize(events, 0, 15, base="base", candidate="new", committed=True)
        self.assertEqual(phases["c_compilation"]["duration_ns"], 4)
        self.assertEqual(phases["c_compilation"]["segments"], [
            {"start_ns": 3, "end_ns": 4}, {"start_ns": 7, "end_ns": 10}])
        self.assertEqual(phases["commit_ns"], 14)
        self.assertIsNone(phases["migration"])
        self.assertIsNone(phase_trace.summarize(events, 0, 15)["commit_ns"])

    def test_trap_and_ambiguous_or_unrelated_events_never_claim_commit(self):
        events = [event("migration", 2, 4, False),
                  event("publication", 5, 6, candidate="other"),
                  event("publication", 20, 21)]
        phases = phase_trace.summarize(events, 0, 10, base="base", candidate="new", committed=False)
        self.assertFalse(phases["migration"]["ok"])
        self.assertIsNone(phases["publication"])
        self.assertIsNone(phases["commit_ns"])
        duplicate = [event("publication", 5, 6), event("publication", 7, 8)]
        phases = phase_trace.summarize(duplicate, 0, 10, committed=True)
        self.assertEqual(phases["ambiguous"], ["publication"])
        self.assertIsNone(phases["commit_ns"])

    def test_failed_generation_does_not_invent_compilation(self):
        events = [event("c_build", 1, 5, False), event("c_generation", 2, 4, False)]
        phases = phase_trace.summarize(events, 0, 6)
        self.assertFalse(phases["c_generation"]["ok"])
        self.assertIsNone(phases["c_compilation"])

    def test_overlapping_phases_cannot_be_attributed_to_a_commit(self):
        events = [event("migration", 2, 5), event("publication", 4, 6)]
        phases = phase_trace.summarize(events, 0, 10, committed=True)
        self.assertTrue(phases["overlap"])
        self.assertIsNone(phases["commit_ns"])
        with self.assertRaises(ValueError):
            phase_trace.require(phases, "migration", "publication")


if __name__ == "__main__":
    unittest.main()
