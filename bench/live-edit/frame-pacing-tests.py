#!/usr/bin/env python3
import runpy
import unittest
from pathlib import Path

bench = runpy.run_path(str(Path(__file__).with_name('frame-pacing.py')))
intervals, summarize = bench['intervals'], bench['summarize']


class Pacing(unittest.TestCase):
    def test_deadlines_include_empty_ends_and_do_not_bank_bursts(self):
        stamps = [20_000_000, 21_000_000, 65_000_000]
        stage = intervals(stamps, 0, 5, [30_000_000, 40_000_000])
        self.assertEqual(stage['missed_60hz_slots'], 3)
        self.assertEqual(stage['interval_ns'], dict(p50=1_000_000, p95=44_000_000, p99=44_000_000, max=44_000_000))
        self.assertEqual(stage['largest_patch_gap_ns'], 44_000_000)
        self.assertIsNone(intervals(stamps, 0, 5, [30_000_000, 70_000_000])['largest_patch_gap_ns'])
        self.assertIsNone(intervals([], 0, 5, None)['interval_ns']['p50'])

    def test_presentation_is_not_pixel_or_input_proof(self):
        ticks = [dict(accepted=True, seq=i, tick_reply_ns=t) for i,t in [(2, 10), (3, 60)]]
        frames = [dict(seq=t['seq'], width=320, height=200, recv_ns=t['tick_reply_ns'],
                       submit_ns=t['tick_reply_ns']+1, present_ns=t['tick_reply_ns']+2) for t in ticks]
        def measure(seen, keys=4):
            return summarize(320,200,0,2,ticks,frames,seen,[15,25,35,45],
                             [dict(arrival_ns=t+1,sent_ns=t+2) for t in [15,25,35,45]],
                             dict(accepted=3, again=0, keys=keys), [20,50])
        seen = [(2,0,0,14),(3,255,4,64)]
        self.assertEqual(measure(seen)['status'], 'missed_target')
        self.assertEqual(measure(seen)['peak_in_flight_payload_bytes'], 256000)
        for missing in (measure([]), measure(seen, keys=3), measure([(2,0,0,14),(3,0,4,64)])):
            self.assertEqual(missing['status'], 'missing_proof')
            self.assertEqual(missing['stages']['provider_presented']['distinct_frames'], 2)


if __name__ == '__main__':
    unittest.main()
