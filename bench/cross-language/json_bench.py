#!/usr/bin/env python3
"""Compare recursive-descent AWFY Json parsers on one Linux CPU."""
import argparse
import ast
import hashlib
import importlib.util
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import run as common
from storage_bench import stats

EXPECTED = 156
FIXTURE_SHA256 = "8f84f5fdc609a6d7179089249212a39588030852719d951db2d178820b70a7d8"


def fixture_from_upstream(upstream):
    python = upstream / "benchmarks/Python/json.py"
    module = ast.parse(python.read_text(encoding="utf-8"))
    fixture = next(ast.literal_eval(node.value) for node in module.body
                   if isinstance(node, ast.Assign) and any(
                       isinstance(target, ast.Name) and target.id == "_RAP_BENCHMARK_MINIFIED"
                       for target in node.targets))
    js = upstream / "benchmarks/JavaScript/json.js"
    line = next(line for line in js.read_text(encoding="utf-8").splitlines()
                if line.startswith("const RAP_BENCHMARK_MINIFIED = "))
    js_fixture = ast.literal_eval(line.split(" = ", 1)[1].removesuffix(";"))
    java = upstream / "benchmarks/Java/src/Json.java"
    line = next(line for line in java.read_text(encoding="utf-8").splitlines()
                if "private static final String rapBenchmarkMinified = " in line)
    java_fixture = json.loads(line.split(" = ", 1)[1].removesuffix(";"))
    digest = hashlib.sha256(fixture.encode("utf-8")).hexdigest()
    if digest != FIXTURE_SHA256 or fixture != js_fixture or fixture != java_fixture:
        raise ValueError("pinned AWFY fixtures do not match")
    return fixture


def agent_source(fixture):
    # C17 only guarantees 4095 bytes per string literal; keep literals small.
    source = (HERE / "json.al").read_text(encoding="utf-8")
    source, separator, _ = source.partition("\nfn fixture() -> String {")
    if not separator:
        raise ValueError("agentlang fixture function is missing")
    source += "\nfn fixture() -> String {\n    let mut text: String = string_new();\n"
    for i in range(0, len(fixture), 1000):
        source += "    string_push_str(inout text, " + json.dumps(fixture[i:i + 1000], ensure_ascii=False) + ");\n"
    return source + "    return move text;\n}\n"


