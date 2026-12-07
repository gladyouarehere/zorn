"""Exercise the JavaScript and TypeScript benchmark protocol and oracles."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

import run as runner

HERE = Path(__file__).resolve().parent


class ScriptDetectionTests(unittest.TestCase):
    def test_optional_runtimes_are_discovered_independently(self):
        with tempfile.TemporaryDirectory() as empty, mock.patch.dict(os.environ, {"PATH": empty}):
            tools = runner.script_tools()
            self.assertEqual(tools, {name: None for name in ("node", "bun", "deno", "tsc")})
            self.assertEqual(runner.script_labels(tools), [])
            tools["node"] = "/node"
            self.assertEqual(len(runner.script_labels(tools)), 4)
            tools.update(bun="/bun", deno="/deno")
            self.assertEqual(len(runner.script_labels(tools)), 12)


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT"), "requires the pinned AWFY checkout")
class ScriptBenchmarkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.out = Path(cls.directory.name)
        cls.upstream = Path(os.environ["AWFY_CHECKOUT"])
        cls.tools = runner.script_tools()
        if not cls.tools["node"] or not cls.tools["tsc"]:
            raise AssertionError("Node.js and TypeScript are required")
        if runner.output("git", "-C", cls.upstream, "rev-parse", "HEAD") != runner.UPSTREAM:
            raise AssertionError("AWFY checkout has the wrong revision")
        runner.output(cls.tools["tsc"], *runner.TYPESCRIPT_FLAGS, "--outDir", cls.out,
                      HERE / "CrossLanguageScript.cts")
        cls.launcher = cls.out / "script_rss"
        runner.output("gcc", *runner.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", cls.launcher)
        cls.sources = (cls.out / "CrossLanguageScript.cjs", HERE / "CrossLanguageScript.cts")
        cls.runtimes = [tool for tool in ("node", "bun", "deno") if cls.tools[tool]]

    def command(self, tool, source, name, variant, size, expected, warmup=3, samples=2, upstream=None):
        return runner.script_command(self.launcher, self.tools, tool, source, upstream or self.upstream,
                                     name, variant, size, expected, warmup, samples)

    def test_all_runtimes_and_source_forms_match_shared_oracles(self):
        for tool in self.runtimes:
            for source in self.sources:
                for name, (size, expected, *_) in runner.CASES.items():
                    for variant in ("upstream", "matched"):
                        with self.subTest(runtime=tool, source=source.suffix, name=name, variant=variant):
                            sample = runner.script_sample(self.command(tool, source, name, variant, size, expected))
                            self.assertEqual((sample["result"], sample["result_final"]), (expected, expected))
                            self.assertEqual(len(sample["warmup_ns"]), 3)
                            self.assertEqual(len(sample["steady_ns"]), 2)
                            self.assertEqual(sample["first_ns"], sample["warmup_ns"][0])
                            self.assertGreaterEqual(sample["cold_process_ns"], sample["first_ns"])
                            self.assertGreater(sample["peak_rss_kib"], 0)
                            self.assertIsInstance(sample["sink"], int)
                            self.assertTrue(sample["versions"])

    def test_runtime_inputs_and_checksums_change_after_warmup(self):
        # The alternate call runs in the same process after warming the same functions.
        for tool in self.runtimes:
            for source in self.sources:
                for name, size, expected, alt_size, alt_expected in (
                    ("sieve", 5000, 669, 997, 168),
                    ("queens", 8, 1, 2, 0),
                    ("mandelbrot", 130, 232154, 30, 13243),
                ):
                    for variant in ("upstream", "matched"):
                        if name == "queens" and variant == "upstream":
                            continue  # The upstream Queens kernel fixes its board size at eight.
                        with self.subTest(runtime=tool, source=source.suffix, name=name, variant=variant):
                            command = self.command(tool, source, name, variant, size, expected, 3, 1)
                            output = subprocess.run([*command, "--probe", str(alt_size), str(alt_expected)],
                                                    capture_output=True, text=True, check=True).stdout
                            first, last = map(json.loads, output.splitlines())
                            self.assertEqual(first["result"], expected)
                            self.assertEqual(last["probe"]["result"], alt_expected)
                            self.assertEqual(last["probe"]["size"], alt_size)
                            probe = last["probe"]
                            expected_sink = (((probe["previous_sink"] ^ probe["checksum"]) * 16777619) ^ alt_size) & 0xffffffff
                            self.assertEqual(probe["sink"], expected_sink)

    def test_node_optimized_code_still_uses_a_new_runtime_input(self):
        command = self.command("node", self.sources[0], "sieve", "matched", 5000, 669, 500, 1)
        command.insert(2, "--trace-opt")
        output = subprocess.run([*command, "--probe", "997", "168"],
                                capture_output=True, text=True, check=True).stdout
        self.assertTrue(any("matchedSieve" in line and "completed" in line.lower() and
                            ("optimizing" in line.lower() or "compiling" in line.lower())
                            for line in output.splitlines()), output)
        records = [json.loads(line) for line in output.splitlines() if line.startswith('{"result')]
        self.assertEqual(records[-1]["probe"]["result"], 168)

    def test_wrong_preflight_and_intermediate_oracles_fail(self):
        with self.assertRaisesRegex(RuntimeError, "preflight failed"):
            runner.script_sample(self.command("node", self.sources[0], "sieve", "matched", 5000, 0))
        fake = self.out / "fixture" / "benchmarks/JavaScript"
        fake.mkdir(parents=True, exist_ok=True)
        for bad_call in (2, 3, 4):
            (fake / "sieve.js").write_text(
                "let calls = 0; exports.newInstance = () => ({sieve() { "
                f"return ++calls === {bad_call} ? 0 : 669; "
                "}});\n")
            command = self.command("node", self.sources[0], "sieve", "upstream", 5000, 669,
                                   warmup=1, samples=1, upstream=self.out / "fixture")
            with self.subTest(bad_call=bad_call), self.assertRaisesRegex(RuntimeError, "oracle mismatch"):
                runner.script_sample(command)

    def test_upstream_queens_rejects_an_invalid_written_board(self):
        fake = self.out / "bad-board" / "benchmarks/JavaScript"
        fake.mkdir(parents=True, exist_ok=True)
        (fake / "queens.js").write_text(
            "exports.newInstance = () => ({queenRows: [], queens() { this.queenRows = Array(8).fill(0); "
            "return true; }, benchmark() { return this.queens(); }});\n")
        command = self.command("node", self.sources[0], "queens", "upstream", 8, 1,
                               upstream=self.out / "bad-board")
        with self.assertRaisesRegex(RuntimeError, "invalid queen board"):
            runner.script_sample(command)


if __name__ == "__main__":
    unittest.main()
