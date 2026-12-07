#!/usr/bin/env python3
"""Compare AWFY DeltaBlue constraint solver implementations across problem sizes."""
import argparse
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
sys.path.insert(0, str(HERE))
import run as common
from storage_bench import stats

ROOT = HERE.parents[1]
DEFAULT_SIZES = (100, 500, 1000)


def chain_oracle(n):
    # Sum of vars[n].value across i=0..99 (4950) plus plan.size() (n + 1).
    return 4950 + n + 1


def projection_oracle(n):
    # dst after test 1 (1170) + src after test 2 (5) + sum of dests[0..n-2]
    # after test 3 ((i+1)*5 + 1000) and test 4 ((i+1)*5 + 2000).
    return 1175 + (5 * n + 3000) * (n - 1)


def packed_oracle(n):
    return (chain_oracle(n) << 32) | projection_oracle(n)


def parse_sizes(text):
    sizes = []
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        value = int(part)
        if value < 1:
            raise argparse.ArgumentTypeError("sizes must be positive integers")
        sizes.append(value)
    if not sizes:
        raise argparse.ArgumentTypeError("at least one size is required")
    return tuple(sizes)


def replace_once(path, old, new):
    text = path.read_text(encoding="utf-8")
    if text.count(old) != 1:
        raise ValueError(f"unexpected pinned source {path.name}: {old!r}")
    path.write_text(text.replace(old, new), encoding="utf-8")


