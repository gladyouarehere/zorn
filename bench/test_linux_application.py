#!/usr/bin/env python3
"""Regression checks for the Linux application benchmark's measurement protocol and for the game
pipeline attribution of bench/linux_application.py.

Run from the repository root: python3 -B -m unittest discover -s bench -p test_linux_application.py
(or python3 -IB bench/test_linux_application.py, as tests/e2e/linux-language/perf.sh does).
"""
from collections import Counter
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest import mock

# The benchmark reads its tool paths at import time; none of them is run here.
os.environ.setdefault("E2E_TMP", tempfile.gettempdir())
os.environ.setdefault("ZORN", sys.executable)
os.environ.setdefault("ZORN_HOST", sys.executable)
# Load by path: isolated mode (-I) leaves this directory off sys.path.
SPEC = importlib.util.spec_from_file_location("linux_application",
                                              Path(__file__).with_name("linux_application.py"))
bench = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bench)

MS = 1_000_000


def movement(base, scancode=79, seq=4, arrival=3, tick_start=5, recv=7, observed=10, pid=41):
    """One movement whose milestones lie BASE ms plus the given offsets (ms) after the clock origin."""
    at = lambda ms: (base + ms) * MS
    sample = {"start_ns": at(0), "end_ns": at(12), "scancode": scancode, "ticks": 1,
              "inject": {"inject_ns": at(1), "synced_ns": at(2)},
              "observed": {"first_probe_ns": at(8), "last_miss_ns": at(9), "observed_ns": at(observed),
                           "probes": 3},
              "tick_start_ns": at(tick_start), "tick_end_ns": at(tick_start + 4)}
    event = {"stage": "window_event", "pid": pid, "kind": 1, "a": scancode, "b": 0, "wake_ns": at(2.5),
             "wake_fds": 1, "arrival_ns": at(arrival), "sent_ns": at(arrival + 0.5)}
    release = dict(event, kind=2, arrival_ns=at(arrival + 1), sent_ns=at(arrival + 1.5))
    frame = {"stage": "window_frame", "pid": pid, "seq": seq, "width": 16, "height": 12, "wake_ns": at(6),
             "wake_fds": 1, "recv_ns": at(recv), "submit_ns": at(recv + 1), "present_ns": at(recv + 4)}
    return sample, [event, release], frame


