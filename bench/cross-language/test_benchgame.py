"""Exercise every Benchmarks Game port with known and intentionally wrong oracles."""
import os
from pathlib import Path
import tempfile
import unittest

import benchgame_bench as runner


class BenchGameTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.builds, _ = runner.build(Path(tmp.name), Path(os.environ["AGENTLANG"]))

    def test_all_ports_use_runtime_sizes_and_validate_results(self):
        fixtures = {"fannkuch": ((1, 128), (2, 1), (5, 12 * 128 + 7), (7, 229 * 128 + 16)),
                    "spectral": ((1, 1000000000), (10, 1271844019), (100, 1274219991))}
        expected_labels = {"agentlang (gcc)", "agentlang (clang)", "C (gcc)", "C (clang)", "C++ (g++)",
                           "Rust", "Zig (ReleaseSafe)", "Zig (ReleaseFast)", "Go", "Java (HotSpot)",
                           "Node.js (V8)", "LuaJIT", "Python"}
        for name, sizes in fixtures.items():
            native, managed = self.builds[name]
            self.assertEqual(set(native | managed), expected_labels)
            for size, expected in sizes:
                for label, command in (native | managed).items():
                    with self.subTest(workload=name, size=size, implementation=label):
                        result = runner.measure(command, label in native, name, size, expected, 0, 1)
                        self.assertEqual(result["result"], expected)
                        self.assertEqual(len(result["ns_per_step"]), 1)

    def test_every_port_rejects_an_incorrect_oracle(self):
        for name, size in (("fannkuch", 5), ("spectral", 10)):
            native, managed = self.builds[name]
            for label, command in (native | managed).items():
                with self.subTest(workload=name, implementation=label):
                    with self.assertRaisesRegex(RuntimeError, "oracle mismatch"):
                        runner.measure(command, label in native, name, size, 1, 0, 1)

    def test_published_cases_encode_both_fannkuch_values(self):
        self.assertEqual(runner.FANNKUCH[10], (73196, 38))
        self.assertEqual(runner.FANNKUCH[11], (556355, 51))
        self.assertEqual(runner.FANNKUCH[12], (3968050, 65))
        for n, (checksum, flips) in runner.FANNKUCH.items():
            self.assertEqual(divmod(runner.CASES["fannkuch"][n], 128), (checksum + 1, flips))
        self.assertEqual(runner.SPECTRAL, {500: 1274224116, 2000: 1274224152, 5500: 1274224153})


if __name__ == "__main__":
    unittest.main()
