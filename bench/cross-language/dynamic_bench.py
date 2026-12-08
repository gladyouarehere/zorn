"""Discover, build helpers for, and measure Lua, Python, and Ruby AWFY runtimes."""
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
RSS_MARKER = "__ZORN_PEAK_RSS_KIB__="

# Environment variables that could silently alter interpreter behavior or inject flags.
RUNTIME_ENV_PREFIXES = ("LUA_", "LUAJIT_", "PYTHON", "PYPY_", "RUBY", "GEM_", "BUNDLE_")


class RuntimeSpec(NamedTuple):
    label: str
    key: str
    binary: str
    flags: tuple[str, ...]
    jit: bool
    upstream_subdir: str
    adapter: str


RUNTIMES = (
    RuntimeSpec("LuaJIT", "luajit", "luajit", (), True, "benchmarks/Lua", "CrossLanguageLua.lua"),
    RuntimeSpec("Lua", "lua", "lua", ("-E",), False, "benchmarks/Lua", "CrossLanguageLua.lua"),
    RuntimeSpec("CPython", "cpython", "python3", ("-IB",), False, "benchmarks/Python", "CrossLanguagePython.py"),
    RuntimeSpec("PyPy", "pypy", "pypy3", ("-IB",), True, "benchmarks/Python", "CrossLanguagePython.py"),
    RuntimeSpec("Ruby", "ruby", "ruby", ("--disable-yjit",), False, "benchmarks/Ruby", "CrossLanguageRuby.rb"),
    RuntimeSpec("Ruby (YJIT)", "ruby_yjit", "ruby", ("--yjit",), True, "benchmarks/Ruby", "CrossLanguageRuby.rb"),
)
SPECS_BY_LABEL = {spec.label: spec for spec in RUNTIMES}

# Default (max_warmup, steady_samples) per workload and runtime category.
# JIT runtimes use the 3x50-call window stability heuristic up to max_warmup.
# Non-JIT interpreters stabilize within a few calls and run slower on Mandelbrot.
DEFAULT_BUDGETS = {
    "sieve": {"jit": (1000, 100), "interpreter": (32, 32)},
    "queens": {"jit": (1000, 100), "interpreter": (32, 32)},
    "mandelbrot": {"jit": (200, 20), "interpreter": (4, 8)},
    "permute": {"jit": (1000, 100), "interpreter": (32, 32)},
}


def clean_env():
    return {name: value for name, value in os.environ.items() if not name.startswith(RUNTIME_ENV_PREFIXES)}


def probe_ruby_yjit(ruby_path):
    if not ruby_path:
        return False
    probe = subprocess.run(
        [ruby_path, "--yjit", "-e", "exit(defined?(RubyVM::YJIT) && RubyVM::YJIT.enabled? ? 0 : 1)"],
        capture_output=True, text=True, env=clean_env(),
    )
    return probe.returncode == 0


def discover_tools():
    ruby = shutil.which("ruby")
    return {
        "luajit": shutil.which("luajit"),
        "lua": shutil.which("lua"),
        "cpython": shutil.which("python3"),
        "pypy": shutil.which("pypy3"),
        "ruby": ruby,
        "ruby_yjit": ruby if probe_ruby_yjit(ruby) else None,
    }


def labels(tools):
    return [spec.label for spec in RUNTIMES if tools.get(spec.key)]


def missing_labels(tools):
    return [spec.label for spec in RUNTIMES if not tools.get(spec.key)]


def tool_versions(tools):
    env = clean_env()
    versions = {}
    for spec in RUNTIMES:
        path = tools.get(spec.key)
        if not path:
            continue
        if spec.key in ("luajit", "lua"):
            cmd = [path, "-v"]
        elif spec.key in ("cpython", "pypy"):
            cmd = [path, *spec.flags, "-VV"]
        else:
            cmd = [path, *spec.flags, "-v"]
        out = subprocess.check_output(cmd, text=True, stderr=subprocess.STDOUT, env=env)
        versions[spec.key] = " ".join(out.split())
    return versions


