#!/usr/bin/env python3
"""Time complete, oracle-checked AWFY kernels on one Linux CPU."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path[:0] = [str(HERE), str(ROOT / "bench/steady")]
import compiled_bench
import dynamic_bench
import go_bench
import steady
import sweep

UPSTREAM = "715573ac44d59a449eea593ceb3709fcb6b0cbf1"
# Size, upstream verification result, native steps, native warmup, python steps, python warmup.
# Native batches target >= 10 ms per sample after warmup to avoid cold-frequency spikes.
CASES = {
    "sieve": (5000, 669, 2048, 128, 32, 4),
    "queens": (8, 1, 1024, 64, 32, 4),
    "mandelbrot": (130, 232154, 8, 4, 4, 2),
    "permute": (6, 8660, 1024, 64, 32, 4),
}
CPP_FLAGS = ["-std=c++17", "-O2", "-ffp-contract=off", "-fPIC", "-shared", "-fvisibility=hidden"]
C_FLAGS = {level: [f"-O{level}" if flag == "-O2" else flag for flag in steady.SHIPPED_FLAGS]
           for level in (2, 3)}
RUST_FLAGS = ["--edition=2024", "-C", "opt-level=2", "-C", "relocation-model=pic", "--crate-type=staticlib"]
ZIG_FLAGS = ["-target", "native", "-mcpu", "baseline", "-fPIC", "-fcompiler-rt"]
ZIG_MODES = ("ReleaseSafe", "ReleaseFast")
ZIG_LINK_FLAGS = ["-Wl,--exclude-libs,ALL", "-Wl,-z,defs"]
JAVA_FLAGS = ["-XX:+TieredCompilation", "-Xlog:gc:stderr:uptimemillis,level,tags"]
TYPESCRIPT_FLAGS = ["--target", "es2022", "--module", "nodenext", "--lib", "es2022",
                    "--skipLibCheck", "--noEmitOnError"]
PMU_METRICS = ("instructions", "cycles", "ipc", "conditional_branches", "branch_misses",
               "l1d_loads", "l1d_load_misses", "llc_load_misses")


class Case(NamedTuple):
    size: int
    expected: int
    native_steps: int
    native_warmup: int
    python_steps: int
    python_warmup: int
    java_warmup: int
    java_samples: int
    work_units: int | None = None


def java_tools():
    return {name: shutil.which(name) for name in ("java", "javac")}


def script_tools():
    return {name: shutil.which(name) for name in ("node", "bun", "deno", "tsc")}


def dynamic_tools():
    return dynamic_bench.discover_tools()


def script_labels(tools, sweep_mode=False):
    return [f"{runtime} {language} ({variant})"
            for tool, runtime in (("node", "Node.js"), ("bun", "Bun"), ("deno", "Deno")) if tools[tool]
            for language in ("JavaScript", "TypeScript")
            for variant in (("matched",) if sweep_mode else ("upstream", "matched"))]


def script_command(launcher, tools, tool, source, upstream, name, variant, size, expected, warmup, samples):
    flags = (["run", f"--allow-read={HERE},{launcher.parent},{upstream}", "--allow-env=NODE_OPTIONS"]
             if tool == "deno" else [])
    return [launcher, tools[tool], *flags, source, upstream / "benchmarks/JavaScript",
            name, variant, str(size), str(expected), str(warmup), str(samples)]


def script_commands(out, tools, upstream, name, case, sweep_mode, warmup, samples):
    commands = {}
    for tool, runtime in (("node", "Node.js"), ("bun", "Bun"), ("deno", "Deno")):
        if not tools[tool]:
            continue
        for language, source in (("JavaScript", out / "CrossLanguageScript.cjs"),
                                 ("TypeScript", HERE / "CrossLanguageScript.cts")):
            for variant in (("matched",) if sweep_mode else ("upstream", "matched")):
                label = f"{runtime} {language} ({variant})"
                commands[label] = script_command(out / "storage_rss", tools, tool, source, upstream,
                                                  name, variant, case.size, case.expected, warmup, samples)
    return commands


def script_iterations(base_work, case_work, warmup, samples):
    return tuple(max(1, count * min(base_work, case_work) // case_work) for count in (warmup, samples))


def script_sample(command):
    # Verify a separate process first, preserving the measured process's cold JIT.
    preflight = subprocess.run([*command, "--verify-only"], capture_output=True, text=True)
    if preflight.returncode:
        raise RuntimeError(f"JavaScript preflight failed (exit {preflight.returncode}):\n{preflight.stderr}")
    before = json.loads(preflight.stdout)
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        start = time.perf_counter_ns()
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=stderr, text=True)
        first = process.stdout.readline()
        cold_ns = time.perf_counter_ns() - start
        rest = process.stdout.read()
        process.stdout.close()
        process.wait()
        stderr.seek(0)
        log = stderr.read().splitlines()
    if process.returncode:
        raise RuntimeError(f"JavaScript benchmark failed (exit {process.returncode}):\n" + "\n".join(log))
    marker = "__ZORN_PEAK_RSS_KIB__="
    if not log or not log[-1].startswith(marker):
        raise RuntimeError("JavaScript benchmark did not report peak RSS")
    sample = json.loads(first)
    sample.update(json.loads(rest))
    if before["result"] != sample["result"] or sample["result"] != sample["result_final"]:
        raise ValueError("JavaScript oracle mismatch between preflight and timed process")
    if (not sample["warmup_ns"] or not sample["steady_ns"] or
            sample["first_ns"] != sample["warmup_ns"][0] or
            any(not isinstance(ns, (int, float)) or ns <= 0
                for ns in [*sample["warmup_ns"], *sample["steady_ns"]])):
        raise ValueError("invalid JavaScript timing samples")
    sample["cold_process_ns"] = cold_ns
    sample["peak_rss_kib"] = int(log.pop()[len(marker):])
    sample["stderr"] = log
    sample["preflight_sink"] = before["sink"]
    sample["ns_per_step"] = [statistics.median(sample["steady_ns"])]
    return sample


def java_sample(command, launcher=None):
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        start = time.perf_counter_ns()
        process = subprocess.Popen([launcher, "--report-child-signal", *command] if launcher else command,
                                   stdout=subprocess.PIPE, stderr=stderr, text=True)
        first = process.stdout.readline()
        cold_ns = time.perf_counter_ns() - start
        rest = process.stdout.read()
        process.stdout.close()
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        stderr.seek(0)
        log = stderr.read()
    if launcher:
        child_log, marker, rss = log.rpartition("\n" + go_bench.RSS_MARKER)
        if marker:
            log = child_log
            child_log, signal_marker, signal_number = log.rpartition("\n__ZORN_CHILD_SIGNAL__=")
            if signal_marker and signal_number.isdecimal() and process.returncode == 128 + int(signal_number):
                process.returncode = -int(signal_number)
                log = child_log
        elif not process.returncode:
            raise RuntimeError("Java benchmark did not report peak RSS")
    if process.returncode:
        raise RuntimeError(f"Java benchmark failed (exit {process.returncode}):\n{log}")
    sample = json.loads(first)
    sample.update(json.loads(rest))
    sample["cold_process_ns"] = cold_ns
    sample["peak_rss_kib"] = int(rss) if launcher else usage.ru_maxrss
    sample["gc_log"] = log.splitlines()
    sample["gc_pause_count"] = sum(" Pause " in line for line in sample["gc_log"])
    sample["ns_per_step"] = [statistics.median(sample["steady_ns"])]
    return sample


def stats(values):
    return {"median": statistics.median(values), "p95": steady.p95(values),
            "min": min(values), "max": max(values)}


def output(*args, **kwargs):
    return subprocess.check_output(args, text=True, **kwargs).strip()


def rotation(languages, round_number):
    offset = round_number % len(languages)
    order = languages if (round_number // len(languages)) % 2 == 0 else languages[::-1]
    return order[offset:] + order[:offset]


def python_queens(size):
    def solve():
        rows = [True] * size
        maxs = [True] * (2 * size)
        mins = [True] * (2 * size)
        columns = [-1] * size

        def place(column):
            for row in range(size):
                maximum, minimum = column + row, column + size - 1 - row
                if rows[row] and maxs[maximum] and mins[minimum]:
                    columns[row] = column
                    rows[row] = maxs[maximum] = mins[minimum] = False
                    if column + 1 == size or place(column + 1):
                        return True
                    rows[row] = maxs[maximum] = mins[minimum] = True
            return False

        return place(0) and all(column >= 0 for column in columns) and sum(columns) == size * (size - 1) // 2

    return all(solve() for _ in range(10))


def python_permute(obj, size):
    # Run the upstream recursion at a runtime size on distinct elements, then
    # observe the final array: every swap is undone after its recursive call.
    obj._count = 0
    obj._v = list(range(size))
    obj._permute(size)
    return obj._count if obj._v == list(range(size)) else 0


def python_sample(upstream, name, size=None, steps=None, warmup=None, sweep_mode=False):
    from importlib import import_module
    sys.path.insert(0, str(upstream / "benchmarks/Python"))
    default_size, _, _, _, default_steps, default_warmup = CASES[name]
    size = default_size if size is None else size
    steps = default_steps if steps is None else steps
    warmup = default_warmup if warmup is None else warmup
    obj = getattr(import_module(name), name.title())()
    # Mandelbrot's generic benchmark() is a stub. This is the kernel its own verifier calls.
    if name == "mandelbrot":
        kernel = lambda: obj._mandelbrot(size)
    elif sweep_mode and name == "sieve":
        kernel = lambda: obj._sieve(bytearray(b"\1") * size, size)
    elif sweep_mode and name == "queens":
        kernel = lambda: python_queens(size)
    elif sweep_mode and name == "permute":
        kernel = lambda: python_permute(obj, size)
    else:
        kernel = obj.benchmark
    before = kernel()
    for _ in range(warmup):
        kernel()
    start = time.perf_counter_ns()
    for _ in range(steps):
        after = kernel()
    elapsed = time.perf_counter_ns() - start
    return {"result": int(before), "result_final": int(after), "ns_per_step": [elapsed / steps]}


def build_host(out):
    host = out / "bench_host"
    sources = [ROOT / "runtime/src" / (src + ".c") for src in steady.HOST_SOURCES]
    providers = [ROOT / "providers" / src for src in steady.PROVIDER_SOURCES]
    output("gcc", *steady.HOST_FLAGS, "-I", ROOT / "runtime/include", "-I", ROOT / "bench/ref",
           ROOT / "bench/harness/bench_host.c", *sources, *providers, "-o", host, "-pthread", "-ldl", "-lm")
    return host


def build_artifacts(out, upstream, cli, compilers, java, sweep_mode, workloads=None):
    host = build_host(out)
    output("gcc", *steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", out / "storage_rss")
    go, go_build = go_bench.build(out)
    binaries, artifacts = {}, {}
    classes = None
    if all(java.values()):
        classes = out / "java"
        classes.mkdir()
        source = upstream / "benchmarks/Java/src"
        output(java["javac"], "-d", classes, *(source / f"{name}.java"
               for name in ("Benchmark", "Sieve", "Queens", "Mandelbrot", "Permute")), HERE / "CrossLanguageJava.java")
    fixture = os.environ.get("BENCH_FIXTURE_CODEGEN")
    for name, (size, expected, *_) in CASES.items():
        if workloads is not None and name not in workloads:
            continue
        native = binaries[name] = {}
        artifacts[name] = {}
        for cc in compilers:
            label = f"zorn ({cc})"
            bundle = out / f"{name}-{cc}.zornbundle"
            source = HERE / (name + ".zorn")
            if fixture:
                directory = out / f"{name}-{cc}-fixture"
                meta = steady.emit_fixture(fixture, source, directory)
                generated = directory / "generated.c"
                so = directory / "cell.so"
                output(cc, *steady.SHIPPED_FLAGS, "-Wl,-z,defs", generated, "-o", so)
                artifacts[name][cc] = {**meta, "generated_sha256": hashlib.sha256(generated.read_bytes()).hexdigest()}
                native[label] = ("step", so)
                continue
            try:
                output(cli, "--json", "build", source, "-o", bundle, env={**os.environ, "CC": cc})
            except subprocess.CalledProcessError as error:
                raise RuntimeError(f"{name} {label}: {error.output}") from error
            manifest = json.loads((bundle / "manifest.json").read_text())
            artifacts[name][cc] = {k: manifest[k] for k in ("ir_hash", "bundle_hash", "compiler_version", "build")}
            native[label] = ("step", bundle / manifest["binary"])

        for cc in compilers:
            for level in (2, 3):
                label = f"C ({cc} -O{level})"
                so = out / f"{name}-{cc}-O{level}-c.so"
                output(cc, *C_FLAGS[level], "-I", ROOT / "bench/ref",
                       f"-DAWFY_{name.upper()}", HERE / "reference.c", "-o", so)
                native[label] = ("ref", so)

        rust_lib = out / f"lib{name}_kernel.a"
        output("rustc", *RUST_FLAGS, HERE / (name + ".rs"), "-o", rust_lib)

        cpp_variants = [
            ("C++ (matched)", f"{name}-cpp-matched.so", [f"-DAWFY_MATCHED_{name.upper()}"]),
            ("Rust", f"{name}-rust.so", ["-DAWFY_KERNEL", str(rust_lib)]),
        ]
        if not sweep_mode:
            cpp_variants.append(("C++ (upstream)", f"{name}-cpp-upstream.so", [f"-DAWFY_{name.upper()}"]))
        for mode in ZIG_MODES:
            zig_lib = out / f"lib{name}_zig_{mode}.a"
            output("zig", "build-lib", *ZIG_FLAGS, "-O", mode, "--cache-dir", out / "zig-cache",
                   f"-femit-bin={zig_lib}", HERE / (name + ".zig"))
            cpp_variants.append((f"Zig ({mode})", f"{name}-zig-{mode}.so",
                                 ["-DAWFY_KERNEL", str(zig_lib), *ZIG_LINK_FLAGS]))
        for label, filename, extra in cpp_variants:
            so = out / filename
            output("g++", *CPP_FLAGS,
                   "-I", ROOT / "bench/ref", "-I", upstream / "benchmarks/C++/src",
                   "-DAWFY_SIZE=" + str(size), "-DAWFY_EXPECTED=" + str(expected),
                   f"-DAWFY_INPUT_{name.upper()}",
                   HERE / "reference.cpp", *extra, "-o", so)
            native[label] = ("ref", so)

    return host, binaries, classes, go, artifacts, go_build


def measurement_cases(name, sweep_mode, java_warmup, java_samples):
    size, expected, *counts = CASES[name]
    counts.extend([java_warmup, java_samples])
    if not sweep_mode:
        return [Case(size, expected, *counts)]

    oracle = sweep.ORACLES[name]
    points = {n: oracle(n) for n in sweep.SIZES[name]}
    base_expected, base_work = points[size]
    if base_expected != expected:
        raise ValueError(f"{name} {size}: independent oracle returned {base_expected}, expected {expected}")
    return [
        Case(n, checksum, *(max(1, count * min(base_work, work) // work) for count in counts), work)
        for n, (checksum, work) in points.items()
    ]


def case_commands(host, native, classes, go, java, upstream, name, case, sweep_mode, pmu=False):
    commands = {
        label: [host, mode, so, "--steps", str(case.native_steps), "--samples", "1",
                "--warmup", str(case.native_warmup), "--validate", "1", "--size", str(case.size)]
        for label, (mode, so) in native.items()
    }
    if pmu:
        for command in commands.values():
            command.append("--pmu")
    commands["Python"] = [sys.executable, "-IB", __file__, "--python-sample", upstream, name]
    if sweep_mode:
        commands["Python"].extend([str(case.size), str(case.python_steps), str(case.python_warmup)])
    commands["Go"] = [go, name, str(case.size), str(case.expected),
                      str(case.native_warmup), str(case.native_steps), "1"]
    if classes is not None:
        for variant in (("matched",) if sweep_mode else ("upstream", "matched")):
            commands[f"Java ({variant})"] = [
                java["java"], *JAVA_FLAGS, "-cp", classes, "CrossLanguageJava", name, variant,
                str(case.size), str(case.expected), str(case.java_warmup), str(case.java_samples),
            ]
    return commands


def build(out, upstream, cli, has_clang, java, java_warmup, java_samples, workloads=None):
    """Build the single-size commands used by the benchmark auditor."""
    host, binaries, classes, go, artifacts, go_build = build_artifacts(
        out, upstream, cli, ["gcc", "clang"] if has_clang else ["gcc"], java, False, workloads)
    commands = {
        name: case_commands(host, native, classes, go, java, upstream, name,
                            Case(*CASES[name], java_warmup, java_samples), False)
        for name, native in binaries.items()
    }
    return commands, artifacts, go_build


def measure(name, case, commands, languages, rounds, compilers, rss_launcher,
            script_languages=(), script_samples=None,
            dynamic_languages=(), dynamic_budgets=None, dynamic_versions=None, pmu=False,
            compiled_languages=(), compiled_budgets=None, compiled_builds=None):
    samples = {lang: [] for lang in languages}
    pmu_batches = {lang: [] for lang in languages if pmu and "--pmu" in commands[lang]}
    java_runs = {lang: [] for lang in languages if lang.startswith("Java ")}
    script_runs = {lang: [] for lang in script_languages}
    dynamic_runs = {lang: [] for lang in dynamic_languages}
    compiled_runs = {lang: [] for lang in compiled_languages}
    go_runs = []
    orders = []
    for i in range(rounds):
        order = rotation(languages, i)
        orders.append(order)
        for lang in order:
            try:
                if lang in java_runs:
                    sample = java_sample(commands[lang], rss_launcher)
                    java_runs[lang].append(sample)
                elif lang in script_runs:
                    sample = script_sample(commands[lang])
                    if len(sample["steady_ns"]) != script_samples:
                        raise ValueError(f"{name} {case.size} {lang}: incorrect sample count")
                    script_runs[lang].append(sample)
                elif lang in dynamic_runs:
                    sample = dynamic_bench.sample(commands[lang], lang)
                    if dynamic_budgets:
                        warmup, sample_count = dynamic_budgets[lang]
                        if len(sample["steady_ns"]) != sample_count or len(sample["warmup_ns"]) > warmup:
                            raise ValueError(f"{name} {case.size} {lang}: incorrect sample count")
                    dynamic_runs[lang].append(sample)
                elif lang in compiled_runs:
                    sample = compiled_bench.sample(commands[lang], lang)
                    warmup, sample_count = compiled_budgets[lang]
                    if len(sample["steady_ns"]) != sample_count or len(sample["warmup_ns"]) > warmup:
                        raise ValueError(f"{name} {case.size} {lang}: incorrect sample count")
                    compiled_runs[lang].append(sample)
                elif lang == "Go":
                    sample = go_bench.sample(commands[lang], rss_launcher)
                    go_runs.append(sample)
                else:
                    sample = json.loads(output(*commands[lang]))
            except subprocess.CalledProcessError as error:
                raise RuntimeError(f"{name} {case.size} {lang}: {error.output}") from error
            if sample.get("result") != case.expected or sample.get("result_final") != case.expected:
                raise ValueError(f"{name} {case.size} {lang}: expected {case.expected}, got {sample}")
            samples[lang].append(sample["ns_per_step"][0])
            if lang in pmu_batches:
                batches = sample.get("pmu", [])
                if len(batches) != 1 or set(batches[0]) != set(PMU_METRICS):
                    raise ValueError(f"{name} {case.size} {lang}: invalid PMU sample")
                pmu_batches[lang].append(batches[0])
    medians = {lang: statistics.median(xs) for lang, xs in samples.items()}
    report = {
        "size": case.size,
        "expected": case.expected,
        "steps_per_sample": {"native": case.native_steps},
        "warmup_steps": {"native": case.native_warmup},
        "order": orders,
        "ns_per_invocation": samples,
        "median_ns": medians,
        "zorn_c_ratio": {
            f"zorn ({cc}) / C ({cc} -O{level})":
                medians[f"zorn ({cc})"] / medians[f"C ({cc} -O{level})"]
                if medians[f"C ({cc} -O{level})"] else None
            for cc in compilers for level in (2, 3)
        },
        "java": {
            lang: {
                "cold_process_ns": stats([run["cold_process_ns"] for run in runs]),
                "warm_ns": stats([ns for run in runs for ns in run["steady_ns"]]),
                "stable_runs": sum(run["warmup_stable"] for run in runs),
                "runs": runs,
            }
            for lang, runs in java_runs.items()
        },
    }
    if pmu:
        report["pmu"] = dict.fromkeys(languages)
        for lang, batches in pmu_batches.items():
            report["pmu"][lang] = {
                "batches": batches,
                "available_batches": {metric: sum(batch[metric] is not None for batch in batches)
                                      for metric in PMU_METRICS},
            }
    if go_runs:
        report["go"] = {
            "cold_startup_ns": stats([run["cold_startup_ns"] for run in go_runs]),
            "cold_process_ns": stats([run["cold_process_ns"] for run in go_runs]),
            "peak_rss_kib": stats([run["peak_rss_kib"] for run in go_runs]),
            "runs": go_runs,
        }
    if script_runs:
        report["scripts"] = {
            lang: {
                "command": [str(part) for part in commands[lang][1:]],
                "cold_process_ns": stats([run["cold_process_ns"] for run in runs]),
                "warm_ns": stats([ns for run in runs for ns in run["steady_ns"]]),
                "peak_rss_kib": stats([run["peak_rss_kib"] for run in runs]),
                "stable_runs": sum(run["warmup_stable"] for run in runs),
                "runs": runs,
            }
            for lang, runs in script_runs.items()
        }
    if dynamic_runs:
        report["dynamic"] = {
            lang: dynamic_bench.summarize(
                runs,
                dynamic_bench.SPECS_BY_LABEL[lang],
                commands[lang],
                (dynamic_versions or {}).get(dynamic_bench.SPECS_BY_LABEL[lang].key),
                (dynamic_budgets or {}).get(lang, (None, None)),
                stats,
            )
            for lang, runs in dynamic_runs.items()
        }
    if compiled_runs:
        report["compiled"] = {
            lang: compiled_bench.summarize(
                runs, lang, commands[lang], compiled_builds[lang], compiled_budgets[lang], stats,
            )
            for lang, runs in compiled_runs.items()
        }
    return report


def conditions(cpu):
    data = steady.guard_conditions(cpu)
    data.pop("operator_confirmed")
    profile = Path("/sys/firmware/acpi/platform_profile")
    data["platform_profile"] = profile.read_text().strip() if profile.is_file() else None
    return data


def run():
    compilers = [cc for cc in ("gcc", "clang") if shutil.which(cc)]
    java = java_tools()
    scripts = script_tools()
    dynamic = dynamic_tools()
    compiled = compiled_bench.discover_tools()
    if not dynamic.get("cpython"):
        dynamic = {**dynamic, "cpython": sys.executable}

    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("upstream", type=Path, help="local Are We Fast Yet? checkout")
    p.add_argument("--zorn", type=Path, default=Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")))
    p.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    p.add_argument("--sweep", action="store_true", help="measure multiple verified sizes for each workload")
    p.add_argument("--pmu", action="store_true", help="collect Linux hardware counters for native step/ref batches")
    p.add_argument("--rounds", type=int, help="balanced rounds per size (default: twice the implementation count)")
    p.add_argument("--java-warmup", type=int, default=1000, help="maximum Java warmup iterations (including the first)")
    p.add_argument("--java-samples", type=int, default=100, help="warm Java invocations per process")
    p.add_argument("--script-warmup", type=int, default=1000, help="maximum script warmup invocations, including the first")
    p.add_argument("--script-samples", type=int, default=100, help="warm script invocations per process")
    p.add_argument("--dynamic-warmup", type=int, default=None, help="override maximum warmup invocations for dynamic and compiled runtimes")
    p.add_argument("--dynamic-samples", type=int, default=None, help="override warm invocations per process for dynamic and compiled runtimes")
    p.add_argument("--workload", choices=CASES, action="append", help="select workloads (default: all)")
    args = p.parse_args()
    if "gcc" not in compilers:
        p.error("gcc is required")
    if not shutil.which("go"):
        p.error("missing tool: go (use bench/docker/run.sh)")
    if not scripts["node"] or not scripts["tsc"]:
        p.error("Node.js and the TypeScript compiler are required")
    if args.sweep and not all(java.values()):
        p.error("--sweep requires both java and javac")
    languages = [f"zorn ({cc})" for cc in compilers] + [
        f"C ({cc} -O{level})" for cc in compilers for level in (2, 3)
    ]
    if not args.sweep:
        languages.append("C++ (upstream)")
    languages += ["C++ (matched)", "Rust", *(f"Zig ({mode})" for mode in ZIG_MODES), "Go"]
    if all(java.values()):
        if not args.sweep:
            languages.append("Java (upstream)")
        languages.append("Java (matched)")
    script_languages = script_labels(scripts, args.sweep)
    languages += script_languages
    dynamic_languages = dynamic_bench.labels(dynamic)
    languages += dynamic_languages
    compiled_languages = compiled_bench.labels(compiled)
    languages += compiled_languages
    n_langs = len(languages)
    if args.rounds is None:
        args.rounds = 2 * n_langs
    if args.rounds < n_langs or args.rounds % n_langs:
        p.error(f"--rounds must be a positive multiple of {n_langs} for balanced ordering")
    if args.java_warmup < 1 or args.java_samples < 1:
        p.error("--java-warmup and --java-samples must be positive")
    if args.script_warmup < 1 or args.script_samples < 1:
        p.error("--script-warmup and --script-samples must be positive")
    if (args.dynamic_warmup is not None and args.dynamic_warmup < 1) or (
            args.dynamic_samples is not None and args.dynamic_samples < 1):
        p.error("--dynamic-warmup and --dynamic-samples must be positive")
    affinity = sorted(os.sched_getaffinity(0))
    if args.cpu not in affinity:
        p.error(f"CPU {args.cpu} is outside the available set {affinity}")
    upstream = args.upstream.resolve()
    if output("git", "-C", upstream, "rev-parse", "HEAD") != UPSTREAM:
        p.error("checkout must be at " + UPSTREAM)
    source_dirs = ["benchmarks/C++/src", "benchmarks/Python", "benchmarks/JavaScript"]
    if all(java.values()):
        source_dirs.append("benchmarks/Java/src")
    if dynamic.get("luajit") or dynamic.get("lua"):
        source_dirs.append("benchmarks/Lua")
    if dynamic.get("ruby"):
        source_dirs.append("benchmarks/Ruby")
    if output("git", "-C", upstream, "status", "--porcelain", "--", *source_dirs):
        p.error("upstream source directories have local changes")

    tools = {name: output(name, "--version").splitlines()[0] for name in ("gcc", "g++", "rustc")}
    tools["zig"] = output("zig", "version")
    tools["node"] = output(scripts["node"], "-v")
    tools["v8"] = output(scripts["node"], "-p", "process.versions.v8")
    tools["typescript"] = output(scripts["tsc"], "--version")
    for tool in ("bun", "deno"):
        if scripts[tool]:
            tools[tool] = output(scripts[tool], "--version")
    dynamic_versions = dynamic_bench.tool_versions(dynamic)
    tools.update(dynamic_versions)
    if "clang" in compilers:
        tools["clang"] = output("clang", "--version").splitlines()[0]
    if all(java.values()):
        tools.update({name: output(path, "-version", stderr=subprocess.STDOUT).splitlines()[0]
                      for name, path in java.items()})
    else:
        print("Java skipped: java and javac are both required", file=sys.stderr)

    flags = {"c": {f"-O{level}": " ".join(c_flags) for level, c_flags in C_FLAGS.items()},
             "cpp": " ".join(CPP_FLAGS), "rust": " ".join(RUST_FLAGS), "java": JAVA_FLAGS,
             "zig": {mode: " ".join([*ZIG_FLAGS, "-O", mode]) for mode in ZIG_MODES},
             "zig_link": " ".join(ZIG_LINK_FLAGS), "typescript": TYPESCRIPT_FLAGS}
    flags.update(dynamic_bench.tool_flags(dynamic))

    data = {
        "upstream": UPSTREAM,
        "build_method": "benchmark_fixture" if os.environ.get("BENCH_FIXTURE_CODEGEN") else "qualified_bundle",
        "project_revision": output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "started_utc": datetime.now(timezone.utc).isoformat(),
        "kernel": platform.release(),
        "initial_affinity": affinity,
        "languages": languages,
        "rounds": args.rounds,
        "validation_steps": 1,
        "tools": tools,
        "flags": flags,
        "python": platform.python_implementation() + " " + platform.python_version(),
        "sha256": {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(HERE.iterdir())
                   if f.suffix in (".c", ".rs", ".zig", ".zorn", ".cpp", ".go", ".py", ".java", ".cts", ".lua", ".rb", ".lisp", ".ml")},
        "java": {"available": all(java.values()), "missing": [name for name, path in java.items() if not path],
                 "warmup_max_iterations": args.java_warmup, "warm_invocations": args.java_samples},
        "scripts": {"available": [tool for tool in ("node", "bun", "deno") if scripts[tool]],
                    "missing_optional": [tool for tool in ("bun", "deno") if not scripts[tool]],
                    "warmup_max_iterations": args.script_warmup, "warm_invocations": args.script_samples},
        "dynamic": {"available": dynamic_languages,
                    "missing_optional": dynamic_bench.missing_labels(dynamic),
                    "default_budgets": dynamic_bench.DEFAULT_BUDGETS,
                    "warmup_override": args.dynamic_warmup,
                    "samples_override": args.dynamic_samples},
        "compiled": {"available": compiled_languages,
                     "missing_optional": compiled_bench.missing_labels(compiled)},
        "workloads": {},
    }
    data["sha256"].update({
        str(f.relative_to(HERE)): hashlib.sha256(f.read_bytes()).hexdigest()
        for f in sorted((HERE / "dotnet").rglob("*")) if f.is_file()
    })
    cases = {name: measurement_cases(name, args.sweep, args.java_warmup, args.java_samples)
             for name in CASES if not args.workload or name in args.workload}
    if args.sweep:
        caches = sweep.data_caches(args.cpu)
        data["sweep"] = {"schema_version": 1, "cpu_caches": caches}
    with tempfile.TemporaryDirectory(prefix="zorn-awfy-") as tmp:
        os.sched_setaffinity(0, {args.cpu})
        out = Path(tmp)
        host, binaries, classes, go, data["bundles"], data["go"] = build_artifacts(
            out, upstream, args.zorn.resolve(), compilers, java, args.sweep, args.workload)
        output(scripts["tsc"], *TYPESCRIPT_FLAGS, "--outDir", out, HERE / "CrossLanguageScript.cts")
        lua_clock = dynamic_bench.build_lua_clock(out) if dynamic.get("lua") else None
        compiled_artifacts, data["compiled"]["builds"] = compiled_bench.build(out, compiled)
        data["tools"]["go"] = data["go"]["version"]
        data["conditions_before"] = conditions(args.cpu)
        for name, workload_cases in cases.items():
            points = []
            base_work = next((case.work_units for case in workload_cases if case.size == CASES[name][0]), None)
            for case in workload_cases:
                commands = case_commands(host, binaries[name], classes, go, java, upstream, name, case, args.sweep,
                                         pmu=args.pmu)
                warmup, sample_count = args.script_warmup, args.script_samples
                if args.sweep:
                    warmup, sample_count = script_iterations(base_work, case.work_units, warmup, sample_count)
                commands.update(script_commands(out, scripts, upstream, name, case, args.sweep, warmup, sample_count))
                dyn_cmds, dyn_budgets = dynamic_bench.commands(
                    out, dynamic, upstream, name, case, args.sweep,
                    lua_clock=lua_clock, base_work=base_work,
                    warmup_override=args.dynamic_warmup, samples_override=args.dynamic_samples,
                )
                compiled_cmds, compiled_budgets = compiled_bench.commands(
                    out, compiled_artifacts, name, case, args.sweep, base_work,
                    args.dynamic_warmup, args.dynamic_samples,
                )
                commands.update(dyn_cmds)
                commands.update(compiled_cmds)
                point = measure(name, case, commands, languages, args.rounds, compilers, out / "storage_rss",
                                script_languages, sample_count,
                                dynamic_languages, dyn_budgets, dynamic_versions, pmu=args.pmu,
                                compiled_languages=compiled_languages, compiled_budgets=compiled_budgets,
                                compiled_builds=data["compiled"]["builds"])
                if args.sweep:
                    point["work_units"] = case.work_units
                    point["working_set_bytes"] = case.size if name == "sieve" else None
                    point["steps_per_sample"]["Java"] = case.java_samples
                    point["warmup_steps"]["Java_max_iterations"] = case.java_warmup
                    point["steps_per_sample"]["scripts"] = sample_count
                    point["warmup_steps"]["script_max_iterations"] = warmup
                    point["steps_per_sample"]["dynamic"] = {
                        lang: budget[1] for lang, budget in dyn_budgets.items()
                    }
                    point["warmup_steps"]["dynamic_max_iterations"] = {
                        lang: budget[0] for lang, budget in dyn_budgets.items()
                    }
                    point["steps_per_sample"]["compiled"] = {
                        lang: budget[1] for lang, budget in compiled_budgets.items()
                    }
                    point["warmup_steps"]["compiled_max_iterations"] = {
                        lang: budget[0] for lang, budget in compiled_budgets.items()
                    }
                points.append(point)
            if args.sweep:
                fits, intervals = sweep.scaling_report(points, languages, caches)
                data["workloads"][name] = {
                    "work_unit": sweep.WORK_UNITS[name], "points": points, "fits": fits, "intervals": intervals,
                }
            else:
                data["workloads"][name] = points[0]
        data["conditions_after"] = conditions(args.cpu)
        if data["conditions_before"] != data["conditions_after"]:
            raise RuntimeError("machine settings changed during the timed runs")
    data["finished_utc"] = datetime.now(timezone.utc).isoformat()
    print(json.dumps(data, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) in (4, 5, 7) and sys.argv[1] == "--python-sample":
        upstream, name, *numbers = sys.argv[2:]
        print(json.dumps(python_sample(Path(upstream), name, *map(int, numbers), sweep_mode=len(numbers) == 3)))
    else:
        run()