def prepare_upstream(out, upstream):
    """Copy pinned upstream DeltaBlue sources and return exact numeric oracles."""
    cpp = out / "cpp"
    cpp.mkdir()
    cpp_src = upstream / "benchmarks/C++/src"
    for name in ("deltablue.h", "deltablue.cpp"):
        shutil.copyfile(cpp_src / name, cpp / name)
    header = cpp / "deltablue.h"
    replace_once(header, "  static void chainTest(int32_t n) {",
                 "  static uint64_t chainTest(int32_t n) {")
    replace_once(
        header,
        """    for (int32_t i = 0; i < 100; i += 1) {
      vars[0]->setValue(i);
      plan->execute();
      if (vars[n]->getValue() != i) {
        throw Error("Chain test failed!");
      }
    }
    editC->destroyConstraint(&planner);
    delete plan;
    delete[] vars;
    ObjectTracker::releaseAll();
  }""",
        """    uint64_t sum = 0;
    for (int32_t i = 0; i < 100; i += 1) {
      vars[0]->setValue(i);
      plan->execute();
      if (vars[n]->getValue() != i) {
        throw Error("Chain test failed!");
      }
      sum += static_cast<uint64_t>(vars[n]->getValue());
    }
    const uint64_t plan_len = static_cast<uint64_t>(plan->size());
    editC->destroyConstraint(&planner);
    delete plan;
    delete[] vars;
    ObjectTracker::releaseAll();
    return sum + plan_len;
  }""",
    )
    replace_once(header, "  static void projectionTest(int32_t n) {",
                 "  static uint64_t projectionTest(int32_t n) {")
    replace_once(
        header,
        """    planner.change(src, 17);
    if (dst->getValue() != 1170) {
      throw Error("Projection test 1 failed!");
    }

    planner.change(dst, 1050);
    if (src->getValue() != 5) {
      throw Error("Projection test 2 failed!");
    }

    planner.change(scale, 5);
    for (int32_t i = 0; i < n - 1; i += 1) {
      Variable* di = *dests.at(i);
      if (di->getValue() != (i + 1) * 5 + 1000) {
        throw Error("Projection test 3 failed!");
      }
    }

    planner.change(offset, 2000);
    for (int32_t i = 0; i < n - 1; i += 1) {
      Variable* di = *dests.at(i);
      if (di->getValue() != (i + 1) * 5 + 2000) {
        throw Error("Projection test 4 failed!");
      }
    }
    ObjectTracker::releaseAll();
    Strength::releaseConstants();
  }""",
        """    uint64_t sum = 0;
    planner.change(src, 17);
    if (dst->getValue() != 1170) {
      throw Error("Projection test 1 failed!");
    }
    sum += static_cast<uint64_t>(dst->getValue());

    planner.change(dst, 1050);
    if (src->getValue() != 5) {
      throw Error("Projection test 2 failed!");
    }
    sum += static_cast<uint64_t>(src->getValue());

    planner.change(scale, 5);
    for (int32_t i = 0; i < n - 1; i += 1) {
      Variable* di = *dests.at(i);
      if (di->getValue() != (i + 1) * 5 + 1000) {
        throw Error("Projection test 3 failed!");
      }
      sum += static_cast<uint64_t>(di->getValue());
    }

    planner.change(offset, 2000);
    for (int32_t i = 0; i < n - 1; i += 1) {
      Variable* di = *dests.at(i);
      if (di->getValue() != (i + 1) * 5 + 2000) {
        throw Error("Projection test 4 failed!");
      }
      sum += static_cast<uint64_t>(di->getValue());
    }
    ObjectTracker::releaseAll();
    Strength::releaseConstants();
    return sum;
  }""",
    )
    replace_once(
        header,
        """  bool inner_benchmark_loop(int32_t innerIterations) override {
    Planner::chainTest(innerIterations);
    Planner::projectionTest(innerIterations);
    return true;
  }""",
        """  uint64_t run_verified(int32_t innerIterations) {
    const uint64_t chain = Planner::chainTest(innerIterations);
    const uint64_t proj = Planner::projectionTest(innerIterations);
    return (chain << 32) | proj;
  }

  bool inner_benchmark_loop(int32_t innerIterations) override {
    (void)run_verified(innerIterations);
    return true;
  }""",
    )

    java = out / "java-src"
    shutil.copytree(upstream / "benchmarks/Java/src/deltablue", java / "deltablue")
    shutil.copyfile(upstream / "benchmarks/Java/src/DeltaBlue.java", java / "DeltaBlue.java")
    planner_java = java / "deltablue/Planner.java"
    replace_once(planner_java, "  public static void chainTest(final int n) {",
                 "  public static long chainTest(final int n) {")
    replace_once(
        planner_java,
        """    for (int i = 0; i < 100; i++) {
      vars[0].setValue(i);
      plan.execute();
      if (vars[n].getValue() != i) {
        throw new RuntimeException("Chain test failed!");
      }
    }
    editC.destroyConstraint(planner);
  }""",
        """    long sum = 0;
    for (int i = 0; i < 100; i++) {
      vars[0].setValue(i);
      plan.execute();
      if (vars[n].getValue() != i) {
        throw new RuntimeException("Chain test failed!");
      }
      sum += vars[n].getValue();
    }
    long planLen = plan.size();
    editC.destroyConstraint(planner);
    return sum + planLen;
  }""",
    )
    replace_once(planner_java, "  public static void projectionTest(final int n) {",
                 "  public static long projectionTest(final int n) {")
    replace_once(
        planner_java,
        """    planner.change(src, 17);
    if (dst.getValue() != 1170) {
      throw new RuntimeException("Projection test 1 failed!");
    }

    planner.change(dst, 1050);
    if (src.getValue() != 5) {
      throw new RuntimeException("Projection test 2 failed!");
    }

    planner.change(scale, 5);
    for (int i = 0; i < n - 1; ++i) {
      if (dests.at(i).getValue() != (i + 1) * 5 + 1000) {
        throw new RuntimeException("Projection test 3 failed!");
      }
    }

    planner.change(offset, 2000);
    for (int i = 0; i < n - 1; ++i) {
      if (dests.at(i).getValue() != (i + 1) * 5 + 2000) {
        throw new RuntimeException("Projection test 4 failed!");
      }
    }
  }""",
        """    long sum = 0;
    planner.change(src, 17);
    if (dst.getValue() != 1170) {
      throw new RuntimeException("Projection test 1 failed!");
    }
    sum += dst.getValue();

    planner.change(dst, 1050);
    if (src.getValue() != 5) {
      throw new RuntimeException("Projection test 2 failed!");
    }
    sum += src.getValue();

    planner.change(scale, 5);
    for (int i = 0; i < n - 1; ++i) {
      int v = dests.at(i).getValue();
      if (v != (i + 1) * 5 + 1000) {
        throw new RuntimeException("Projection test 3 failed!");
      }
      sum += v;
    }

    planner.change(offset, 2000);
    for (int i = 0; i < n - 1; ++i) {
      int v = dests.at(i).getValue();
      if (v != (i + 1) * 5 + 2000) {
        throw new RuntimeException("Projection test 4 failed!");
      }
      sum += v;
    }
    return sum;
  }""",
    )
    replace_once(
        java / "DeltaBlue.java",
        """  @Override
  public boolean innerBenchmarkLoop(final int innerIterations) {
    Planner.chainTest(innerIterations);
    Planner.projectionTest(innerIterations);
    return true;
  }""",
        """  public static long runVerified(final int innerIterations) {
    long chain = Planner.chainTest(innerIterations);
    long proj = Planner.projectionTest(innerIterations);
    return (chain << 32) | (proj & 0xffffffffL);
  }

  @Override
  public boolean innerBenchmarkLoop(final int innerIterations) {
    runVerified(innerIterations);
    return true;
  }""",
    )

    js = out / "js"
    js.mkdir()
    for name in ("deltablue.js", "benchmark.js", "som.js"):
        shutil.copyfile(upstream / "benchmarks/JavaScript" / name, js / name)
    js_file = js / "deltablue.js"
    replace_once(
        js_file,
        """    for (let i = 0; i < 100; i += 1) {
      vars[0].value = i;
      plan.execute();
      if (vars[n].value !== i) {
        throw new Error('Chain test failed!');
      }
    }
    editC.destroyConstraint(planner);
  }""",
        """    let sum = 0;
    for (let i = 0; i < 100; i += 1) {
      vars[0].value = i;
      plan.execute();
      if (vars[n].value !== i) {
        throw new Error('Chain test failed!');
      }
      sum += vars[n].value;
    }
    const planLen = plan.size();
    editC.destroyConstraint(planner);
    return sum + planLen;
  }""",
    )
    replace_once(
        js_file,
        """    planner.change(src, 17);
    if (dst.value !== 1170) {
      throw new Error('Projection test 1 failed!');
    }

    planner.change(dst, 1050);
    if (src.value !== 5) {
      throw new Error('Projection test 2 failed!');
    }

    planner.change(scale, 5);
    for (let i = 0; i < n - 1; i += 1) {
      if (dests.at(i).value !== (i + 1) * 5 + 1000) {
        throw new Error('Projection test 3 failed!');
      }
    }

    planner.change(offset, 2000);
    for (let i = 0; i < n - 1; i += 1) {
      if (dests.at(i).value !== (i + 1) * 5 + 2000) {
        throw new Error('Projection test 4 failed!');
      }
    }
  }""",
        """    let sum = 0;
    planner.change(src, 17);
    if (dst.value !== 1170) {
      throw new Error('Projection test 1 failed!');
    }
    sum += dst.value;

    planner.change(dst, 1050);
    if (src.value !== 5) {
      throw new Error('Projection test 2 failed!');
    }
    sum += src.value;

    planner.change(scale, 5);
    for (let i = 0; i < n - 1; i += 1) {
      const v = dests.at(i).value;
      if (v !== (i + 1) * 5 + 1000) {
        throw new Error('Projection test 3 failed!');
      }
      sum += v;
    }

    planner.change(offset, 2000);
    for (let i = 0; i < n - 1; i += 1) {
      const v = dests.at(i).value;
      if (v !== (i + 1) * 5 + 2000) {
        throw new Error('Projection test 4 failed!');
      }
      sum += v;
    }
    return sum;
  }""",
    )
    replace_once(
        js_file,
        """class DeltaBlue extends Benchmark {
  innerBenchmarkLoop(innerIterations) {
    Planner.chainTest(innerIterations);
    Planner.projectionTest(innerIterations);
    return true;
  }
}""",
        """class DeltaBlue extends Benchmark {
  runVerified(innerIterations) {
    const chain = Planner.chainTest(innerIterations);
    const proj = Planner.projectionTest(innerIterations);
    return chain * 4294967296 + proj;
  }

  innerBenchmarkLoop(innerIterations) {
    this.runVerified(innerIterations);
    return true;
  }
}""",
    )

    py = out / "deltablue.py"
    shutil.copyfile(upstream / "benchmarks/Python/deltablue.py", py)
    replace_once(
        py,
        """        for i in range(100):
            variables[0].value = i
            plan.execute()
            if variables[n].value != i:
                raise Exception("Chain test failed!")

        edit_c.destroy_constraint(planner)""",
        """        total = 0
        for i in range(100):
            variables[0].value = i
            plan.execute()
            if variables[n].value != i:
                raise Exception("Chain test failed!")
            total += int(variables[n].value)

        plan_len = plan.size()
        edit_c.destroy_constraint(planner)
        return total + plan_len""",
    )
    replace_once(
        py,
        """        planner.change(src, 17)
        if dst.value != 1170:
            raise Exception("Projection test 1 failed!")

        planner.change(dst, 1050)
        if src.value != 5:
            raise Exception("Projection test 2 failed!")

        planner.change(scale, 5)
        for i in range(n - 1):
            if dests.at(i).value != (i + 1) * 5 + 1000:
                raise Exception("Projection test 3 failed!")

        planner.change(offset, 2000)
        for i in range(n - 1):
            if dests.at(i).value != (i + 1) * 5 + 2000:
                raise Exception("Projection test 4 failed!")""",
        """        total = 0
        planner.change(src, 17)
        if dst.value != 1170:
            raise Exception("Projection test 1 failed!")
        total += int(dst.value)

        planner.change(dst, 1050)
        if src.value != 5:
            raise Exception("Projection test 2 failed!")
        total += int(src.value)

        planner.change(scale, 5)
        for i in range(n - 1):
            val = dests.at(i).value
            if val != (i + 1) * 5 + 1000:
                raise Exception("Projection test 3 failed!")
            total += int(val)

        planner.change(offset, 2000)
        for i in range(n - 1):
            val = dests.at(i).value
            if val != (i + 1) * 5 + 2000:
                raise Exception("Projection test 4 failed!")
            total += int(val)
        return total""",
    )
    replace_once(
        py,
        """class DeltaBlue(Benchmark):
    def inner_benchmark_loop(self, inner_iterations):
        _Planner.chain_test(inner_iterations)
        _Planner.projection_test(inner_iterations)
        return True""",
        """class DeltaBlue(Benchmark):
    def run_verified(self, inner_iterations):
        chain = _Planner.chain_test(inner_iterations)
        proj = _Planner.projection_test(inner_iterations)
        return (chain << 32) | proj

    def inner_benchmark_loop(self, inner_iterations):
        self.run_verified(inner_iterations)
        return True""",
    )
    return cpp, java, js_file, py