class ApplicationBenchmarkTests(unittest.TestCase):
    def test_fixture_has_independently_counted_multilingual_words(self):
        data, output, unique, tokens = bench.word_count_fixture()
        counts = Counter(data.decode("utf-8").split())
        expected = "".join(f"{word}\t{counts[word]}\n" for word in sorted(counts)).encode()
        self.assertEqual(output, expected)
        self.assertEqual((unique, tokens, len(data)), (4096, 6144, 74752))
        self.assertEqual(len(counts), unique)
        self.assertGreater(len({word for word in counts if not word.isascii()}), 1000)
        self.assertEqual(hashlib.sha256(data).hexdigest(),
                         "efd0d88cfa0d04b9f8cfc9c06039ff7da3bc7111a875750cb1a8f9796ae2300e")
        self.assertEqual(hashlib.sha256(output).hexdigest(),
                         "41ab5ba768072b88047ba98479a6d8708c860be5984780d6387974022fb4584a")

    def test_published_reference_uses_the_current_protocol(self):
        reference = json.loads((Path(__file__).parent / "linux-application-reference.json").read_text())
        data, output, unique, tokens = bench.word_count_fixture()
        self.assertEqual(reference["dataset"], {
            "bytes": len(data), "unique_words": unique, "tokens": tokens,
            "sha256": hashlib.sha256(data).hexdigest(),
            "output_sha256": hashlib.sha256(output).hexdigest(),
        })
        self.assertRegex(reference["machine"]["benchmark_sha256"], r"^[0-9a-f]{64}$")
        for key in ("cli_startup_ms", "word_count_elapsed_ms", "edit_to_visible_ms",
                    "game_input_to_present_ms", "server_requests_per_s", "server_request_ms"):
            with self.subTest(distribution=key):
                self.assertGreaterEqual(reference[key]["samples"], 20)

    def test_p95_rank_precedes_maximum_for_every_measured_distribution(self):
        for count in (bench.SAMPLES, bench.EDITS, bench.ROUNDS, bench.FRAMES,
                      bench.ROUNDS * bench.REQUESTS * 2):
            with self.subTest(count=count):
                result = bench.distribution(list(range(count)))
                self.assertLess(result["p95"], result["max"])

    def test_timed_process_collects_output_and_child_usage(self):
        program = "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"
        data = "café\n".encode()
        with mock.patch.object(bench.time, "sleep", side_effect=AssertionError("periodic polling")):
            elapsed, rss, output = bench.timed_process([sys.executable, "-c", program], data)
        self.assertEqual(output, data)
        self.assertGreater(elapsed, 0)
        self.assertGreater(rss, 0)

    def test_timed_process_reaps_timed_out_child(self):
        children = []
        popen = bench.subprocess.Popen

        def start_child(*args, **kwargs):
            child = popen(*args, **kwargs)
            children.append(child)
            return child

        start = time.monotonic()
        with mock.patch.object(bench.subprocess, "Popen", side_effect=start_child):
            with self.assertRaisesRegex(RuntimeError, "exceeded 0.4 seconds"):
                bench.timed_process([sys.executable, "-c", "import time; time.sleep(30)"], timeout=0.4)
        self.assertLess(time.monotonic() - start, 10)
        self.assertEqual(len(children), 1)
        child = children[0]
        try:
            with self.assertRaises(ProcessLookupError):
                os.kill(child.pid, 0)
        finally:
            if child.returncode is None:
                child.kill()
                child.wait()

    def test_interruption_after_reaping_does_not_signal_a_reused_pid(self):
        wait4 = bench.os.wait4
        calls = 0

        def interrupted_wait(pid, options):
            nonlocal calls
            calls += 1
            if calls == 1:
                wait4(pid, options)
                raise KeyboardInterrupt
            return wait4(pid, options)

        with mock.patch.object(bench.os, "wait4", side_effect=interrupted_wait), \
             mock.patch.object(bench.os, "kill", side_effect=AssertionError("unsafe PID signal")), \
             mock.patch.object(bench.signal, "pidfd_send_signal",
                               wraps=bench.signal.pidfd_send_signal) as send_signal:
            with self.assertRaises(KeyboardInterrupt):
                bench.timed_process([sys.executable, "-c", "pass"])
            send_signal.assert_called_once()

    def test_pidfd_open_failure_cleans_up_the_unreaped_child(self):
        with mock.patch.object(bench.os, "pidfd_open", side_effect=OSError("pidfd unavailable")), \
             mock.patch.object(bench.os, "kill", wraps=bench.os.kill) as kill:
            with self.assertRaisesRegex(OSError, "pidfd unavailable"):
                bench.timed_process([sys.executable, "-c", "import time; time.sleep(30)"])
            kill.assert_called_once()
            with self.assertRaises(ProcessLookupError):
                os.kill(kill.call_args.args[0], 0)

    def test_timed_process_reports_stderr_and_failure(self):
        program = "import sys; print('problem', file=sys.stderr); sys.exit(7)"
        with self.assertRaisesRegex(RuntimeError, "timed command failed:.*7.*problem"):
            bench.timed_process([sys.executable, "-c", program])