def tool_flags(tools):
    return {spec.key: list(spec.flags) for spec in RUNTIMES if tools.get(spec.key)}


def build_lua_clock(out):
    so = out / "zorn_lua_clock.so"
    cflags = []
    if shutil.which("pkg-config"):
        probe = subprocess.run(["pkg-config", "--cflags", "lua"], capture_output=True, text=True)
        if probe.returncode == 0 and probe.stdout.strip():
            cflags = probe.stdout.split()
    subprocess.check_output(
        ["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
         "-fPIC", "-shared", *cflags, str(HERE / "lua_clock.c"), "-o", str(so)],
        text=True, stderr=subprocess.STDOUT,
    )
    return so


def iterations(spec, workload, sweep_mode=False, base_work=None, case_work=None,
               warmup_override=None, samples_override=None):
    kind = "jit" if spec.jit else "interpreter"
    warmup, samples = DEFAULT_BUDGETS[workload][kind]
    if warmup_override is not None:
        warmup = warmup_override
    if samples_override is not None:
        samples = samples_override
    if sweep_mode and base_work is not None and case_work is not None:
        warmup = max(1, warmup * min(base_work, case_work) // case_work)
        samples = max(1, samples * min(base_work, case_work) // case_work)
    return warmup, samples


def command(launcher, tools, spec, upstream, name, variant, size, expected, warmup, samples, lua_clock=None):
    cmd = [
        launcher,
        tools[spec.key],
        *spec.flags,
        HERE / spec.adapter,
        upstream / spec.upstream_subdir,
        name,
        variant,
        str(size),
        str(expected),
        str(warmup),
        str(samples),
    ]
    if spec.key in ("luajit", "lua"):
        cmd.append(lua_clock if spec.key == "lua" else "none")
    return cmd


def commands(out, tools, upstream, name, case, sweep_mode, lua_clock=None, base_work=None,
             warmup_override=None, samples_override=None):
    variant = "matched" if sweep_mode else "upstream"
    launcher = out / "storage_rss"
    cmd_map = {}
    budget_map = {}
    for spec in RUNTIMES:
        if not tools.get(spec.key):
            continue
        warmup, samples = iterations(
            spec, name, sweep_mode=sweep_mode, base_work=base_work, case_work=case.work_units,
            warmup_override=warmup_override, samples_override=samples_override,
        )
        cmd_map[spec.label] = command(
            launcher, tools, spec, upstream, name, variant,
            case.size, case.expected, warmup, samples, lua_clock=lua_clock,
        )
        budget_map[spec.label] = (warmup, samples)
    return cmd_map, budget_map


def verify_runtime_metadata(label, runtime):
    if not isinstance(runtime, dict):
        raise ValueError(f"{label}: missing runtime metadata")
    if label == "LuaJIT":
        if runtime.get("engine") != "LuaJIT" or runtime.get("jit_enabled") is not True:
            raise ValueError(f"{label}: expected LuaJIT with JIT enabled, got {runtime}")
    elif label == "Lua":
        if runtime.get("engine") != "Lua" or runtime.get("jit_enabled") is not False:
            raise ValueError(f"{label}: expected PUC-Rio Lua without JIT, got {runtime}")
    elif label == "CPython":
        if runtime.get("engine") != "CPython" or runtime.get("jit_enabled") is not False:
            raise ValueError(f"{label}: expected CPython without JIT, got {runtime}")
    elif label == "PyPy":
        if runtime.get("engine") != "PyPy" or runtime.get("jit_enabled") is not True:
            raise ValueError(f"{label}: expected PyPy with JIT enabled, got {runtime}")
    elif label == "Ruby":
        if runtime.get("engine") != "ruby" or runtime.get("yjit_enabled") is not False:
            raise ValueError(f"{label}: expected Ruby with YJIT disabled, got {runtime}")
    elif label == "Ruby (YJIT)":
        if runtime.get("engine") != "ruby" or runtime.get("yjit_enabled") is not True:
            raise ValueError(f"{label}: expected Ruby with YJIT enabled, got {runtime}")


def sample(cmd, label, *, ready_line=False):
    env = clean_env()
    # Verify a separate process first, preserving the measured process's cold startup and JIT.
    preflight = subprocess.run([*cmd, "--verify-only"], capture_output=True, text=True, env=env)
    if preflight.returncode:
        raise RuntimeError(f"{label} preflight failed (exit {preflight.returncode}):\n{preflight.stderr}")
    before = json.loads(preflight.stdout)
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        start = time.perf_counter_ns()
        process = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=stderr, text=True, env=env)
        ready = process.stdout.readline() if ready_line else None
        startup_ns = time.perf_counter_ns() - start if ready_line else None
        first = process.stdout.readline()
        cold_ns = time.perf_counter_ns() - start
        rest = process.stdout.read()
        process.stdout.close()
        process.wait()
        stderr.seek(0)
        log = stderr.read().splitlines()
    if process.returncode:
        raise RuntimeError(f"{label} benchmark failed (exit {process.returncode}):\n" + "\n".join(log))
    if not log or not log[-1].startswith(RSS_MARKER):
        raise RuntimeError(f"{label} benchmark did not report peak RSS")
    if ready_line and (not ready or json.loads(ready) != {"started": True}):
        raise ValueError(f"{label}: missing startup marker")
    data = json.loads(first)
    final = json.loads(rest)
    if data.keys() & final.keys():
        raise ValueError(f"{label}: duplicate startup fields in final report")
    data.update(final)
    if before["result"] != data["result"] or data["result"] != data["result_final"]:
        raise ValueError(f"{label} oracle mismatch between preflight and timed process")
    if (not data["warmup_ns"] or not data["steady_ns"] or
            data["first_ns"] != data["warmup_ns"][0] or
            any(type(ns) is not int or ns <= 0
                for ns in [*data["warmup_ns"], *data["steady_ns"]])):
        raise ValueError(f"{label}: invalid timing samples")
    verify_runtime_metadata(label, data.get("runtime"))
    data["cold_process_ns"] = cold_ns
    if ready_line:
        data["cold_startup_ns"] = startup_ns
    data["peak_rss_kib"] = int(log.pop()[len(RSS_MARKER):])
    data["stderr"] = log
    data["preflight_sink"] = before["sink"]
    data["warmup_median_ns"] = statistics.median(data["warmup_ns"])
    data["warm_median_ns"] = statistics.median(data["steady_ns"])
    data["ns_per_step"] = [data["warm_median_ns"]]
    return data


def summarize(runs, spec, cmd, version, budget, stats_fn):
    return {
        "runtime": spec.key,
        "jit": spec.jit,
        "version": version,
        "flags": list(spec.flags),
        "command": [str(part) for part in cmd[1:]],
        "warmup_max_iterations": budget[0],
        "warm_invocations": budget[1],
        "cold_process_ns": stats_fn([run["cold_process_ns"] for run in runs]),
        "cold_first_ns": stats_fn([run["first_ns"] for run in runs]),
        "warmup_ns": stats_fn([ns for run in runs for ns in run["warmup_ns"]]),
        "warmup_run_median_ns": stats_fn([run["warmup_median_ns"] for run in runs]),
        "warm_ns": stats_fn([ns for run in runs for ns in run["steady_ns"]]),
        "warm_run_median_ns": stats_fn([run["ns_per_step"][0] for run in runs]),
        "peak_rss_kib": stats_fn([run["peak_rss_kib"] for run in runs]),
        "stable_runs": sum(run["warmup_stable"] for run in runs),
        "runs": runs,
    }