def python_sample(source, upstream, size, warmup, samples, expected):
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    spec = importlib.util.spec_from_file_location("deltablue_reference", source)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    deltablue = module.DeltaBlue()

    def kernel():
        value = deltablue.run_verified(size)
        if value != expected:
            raise ValueError(f"DeltaBlue oracle mismatch: {value} != {expected}")
        return value

    first = kernel()
    for _ in range(warmup):
        kernel()
    times = []
    for _ in range(samples):
        start = time.perf_counter_ns()
        last = kernel()
        times.append(time.perf_counter_ns() - start)
    return {"result": first, "result_final": last, "ns_per_step": times}


def build(out, upstream, cli):
    cpp, java_src, js, py = prepare_upstream(out, upstream)
    steady = common.steady
    host = out / "bench_host"
    sources = [ROOT / "runtime/src" / f"{name}.c" for name in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / name for name in steady.PROVIDER_SOURCES]
    common.output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
                  ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host,
                  "-pthread", "-ldl", "-lm")
    launcher = out / "storage_rss"
    common.output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)

    bundle = out / "deltablue.albundle"
    common.output(cli, "--json", "build", HERE / "deltablue.al", "-o", bundle,
                  env={**os.environ, "CC": "gcc"})
    manifest = json.loads((bundle / "manifest.json").read_text())

    rust = out / "libdeltablue.a"
    common.output("rustc", *common.RUST_FLAGS, HERE / "deltablue.rs", "-o", rust)
    rust_so = out / "rust.so"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-DAWFY_SIZE=100",
                  "-DAWFY_EXPECTED=1", "-DAWFY_KERNEL", HERE / "reference.cpp", rust, "-o", rust_so)

    cpp_so = out / "cpp.so"
    cpp_src = upstream / "benchmarks/C++/src"
    common.output("g++", *common.CPP_FLAGS, "-I", ROOT / "bench/ref", "-I", cpp, "-I", cpp_src,
                  HERE / "deltablue_ref.cpp", cpp / "deltablue.cpp",
                  cpp_src / "memory/object_tracker.cpp", "-o", cpp_so)

    go = out / "deltablue-go"
    common.output("go", "build", "-o", go, HERE / "deltablue.go")

    classes = out / "java-classes"
    classes.mkdir()
    base_java = upstream / "benchmarks/Java/src"
    common.output("javac", "-d", classes,
                  base_java / "Benchmark.java",
                  *sorted((base_java / "som").glob("*.java")),
                  java_src / "DeltaBlue.java",
                  *sorted((java_src / "deltablue").glob("*.java")),
                  HERE / "DeltaBlueJava.java")

    artifacts = {
        "host": host,
        "cell": bundle / manifest["binary"],
        "cpp_so": cpp_so,
        "rust_so": rust_so,
        "go": go,
        "java_classes": classes,
        "js": js,
        "py": py,
        "upstream": upstream,
    }
    bundle_meta = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "compiler_version", "build")}
    return artifacts, launcher, bundle_meta