class Attribution(unittest.TestCase):
    def test_stages_follow_the_causal_chain_and_sum_to_the_total(self):
        first, events, frame = movement(0)
        second, more, next_frame = movement(100, scancode=80, seq=5)
        rows = bench.attribute([first, second], events + more, [frame, next_frame])
        self.assertEqual(rows[0]["stage_ms"], {"oracle_launch": 1, "x11_to_provider": 2, "host_pickup": 2,
                                               "host_to_provider": 2, "provider_render": 1,
                                               "display_to_oracle": 2, "oracle_exit": 2})
        # SDL_UpdateWindowSurface returns (11 ms) after the oracle already read the pixel (10 ms): allowed.
        self.assertEqual(rows[0]["concurrent_ms"], {"x11_sync": 1, "provider_forward": 0.5, "host_step": 4,
                                                    "present_call": 3})
        for row in rows:
            self.assertAlmostEqual(sum(row["stage_ms"].values()), row["total_ms"])
        self.assertEqual((rows[1]["total_ms"], rows[1]["oracle_probes"], rows[1]["ticks"]), (12, 3, 1))

    def test_event_arriving_during_the_consuming_step_has_no_pickup_wait(self):
        sample, events, frame = movement(0, arrival=6, tick_start=5, recv=7)
        row = bench.attribute([sample], events, [frame])[0]
        self.assertEqual(row["stage_ms"]["host_pickup"], 0)
        self.assertEqual(row["stage_ms"]["host_to_provider"], 1)
        self.assertAlmostEqual(sum(row["stage_ms"].values()), row["total_ms"])

    def test_matching_skips_other_keys_releases_and_earlier_presses(self):
        sample, events, frame = movement(100)
        stale = dict(events[0], arrival_ns=50 * MS, sent_ns=51 * MS)  # before this injection
        other = dict(events[0], a=80, arrival_ns=101.5 * MS, sent_ns=101.6 * MS)  # another key
        early_frame = dict(frame, seq=3, recv_ns=90 * MS, submit_ns=91 * MS, present_ns=92 * MS)
        rows = bench.attribute([sample], [stale, other] + events, [early_frame, frame])
        self.assertEqual(rows[0]["stage_ms"]["x11_to_provider"], 2)
        self.assertEqual(rows[0]["stage_ms"]["host_to_provider"], 2)

    def test_missing_records_are_errors(self):
        sample, events, frame = movement(0)
        with self.assertRaisesRegex(RuntimeError, "lacks the key event or frame"):
            bench.attribute([sample], events, [])
        with self.assertRaisesRegex(RuntimeError, "lacks the key event or frame"):
            bench.attribute([sample], events[1:], [frame])

    def test_out_of_order_milestones_are_errors(self):
        sample, events, frame = movement(0, observed=7.5)  # the pixel before SDL_UpdateWindowSurface began
        with self.assertRaisesRegex(RuntimeError, "causal order"):
            bench.attribute([sample], events, [frame])

    def test_each_movement_needs_the_next_frame_of_one_window(self):
        first, events, frame = movement(0)
        second, more, next_frame = movement(100, seq=6)
        with self.assertRaisesRegex(RuntimeError, "next provider frame"):
            bench.attribute([first, second], events + more, [frame, next_frame])
        second, more, next_frame = movement(100, seq=5, pid=42)
        with self.assertRaisesRegex(RuntimeError, "more than one window process"):
            bench.attribute([first, second], events + more, [frame, next_frame])

    def test_summary_names_the_dominant_stage_of_the_slowest_movement(self):
        fast, events, frame = movement(0)
        slow, more, next_frame = movement(100, seq=5, tick_start=5, recv=7, observed=10)
        slow["end_ns"] += 30 * MS  # the oracle took 32 ms to exit
        summary = bench.summarize(bench.attribute([fast, slow], events + more, [frame, next_frame]))
        self.assertEqual(summary["slowest"]["dominant_stage"], "oracle_exit")
        self.assertEqual(summary["slowest"]["total_ms"], 42)
        self.assertEqual(summary["input_to_visible_ms"]["max"], 42)
        self.assertEqual(set(summary["stage_ms"]), set(bench.STAGES))
        self.assertEqual(set(summary["concurrent_ms"]), set(bench.CONCURRENT))
        self.assertEqual(len(summary["samples"]), 2)


class TraceRecords(unittest.TestCase):
    def test_filters_sorts_and_ignores_the_line_being_written(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.jsonl"
            lines = [{"stage": "sound_stream", "first_ns": 30}, {"stage": "sound_stream", "first_ns": None},
                     {"stage": "sound_underrun", "first_ns": 20}, {"stage": "sound_stream", "first_ns": 10},
                     {"stage": "sound_stream", "first_ns": 99}]
            path.write_text("".join(json.dumps(line) + "\n" for line in lines) + '{"stage": "sound_str')
            records = bench.trace_records(path, "sound_stream", 10, 50, "first_ns")
            self.assertEqual([record["first_ns"] for record in records], [10, 30])
            self.assertEqual(bench.trace_records(Path(tmp) / "absent", "sound_stream", 0, 1, "first_ns"), [])

    def test_a_corrupt_complete_line_is_an_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.jsonl"
            path.write_text("{not json}\n")
            with self.assertRaises(json.JSONDecodeError):
                bench.trace_records(path, "window_frame", 0, 1, "recv_ns")


if __name__ == "__main__":
    unittest.main()
