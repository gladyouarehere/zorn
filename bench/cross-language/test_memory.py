#!/usr/bin/env python3
"""Memory-suite measurement and cross-language workload checks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import memory_bench as memory


class MemoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.watch = Path(cls.temporary.name) / "watch"
        subprocess.check_call(["gcc", "-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                               str(HERE / "memory/watch.c"), "-o", str(cls.watch)])

    def test_percentiles_are_nearest_rank_and_preserve_tail(self):
        summary = memory.stats(list(range(1, 1001)))
        self.assertEqual((summary["median"], summary["p99"], summary["p99_9"], summary["max"]),
                         (500.5, 990, 999, 1000))
        with self.assertRaises(ValueError):
            memory.stats([])

    def test_gc_pause_parser_ignores_concurrent_phases(self):
        pause = "[23ms][info][gc] GC(0) Pause Young (Normal) 32M->2M(512M) 1.234ms"
        concurrent = "[23ms][info][gc] GC(0) Concurrent Mark 4.500ms"
        self.assertEqual(float(memory.GC_PAUSE.search(pause).group(1)), 1.234)
        self.assertIsNone(memory.GC_PAUSE.search(concurrent))
        go = "gc 2 @0.123s 4%: 0.021+0.70+0.014 ms clock, 0.2+0.1/1.2/0.0+0.1 ms cpu"
        self.assertEqual(memory.GO_GC.search(go).groups(), ("0.021", "0.014"))

    def test_bad_checkpoint_is_rejected(self):
        program = 'print(\'{"phase":"retained","checksum":0}\', flush=True); input()'
        with self.assertRaisesRegex(ValueError, "incorrect retained checkpoint"):
            memory.sample(self.watch, [sys.executable, "-c", program], 256, 0, 1, "bad")

    def test_child_peak_does_not_inherit_the_python_parents_high_water(self):
        payload = bytearray(64 * memory.MIB)
        payload[::4096] = b"x" * len(payload[::4096])
        result = subprocess.run([self.watch, "/bin/true"], capture_output=True, text=True, check=True)
        self.assertGreater(json.loads(result.stdout)["pid"], 0)
        peak = int(result.stderr.split(memory.RSS_MARKER)[-1])
        self.assertLess(peak, len(payload) // 1024)

    def test_all_languages_build_and_measure_real_live_tables(self):
        command = [sys.executable, "-IB", str(HERE / "memory_bench.py"),
                   "--agentlang", os.environ["AGENTLANG"], "--sizes", "1", "--samples", "2", "--warmup", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        runs = report["runs"]["1"]
        expected = {"agentlang", "C++", "Rust", "Zig", "Go", "Node.js", "Python"}
        expected |= {f"Java {gc} {profile}" for gc in ("G1GC", "ZGC", "SerialGC")
                     for profile in ("default", "tuned")}
        self.assertEqual(set(runs), expected)
        for name, entries in runs.items():
            with self.subTest(implementation=name):
                run = entries[0]
                self.assertEqual(run["checksum"], 768)
                self.assertEqual(len(run["cycle_ns"]), 2)
                self.assertGreater(run["peak_rss_kib"], 0)
                self.assertGreater(run["allocation_mib_per_second"], 0)
                retained = run["checkpoints"]["retained"]
                transient = run["checkpoints"]["transient"]
                self.assertEqual((retained["checksum"], transient["checksum"]), (768, 768))
                self.assertGreaterEqual(retained["pss_kib"], 1024)
                self.assertGreaterEqual(transient["pss_kib"], 2048)
                if name == "agentlang":
                    # The native cell has no GC that can release unrelated heap
                    # pages between checkpoints, unlike the managed runtimes.
                    self.assertGreaterEqual(transient["pss_kib"] - retained["pss_kib"], 512)
                    for point in (retained, transient):
                        self.assertGreaterEqual(point["domain_bytes"], memory.MIB)
                        self.assertGreaterEqual(point["domain_overhead_ratio"], 0)
                    self.assertEqual(len(run["release_ns"]), 2)
                if name.startswith("Java "):
                    self.assertIn("gc_pause_ns", run)


if __name__ == "__main__":
    unittest.main()
