"""Verify that each Bounce implementation checks the oracle for timed samples."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                     "requires the shared benchmark container")
class BounceTests(unittest.TestCase):
    def test_all_implementations_report_the_exact_count(self):
        command = [sys.executable, "-IB", str(HERE / "bounce_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--rounds", "1", "--samples", "3", "--warmup", "2"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual((report["balls"], report["ticks"], report["expected"]), (100, 50, 1331))
        self.assertEqual(set(report["implementations"]), {
            "agentlang", "C++ (upstream)", "C++ (matched)", "Rust", "Go",
            "Java (upstream)", "Node.js (upstream)", "Python (upstream)",
        })
        for language, result in report["implementations"].items():
            with self.subTest(implementation=language):
                run, = result["runs"]
                self.assertEqual((run["result"], run["result_final"]), (1331, 1331))
                self.assertEqual(len(run["ns_per_step"]), 3)
                self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))

    def test_script_adapters_reject_a_wrong_intermediate_sample(self):
        with tempfile.TemporaryDirectory() as temporary:
            upstream = Path(temporary)
            node = upstream / "benchmarks/JavaScript"
            python = upstream / "benchmarks/Python"
            node.mkdir(parents=True)
            python.mkdir(parents=True)
            (node / "bounce.js").write_text(
                "exports.newInstance = () => {\n"
                "  let calls = 0;\n"
                "  return { benchmark: () => ++calls === 2 ? 1330 : 1331 };\n"
                "};\n")
            (python / "bounce.py").write_text(
                "class Bounce:\n"
                "    calls = 0\n"
                "    def benchmark(self):\n"
                "        self.calls += 1\n"
                "        return 1330 if self.calls == 2 else 1331\n")
            commands = {
                "Node.js": ["node", HERE / "bounce.js", node, "0", "2"],
                "Python": [sys.executable, "-IB", HERE / "bounce_bench.py", "--python-sample", upstream, "0", "2"],
            }
            for language, command in commands.items():
                with self.subTest(implementation=language):
                    process = subprocess.run(command, capture_output=True, text=True)
                    self.assertNotEqual(process.returncode, 0)
                    self.assertIn("Bounce oracle mismatch: 1330", process.stderr)
