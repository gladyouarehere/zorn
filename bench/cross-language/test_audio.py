"""Exercise the audio oracle, timing math and every port in the shared image."""

import os
import sys
import tempfile
import unittest
from pathlib import Path

import audio_bench as audio


class AudioTests(unittest.TestCase):
    def test_oracle_vectors_cover_startup_and_continuous_state(self):
        self.assertEqual(audio.oracle.pcm_sha256(0, 3),
                         "d1f06eeac172593d2647d7b5a790324f2fb2fe1d9436ddb2e4b18654712f8cca")
        self.assertEqual(audio.oracle.pcm_sha256(5, 11),
                         "fa9c38223ba95300cdbbbcf295ef745ad45f91a0f9c35b23be32b61f8738cf14")

    def test_nearest_rank_and_exact_deadline(self):
        times = [2_666_667, 2_666_666, *range(998, 0, -1)]
        stats = audio.latency(times)
        self.assertEqual((stats["p50_ns"], stats["p99_ns"], stats["p99_9_ns"], stats["max_ns"]),
                         (500, 990, 2_666_666, 2_666_667))
        self.assertEqual(stats["deadline_misses"], 1)

    def test_capture_validation_rejects_bad_pcm(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "pcm.raw"
            port = [sys.executable, "-c",
                    "import sys; open(sys.argv[3], 'wb').write(bytes(512)); print('6\\n5')"]
            with self.assertRaisesRegex(ValueError, "PCM SHA-256 mismatch"):
                audio.sample("broken port", port, 0, 1, path, audio.oracle.pcm_sha256(0, 1))

    def test_all_ports_match_every_measured_sample(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp)
            ports = audio.build(out, Path(os.environ["AGENTLANG"]))
            self.assertEqual(set(ports), {"agentlang", "C", "C++", "Rust", "Java G1GC",
                                          "Java ZGC", "Go", "Zig", "Node.js"})
            for warmup, buffers in ((0, 3), (5, 11)):
                expected = audio.oracle.pcm_sha256(warmup, buffers)
                for name, cmd in ports.items():
                    with self.subTest(port=name, warmup=warmup, buffers=buffers):
                        result = audio.sample(name, cmd, warmup, buffers, out / "pcm.raw", expected)
                        report = audio.summarize([result], buffers, expected)
                        self.assertEqual(report["measured_buffers"], buffers)
                        self.assertGreater(report["median_frames_per_second"], 0)


if __name__ == "__main__":
    unittest.main()
