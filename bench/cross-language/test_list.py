"""Exercise the List oracle and separate memory probes across implementations."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import run as common


class ListTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                         "requires the shared benchmark container")
    def test_all_implementations_report_oracles_samples_and_memory(self):
        command = [sys.executable, "-IB", str(HERE / "list_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--rounds", "1", "--samples", "2", "--warmup", "2"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual((report["list_lengths"], report["expected"]), ([15, 10, 6], 10))
        languages = {"agentlang (arena)", "C++ (upstream)", "C++ (matched arena)", "Rust", "Go",
                     "Java (upstream)", "Node.js (upstream)", "Python (upstream)"}
        self.assertEqual(set(report["implementations"]), languages)
        self.assertEqual(set(report["memory"]), languages)
        for language, result in report["implementations"].items():
            with self.subTest(implementation=language):
                run, = result["runs"]
                self.assertEqual((run["result"], run["result_final"]), (10, 10))
                self.assertEqual(len(run["ns_per_step"]), 2)
                self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                self.assertGreater(run["peak_rss_kib"], 0)
                memory = report["memory"][language]
                self.assertEqual(memory["result"], 10)
                metric = "peak_domain_bytes" if language.startswith("agentlang") else "peak_heap_bytes"
                self.assertGreater(memory[metric], 0)
                if "baseline_heap_bytes" in memory:
                    self.assertGreaterEqual(memory[metric], memory["baseline_heap_bytes"])

    @unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                         "requires the shared benchmark container")
    def test_agentlang_follows_links_for_other_input_lengths(self):
        # These exercises cover both recursive and immediate-return branches of tail.
        source = (HERE / "list.al").read_text()
        cases = ((9, 6, 3, 6), (2, 4, 1, 1))
        with tempfile.TemporaryDirectory(prefix="al-list-test-") as temporary:
            out = Path(temporary)
            steady = common.steady
            host = out / "host"
            common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                          ROOT / "bench/harness/bench_host.c",
                          *(ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES),
                          *(ROOT / "providers" / name for name in steady.PROVIDER_SOURCES),
                          "-o", host, "-pthread", "-ldl", "-lm")
            for i, (x, y, z, expected) in enumerate(cases):
                with self.subTest(lengths=(x, y, z)):
                    variant = source
                    for name, old, new in zip(("x", "y", "z"), (15, 10, 6), (x, y, z)):
                        variant = variant.replace(f"let {name} = make_list(inout nodes, {old});",
                                                  f"let {name} = make_list(inout nodes, {new});")
                    variant = variant.replace("assert count == 10;", f"assert count == {expected};")
                    path, bundle = out / f"list{i}.al", out / f"list{i}.albundle"
                    path.write_text(variant)
                    common.output(os.environ["AGENTLANG"], "--json", "build", path, "-o", bundle,
                                  env={**os.environ, "CC": "gcc"})
                    manifest = json.loads((bundle / "manifest.json").read_text())
                    result = json.loads(common.output(host, "domain", bundle / manifest["binary"],
                                                      "--steps", "1", "--samples", "2", "--warmup", "1", "--validate", "1"))
                    self.assertEqual((result["result"], result["result_final"]), (expected, expected))
