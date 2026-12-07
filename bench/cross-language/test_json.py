#!/usr/bin/env python3
"""AWFY Json parser and seven-language integration checks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import json_bench as bench

CASE = r''' {"array":[null,true,false,-12.5e+2,"A\n\"B","λ",{},[]],"dup":1,"dup":2} '''
STEP = r'''
fn json.step(inout s: State, dt: f64) -> void {
    let root = parse(inout s);
    whitespace(inout s);
    assert s.pos == string_len(in s.input);
    let list = member(in s, root, in string_from("array"));
    let index = array_index(in s, list);
    assert seq_len(in s.arrays[index]) == 8;
    let n0 = s.arrays[index][0];
    let n1 = s.arrays[index][1];
    let n2 = s.arrays[index][2];
    let n3 = s.arrays[index][3];
    let n4 = s.arrays[index][4];
    let n5 = s.arrays[index][5];
    let n6 = s.arrays[index][6];
    let n7 = s.arrays[index][7];
    match s.nodes[n0].value { JsonValue::Null => {}, _ => { assert false; }, }
    match s.nodes[n1].value { JsonValue::Boolean(v) => { assert v; }, _ => { assert false; }, }
    match s.nodes[n2].value { JsonValue::Boolean(v) => { assert !v; }, _ => { assert false; }, }
    match s.nodes[n3].value {
        JsonValue::Number(v) => { assert string_eq(in s.texts[v], in string_from("-12.5e+2")); },
        _ => { assert false; },
    }
    expect_text(in s, n4, in string_from("A\n\"B"));
    expect_text(in s, n5, in string_from("λ"));
    let empty_object = object_index(in s, n6);
    let empty_array = array_index(in s, n7);
    assert seq_len(in s.objects[empty_object]) == 0;
    assert seq_len(in s.arrays[empty_array]) == 0;
    let duplicate = member(in s, root, in string_from("dup"));
    match s.nodes[duplicate].value {
        JsonValue::Number(v) => { assert string_eq(in s.texts[v], in string_from("2")); },
        _ => { assert false; },
    }
    s.checksum = 156;
}
'''


@unittest.skipUnless(os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG"),
                     "requires the shared benchmark image and pinned checkout")
class JsonTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="json-tests-")
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.out = Path(cls.tmp.name)
        cls.host = cls.out / "bench_host"
        cls.launcher = cls.out / "storage_rss"
        cls.cli = Path(os.environ["AGENTLANG"])
        steady = bench.common.steady
        sources = [bench.ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
        providers = [bench.ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
        bench.common.output("gcc", *steady.HOST_FLAGS, "-I", bench.ROOT / "runtime/include", "-I", bench.ROOT / "bench/ref",
                            bench.ROOT / "bench/harness/bench_host.c", *sources, *providers,
                            "-o", cls.host, "-pthread", "-ldl", "-lm")
        bench.common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", cls.launcher)

    def run_agent(self, fixture, name):
        generated = bench.agent_source(fixture)
        before = generated.split("\nfn json.step(", 1)[0]
        fixture_function = "\nfn fixture()" + generated.split("\nfn fixture()", 1)[1]
        source = self.out / (name + ".al")
        source.write_text(before + STEP + fixture_function, encoding="utf-8")
        bundle = self.out / (name + ".albundle")
        subprocess.run([self.cli, "--json", "build", source, "-o", bundle], check=True, capture_output=True, text=True)
        manifest = json.loads((bundle / "manifest.json").read_text())
        return subprocess.run([self.host, "domain", bundle / manifest["binary"], "--steps", "1", "--samples", "1",
                               "--warmup", "0", "--validate", "1"], capture_output=True, text=True)

    def test_agentlang_tree_preserves_nested_values_and_rejects_bad_input(self):
        result = self.run_agent(CASE, "valid")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(json.loads(result.stdout)["result"], 156)
        invalid = self.run_agent('[1,]', "invalid")
        self.assertNotEqual(invalid.returncode, 0, invalid.stdout + invalid.stderr)

    def test_rust_and_go_parser_contracts(self):
        rust = self.out / "json-rust-tests"
        subprocess.run(["rustc", "--edition=2024", "--test", HERE / "json.rs", "-o", rust], check=True)
        subprocess.run([rust], check=True, capture_output=True, text=True)
        subprocess.run(["go", "test", HERE / "json.go", HERE / "json_go_test.go"], check=True, capture_output=True, text=True)

    def test_bad_oracle_or_sample_is_rejected(self):
        for first, last, times in ((0, 156, [1, 2]), (156, 0, [1, 2]), (156, 156, [1]),
                                   (156, 156, [1, 0])):
            payload = json.dumps({"result": first, "result_final": last, "ns_per_step": times})
            with self.subTest(first=first, last=last, times=times), self.assertRaises(ValueError):
                bench.sample([sys.executable, "-c", "print(" + repr(payload) + ")"], self.launcher, 2)

    def test_all_seven_implementations_report_latency_throughput_and_rss(self):
        command = [sys.executable, "-IB", str(HERE / "json_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--agentlang", self.cli, "--rounds", "1", "--samples", "2", "--warmup", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["fixture_sha256"], bench.FIXTURE_SHA256)
        self.assertEqual(report["fixture_bytes"], 25820)
        self.assertEqual(set(report["implementations"]), {
            "agentlang (fresh domain)", "C++ (upstream)", "Rust", "Go", "Java (upstream)",
            "Node.js (upstream)", "Python (upstream)"})
        for name, result in report["implementations"].items():
            with self.subTest(implementation=name):
                run = result["runs"][0]
                self.assertEqual((run["result"], run["result_final"]), (156, 156))
                self.assertEqual(len(run["ns_per_step"]), 2)
                self.assertTrue(all(ns > 0 for ns in run["ns_per_step"]))
                self.assertGreater(result["mib_per_second_at_median"], 0)
                self.assertGreater(run["peak_rss_kib"], 0)


if __name__ == "__main__":
    unittest.main()
