"""Exercise both published .NET modes against independent AWFY oracles."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import compiled_bench
import sweep


@unittest.skipUnless(shutil.which("dotnet"), "requires the .NET SDK")
class DotnetAdapterTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        tools = {"dotnet": shutil.which("dotnet"), "sbcl": None, "ocamlopt": None}
        artifacts, _ = compiled_bench.build(Path(cls.directory.name), tools)
        cls.commands = list(artifacts.values())

    def test_oracles_and_protocol(self):
        for binary in self.commands:
            for name, variant, size in (
                ("sieve", "upstream", 5000), ("sieve", "matched", 997),
                ("queens", "upstream", 8), ("queens", "matched", 4),
                ("queens", "matched", 2), ("mandelbrot", "upstream", 130),
                ("mandelbrot", "matched", 7), ("permute", "upstream", 6),
                ("permute", "matched", 7),
            ):
                with self.subTest(binary=binary, name=name, variant=variant, size=size):
                    expected = sweep.ORACLES[name](size)[0]
                    command = [*map(str, binary), name, variant, str(size), str(expected), "2", "2"]
                    verify = subprocess.run(command + ["--verify-only"], capture_output=True, text=True, check=True)
                    line = json.loads(verify.stdout)
                    self.assertEqual(line["result"], expected)
                    self.assertIsInstance(line["sink"], int)
                    run = subprocess.run(command, capture_output=True, text=True, check=True)
                    started, first, final = map(json.loads, run.stdout.splitlines())
                    self.assertEqual(started, {"started": True})
                    self.assertEqual(first["result"], expected)
                    self.assertEqual(final["result_final"], expected)
                    self.assertEqual(len(final["warmup_ns"]), 2)
                    self.assertEqual(first["first_ns"], final["warmup_ns"][0])
                    self.assertEqual(len(final["steady_ns"]), 2)
                    self.assertTrue(all(t > 0 for t in final["warmup_ns"] + final["steady_ns"]))
                    self.assertIsInstance(final["warmup_stable"], bool)
                    self.assertEqual(final["runtime"]["engine"], "dotnet")
                    self.assertIn(final["runtime"]["mode"], ("CoreCLR", "NativeAOT"))
                    self.assertEqual(final["runtime"]["jit_enabled"], final["runtime"]["mode"] == "CoreCLR")
                    command[-3] = str(expected + 1)
                    for extra in ([], ["--verify-only"]):
                        bad = subprocess.run(command + extra, capture_output=True, text=True)
                        self.assertNotEqual(bad.returncode, 0)
                        self.assertIn("oracle mismatch", bad.stderr)
                        self.assertEqual(bad.stdout, "" if extra else '{"started":true}\n')

    def test_invalid_inputs(self):
        for binary in self.commands:
            for args in (["queens", "upstream", "4", "1", "1", "1"],
                         ["sieve", "matched", "0", "0", "1", "1"],
                         ["sieve", "matched", "5", "3", "0", "1"],
                         ["permute", "matched", "6", "8660", "1", "0"],
                         ["sieve", "matched", "05", "3", "1", "1"]):
                with self.subTest(binary=binary, args=args):
                    self.assertNotEqual(subprocess.run([*map(str, binary), *args], capture_output=True).returncode, 0)