def python_sample(upstream, warmup, samples):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    spec = importlib.util.spec_from_file_location("awfy_json_benchmark", upstream / "benchmarks/Python/json.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    benchmark = module.Json()

    def kernel():
        root = benchmark.benchmark()
        if not benchmark.verify_result(root):
            raise ValueError("Json oracle mismatch")
        head = root.as_object().get("head")
        first = root.as_object().get("operations").as_array().get(0)
        if (head.as_object().get("requestCounter").as_string() != "4" or
                not first.is_array() or first.as_array().size() != 2 or
                first.as_array().get(0)._string != "destroy" or first.as_array().get(1)._string != "w54"):
            raise ValueError("Json contents mismatch")
        return EXPECTED

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def sample(command, launcher, samples):
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
         tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        process = subprocess.Popen([launcher, *command], stdout=stdout, stderr=stderr, text=True)
        process.wait()
        stdout.seek(0)
        stderr.seek(0)
        log = stderr.read().splitlines()
        if process.returncode:
            raise RuntimeError(f"Json benchmark failed (exit {process.returncode}):\n" + "\n".join(log))
        result = json.load(stdout)
    marker = "__AL_PEAK_RSS_KIB__="
    if not log or not log[-1].startswith(marker):
        raise RuntimeError("Json benchmark did not report peak RSS")
    result["peak_rss_kib"] = int(log[-1][len(marker):])
    if (result.get("result") != EXPECTED or result.get("result_final") != EXPECTED or
            len(result.get("ns_per_step", [])) != samples or
            any(ns <= 0 for ns in result["ns_per_step"]) or result["peak_rss_kib"] <= 0):
        raise ValueError(f"Json oracle or sample mismatch: {result}")
    return result


def build(out, upstream, cli, warmup, samples, fixture):
    steady = common.steady
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    host = out / "bench_host"
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", out / "storage_rss")
    source = HERE / "json.al"
    if source.read_text(encoding="utf-8") != agent_source(fixture):
        raise ValueError("agentlang fixture differs from the pinned upstream input")
    fixture_path = out / "fixture.json"
    fixture_path.write_text(fixture, encoding="utf-8")
    bundle = out / "json.albundle"
    common.output(cli, "--json", "build", source, "-o", bundle, env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())
    cpp = out / "json-cpp"
    common.output("g++", "-std=c++17", "-O2", "-ffp-contract=off", "-I", upstream / "benchmarks/C++/src",
                  HERE / "json_cpp.cpp", "-o", cpp)
    rust = out / "json-rust"
    common.output("rustc", "--edition=2024", "-C", "opt-level=2", HERE / "json.rs", "-o", rust)
    go = out / "json-go"
    common.output("go", "build", "-o", go, HERE / "json.go")
    classes = out / "java"
    classes.mkdir()
    java_source = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes, "-sourcepath", java_source,
                  java_source / "Json.java", HERE / "JsonJava.java")
    native_args = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup), "--validate", "1"]
    args = [str(warmup), str(samples)]
    commands = {
        "agentlang (fresh domain)": [host, "domain", bundle / manifest["binary"], *native_args],
        "C++ (upstream)": [cpp, fixture_path, *args],
        "Rust": [rust, fixture_path, *args],
        "Go": [go, fixture_path, *args],
        "Java (upstream)": ["java", "-cp", classes, "JsonJava", fixture_path, *args],
        "Node.js (upstream)": ["node", HERE / "json.js", upstream / "benchmarks/JavaScript", *args],
        "Python (upstream)": [sys.executable, "-IB", __file__, "--python-sample", upstream, *args],
    }
    return commands, {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="pinned Are We Fast Yet? checkout")
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=14)
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--warmup", type=int, default=10)
    args = parser.parse_args()
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0:
        parser.error("rounds and samples must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [name for name in ("gcc", "g++", "rustc", "go", "node", "java", "javac") if not shutil.which(name)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        parser.error("checkout must be at " + common.UPSTREAM)
    dirs = ["benchmarks/C++/src", "benchmarks/Python", "benchmarks/JavaScript", "benchmarks/Java/src"]
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *dirs):
        parser.error("upstream source directories have local changes")
    fixture = fixture_from_upstream(upstream)
    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions["go"] = common.output("go", "version")
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    files = [HERE / name for name in ("json.al", "json.rs", "json.go", "json.js", "json_cpp.cpp",
                                      "JsonJava.java", "json_bench.py", "storage_rss.c")]
    files.append(ROOT / "bench/harness/bench_host.c")
    byte_count = len(fixture.encode("utf-8"))
    status = common.output("git", "-C", ROOT, "status", "--porcelain", "--untracked-files=normal",
                           env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"})
    report = {"upstream": common.UPSTREAM, "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
              "project_worktree_dirty": bool(status), "started_utc": datetime.now(timezone.utc).isoformat(),
              "fixture_sha256": FIXTURE_SHA256, "fixture_bytes": byte_count, "cpu": args.cpu, "rounds": args.rounds,
              "samples_per_round": args.samples, "warmup": args.warmup, "expected": EXPECTED, "tools": versions,
              "build_flags": {"C++": ["-std=c++17", "-O2", "-ffp-contract=off"],
                              "Rust": ["--edition=2024", "-C", "opt-level=2"], "Go": ["go", "build"]},
              "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files}}
    with tempfile.TemporaryDirectory(prefix="al-json-") as temporary:
        out = Path(temporary)
        commands, report["bundle"] = build(out, upstream, args.agentlang.resolve(), args.warmup, args.samples, fixture)
        os.sched_setaffinity(0, {args.cpu})
        report["conditions_before"] = common.conditions(args.cpu)
        languages = list(commands)
        runs = {language: [] for language in languages}
        report["order"] = []
        for round_number in range(args.rounds):
            order = languages if (round_number // len(languages)) % 2 == 0 else languages[::-1]
            offset = round_number % len(languages)
            order = order[offset:] + order[:offset]
            report["order"].append(order)
            for language in order:
                runs[language].append(sample(commands[language], out / "storage_rss", args.samples))
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
        report["implementations"] = {}
        for language, results in runs.items():
            latency = stats([ns for run in results for ns in run["ns_per_step"]])
            report["implementations"][language] = {
                "latency_ns": latency,
                "mib_per_second_at_median": byte_count * 1e9 / latency["median"] / (1024 * 1024),
                "peak_rss_kib": stats([run["peak_rss_kib"] for run in results]),
                "runs": results,
            }
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]))))
    else:
        main()
