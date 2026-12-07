#!/usr/bin/env python3
"""Regression checks for the Linux application benchmark's measurement protocol."""
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest import mock

os.environ.setdefault("E2E_TMP", tempfile.gettempdir())
os.environ.setdefault("AGENTLANG", sys.executable)
os.environ.setdefault("AGENTLANG_HOST", sys.executable)

import linux_application as bench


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
        with tempfile.TemporaryDirectory() as directory:
            pid_path = Path(directory) / "pid"
            program = ("import os, pathlib, sys, time; "
                       "pathlib.Path(sys.argv[1]).write_text(str(os.getpid())); time.sleep(30)")
            start = time.monotonic()
            with self.assertRaisesRegex(RuntimeError, "exceeded 0.4 seconds"):
                bench.timed_process([sys.executable, "-c", program, str(pid_path)], timeout=0.4)
            self.assertLess(time.monotonic() - start, 10)
            pid = int(pid_path.read_text())
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)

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


if __name__ == "__main__":
    unittest.main()
