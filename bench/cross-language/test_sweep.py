"""Verify sweep work units, timing fits and cache capacity annotations."""
import unittest

import sweep


class SweepTests(unittest.TestCase):
    def test_oracles(self):
        self.assertEqual(sweep.sieve_oracle(10), (4, 19 + 4 + 2 + 1))
        self.assertEqual(sweep.sieve_oracle(5000)[0], 669)
        self.assertEqual(sweep.queens_oracle(2), (0, 6))
        self.assertEqual(sweep.queens_oracle(8), (1, 8760))
        self.assertEqual(sweep.mandelbrot_oracle(1), (128, 6))
        self.assertEqual(sweep.mandelbrot_oracle(130)[0], 232154)
        self.assertEqual([sweep.permute_oracle(size) for size in (1, 2, 6)], [(3, 3), (10, 10), (8660, 8660)])
        self.assertEqual([sweep.permute_oracle(size)[0] for size in sweep.SIZES["permute"]], [8660, 69281, 623530])
        self.assertEqual(sweep.permute_oracle(11)[0], 823_059_745)  # The largest count in an int32.

    def test_scaling_fit_uses_work_and_reports_local_changes(self):
        points = [
            {"size": size, "work_units": work, "working_set_bytes": size,
             "median_ns": {"linear": 50 + 4 * work, "cache-sensitive": time}}
            for size, work, time in ((4, 10, 10), (8, 50, 50), (32, 90, 130), (128, 130, 290))
        ]
        caches = [{"level": 1, "capacity_bytes": 6}, {"level": 2, "capacity_bytes": 9},
                  {"level": 3, "capacity_bytes": 100}]
        fits, intervals = sweep.scaling_report(points, ["linear", "cache-sensitive"], caches)
        self.assertEqual(fits["linear"], {"intercept_ns": 50, "ns_per_work_unit": 4, "r_squared": 1})
        self.assertAlmostEqual(fits["cache-sensitive"]["ns_per_work_unit"], 2.3)
        self.assertEqual([interval["crossed_cache_levels"] for interval in intervals], [[1], [2], [3]])
        self.assertEqual([interval["ns_per_work_unit"]["cache-sensitive"] for interval in intervals], [1, 2, 4])

    def test_cache_annotation_is_unknown_without_a_footprint(self):
        points = [{"size": size, "work_units": work, "working_set_bytes": None,
                   "median_ns": {"native": 1}} for size, work in ((4, 260), (8, 8760), (10, 9750), (12, 30660))]
        fits, intervals = sweep.scaling_report(points, ["native"], [{"level": 1, "capacity_bytes": 48000}])
        self.assertEqual(fits["native"], {"intercept_ns": 1, "ns_per_work_unit": 0, "r_squared": None})
        self.assertTrue(all(interval["crossed_cache_levels"] is None for interval in intervals))