def commands_for_size(artifacts, size, warmup, java_warmup, samples):
    expected = packed_oracle(size)
    native = ["--steps", "1", "--samples", str(samples), "--warmup", str(warmup),
              "--validate", "1", "--size", str(size)]
    return {
        "agentlang (arena)": [artifacts["host"], "step", artifacts["cell"], *native],
        "C++ (upstream)": [artifacts["host"], "ref", artifacts["cpp_so"], *native],
        "Rust": [artifacts["host"], "ref", artifacts["rust_so"], *native],
        "Go": [artifacts["go"], str(warmup), str(samples), str(size)],
        "Java (upstream)": ["java", *common.JAVA_FLAGS, "-cp", artifacts["java_classes"],
                            "DeltaBlueJava", str(size), str(expected), str(java_warmup), str(samples)],
        "Node.js (upstream)": ["node", HERE / "deltablue.js", artifacts["js"],
                               str(size), str(warmup), str(samples), str(expected)],
        "Python (upstream)": [sys.executable, "-IB", __file__, "--python-sample",
                              artifacts["py"], artifacts["upstream"],
                              str(size), str(warmup), str(samples), str(expected)],
    }


def sample(command, launcher, java, expected):
    wrapped = [launcher, *command]
    if java:
        result = common.java_sample(wrapped)
        result["ns_per_step"] = result["steady_ns"]
        log = result["gc_log"]
    else:
        with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stdout, \
             tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
            process = subprocess.Popen(wrapped, stdout=stdout, stderr=stderr, text=True)
            process.wait()
            stdout.seek(0)
            stderr.seek(0)
            log = stderr.read().splitlines()
            if process.returncode:
                raise RuntimeError(f"DeltaBlue failed (exit {process.returncode}):\n" + "\n".join(log))
            result = json.load(stdout)
    rss = "__AL_PEAK_RSS_KIB__="
    if not log or not log[-1].startswith(rss):
        raise RuntimeError("DeltaBlue did not report peak RSS")
    result["peak_rss_kib"] = int(log.pop()[len(rss):])
    if result.get("result") != expected or result.get("result_final") != expected:
        raise ValueError(f"DeltaBlue oracle mismatch: {result}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", nargs="?", type=Path,
                        default=Path(os.environ["AWFY_CHECKOUT"]) if os.environ.get("AWFY_CHECKOUT") else None,
                        help="pinned Are We Fast Yet? checkout (default: $AWFY_CHECKOUT)")
    parser.add_argument("--agentlang", type=Path,
                        default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", type=parse_sizes, default=DEFAULT_SIZES,
                        help="comma-separated problem sizes (default: 100,500,1000)")
    parser.add_argument("--rounds", type=int, default=7)
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--warmup", type=int, default=15)
    parser.add_argument("--java-warmup", type=int, default=300,
                        help="maximum Java warmup calls, including the first")
    args = parser.parse_args()
    if args.upstream is None:
        parser.error("upstream AWFY checkout path is required (or set AWFY_CHECKOUT)")
    if args.rounds < 1 or args.samples < 1 or args.warmup < 0 or args.java_warmup < 1:
        parser.error("rounds, samples and java-warmup must be positive; warmup must be nonnegative")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    missing = [tool for tool in ("gcc", "g++", "rustc", "go", "node", "java", "javac") if not shutil.which(tool)]
    if missing:
        parser.error("missing tools: " + ", ".join(missing))
    upstream = args.upstream.resolve()
    if common.output("git", "-C", upstream, "rev-parse", "HEAD") != common.UPSTREAM:
        parser.error("checkout must be at " + common.UPSTREAM)
    dirs = ["benchmarks/C++/src", "benchmarks/Java/src", "benchmarks/JavaScript", "benchmarks/Python"]
    if common.output("git", "-C", upstream, "status", "--porcelain", "--", *dirs):
        parser.error("upstream source directories have local changes")

    versions = {name: common.output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc", "node")}
    versions["go"] = common.output("go", "version")
    versions.update({name: common.output(name, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                     for name in ("java", "javac")})
    versions["python"] = platform.python_implementation() + " " + platform.python_version()
    names = ("deltablue.al", "deltablue.rs", "deltablue.go", "deltablue.js", "deltablue_ref.cpp",
             "DeltaBlueJava.java", "deltablue_bench.py", "reference.cpp", "storage_rss.c",
             "run.py", "storage_bench.py")
    files = [HERE / name for name in names] + [ROOT / "bench/harness/bench_host.c"]
    report = {
        "upstream": common.UPSTREAM,
        "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "started_utc": datetime.now(timezone.utc).isoformat(),
        "kernel": platform.release(),
        "cpu": args.cpu,
        "sizes": list(args.sizes),
        "rounds": args.rounds,
        "samples_per_round": args.samples,
        "warmup": args.warmup,
        "java_warmup_cap": args.java_warmup,
        "flags": {
            "cpp": common.CPP_FLAGS,
            "rust": common.RUST_FLAGS,
            "host": common.steady.HOST_FLAGS,
            "java": common.JAVA_FLAGS,
        },
        "tools": versions,
        "sha256": {str(f.relative_to(ROOT)): hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
        "sizes_results": {},
    }
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-deltablue-") as temporary:
        artifacts, launcher, report["bundle"] = build(Path(temporary), upstream, args.agentlang.resolve())
        report["conditions_before"] = common.conditions(args.cpu)
        for size in args.sizes:
            commands = commands_for_size(artifacts, size, args.warmup, args.java_warmup, args.samples)
            languages = list(commands)
            runs = {language: [] for language in languages}
            order_log = []
            expected = packed_oracle(size)
            for number in range(args.rounds):
                order = common.rotation(languages, number)
                order_log.append(order)
                for language in order:
                    result = sample(commands[language], launcher, language == "Java (upstream)", expected)
                    if len(result["ns_per_step"]) != args.samples:
                        raise ValueError(f"{language} (size {size}): incorrect sample count")
                    if any(ns <= 0 for ns in result["ns_per_step"]):
                        raise ValueError(f"{language} (size {size}): nonpositive timing sample")
                    if result["peak_rss_kib"] <= 0:
                        raise ValueError(f"{language} (size {size}): invalid peak RSS")
                    runs[language].append(result)
            report["sizes_results"][str(size)] = {
                "size": size,
                "expected_chain": chain_oracle(size),
                "expected_projection": projection_oracle(size),
                "expected_packed": expected,
                "order": order_log,
                "implementations": {
                    language: {
                        "latency_ns": stats([ns for run in runs_for_language for ns in run["ns_per_step"]]),
                        "peak_rss_kib": stats([run["peak_rss_kib"] for run in runs_for_language]),
                        "runs": runs_for_language,
                    }
                    for language, runs_for_language in runs.items()
                },
            }
        report["conditions_after"] = common.conditions(args.cpu)
        if report["conditions_before"] != report["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) == 8 and sys.argv[1] == "--python-sample":
        print(json.dumps(python_sample(
            Path(sys.argv[2]), Path(sys.argv[3]),
            int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]), int(sys.argv[7]),
        )))
    else:
        main()
