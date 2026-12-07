#!/usr/bin/env python3
"""Cross-language cold startup, binary/bundle size, and compile-time benchmark suite.

Measures end-to-end developer and deployment overhead on identical small (50 LOC) and
medium (2,000 LOC) programs across agentlang, C (GCC/Clang), C++ (G++), Rust (rustc),
Go, Java (javac + HotSpot and GraalVM native-image), Zig, Node.js, and Python.
"""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SUITE = HERE / "startup_size_compile"
sys.path.insert(0, str(SUITE))
import programs

MARKER = "__AL_STARTUP_MEASURE__="
GRAALVM_HOME = Path(os.environ.get("GRAALVM_HOME", "/opt/graalvm-ce"))
ALL_IMPLEMENTATIONS = (
    "agentlang (gcc)",
    "agentlang (clang)",
    "agentlang-host (gcc)",
    "C (GCC)",
    "C (Clang)",
    "C++ (G++)",
    "Rust (rustc)",
    "Go",
    "Java (HotSpot)",
    "Java (GraalVM native-image)",
    "Zig",
    "Node.js",
    "Python",
)


def percentile_p95(values: list[float]) -> float:
    ordered = sorted(values)
    return ordered[math.ceil(len(ordered) * 0.95) - 1]


def summarize_ms(wall_ns: list[int]) -> dict:
    ms = [ns / 1e6 for ns in wall_ns]
    return {
        "median": statistics.median(ms),
        "p95": percentile_p95(ms),
        "min": min(ms),
        "max": max(ms),
    }


def summarize_int(values: list[int]) -> dict:
    return {
        "raw": list(values),
        "median": statistics.median(values),
        "p95": percentile_p95(values),
        "min": min(values),
        "max": max(values),
    }


def summarize_compile(samples: list[dict]) -> dict:
    wall_ns = [s["wall_ns"] for s in samples]
    ms = [ns / 1e6 for ns in wall_ns]
    rss = [s["peak_rss_kib"] for s in samples]
    return {
        "rounds": len(samples),
        "samples_ms": ms,
        "median_ms": statistics.median(ms),
        "p95_ms": percentile_p95(ms),
        "min_ms": min(ms),
        "max_ms": max(ms),
        "peak_rss_kib": max(rss),
    }


def run_checked(cmd, *, cwd=None, env=None, timeout=900) -> str:
    proc = subprocess.run(
        [str(x) for x in cmd],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=timeout,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"command failed ({proc.returncode}): {cmd}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
    return proc.stdout


def run_measured(measure_bin: Path, cmd, *, cwd=None, env=None, timeout=900) -> tuple[dict, str]:
    proc = subprocess.run(
        [str(measure_bin), *[str(x) for x in cmd]],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=timeout,
    )
    stderr_lines = proc.stderr.splitlines()
    metric = None
    kept_stderr = []
    for line in stderr_lines:
        if line.startswith(MARKER):
            metric = json.loads(line[len(MARKER):])
        else:
            kept_stderr.append(line)
    if proc.returncode != 0:
        raise RuntimeError(
            f"measured command failed ({proc.returncode}): {cmd}\nstdout:\n{proc.stdout}\nstderr:\n"
            + "\n".join(kept_stderr)
        )
    if metric is None:
        raise RuntimeError(f"missing measurement marker for {cmd}\nstderr:\n{proc.stderr}")
    return metric, proc.stdout


def sum_measured(measure_bin: Path, steps: list[tuple[list, Path | None, dict | None]]) -> dict:
    total_ns = 0
    max_rss = 0
    for cmd, cwd, env in steps:
        m, _ = run_measured(measure_bin, cmd, cwd=cwd, env=env)
        total_ns += m["wall_ns"]
        if m["peak_rss_kib"] > max_rss:
            max_rss = m["peak_rss_kib"]
    return {"wall_ns": total_ns, "peak_rss_kib": max_rss}


def parse_output(impl: str, stdout: str) -> int:
    lines = [line.strip() for line in stdout.splitlines() if line.strip()]
    if not lines:
        raise ValueError(f"{impl}: empty stdout")
    if impl == "agentlang-host (gcc)":
        if len(lines) != 2:
            raise ValueError(f"{impl}: expected output and ready line, got: {stdout!r}")
        ready = json.loads(lines[1])
        if not (ready.get("ready") is True and ready.get("run_once") is True):
            raise ValueError(f"{impl}: unexpected ready line: {ready}")
        return int(lines[0])
    if len(lines) != 1:
        raise ValueError(f"{impl}: expected single output line, got {len(lines)}: {stdout!r}")
    return int(lines[0])


def verify_command(impl: str, cmd: list, seed: int, expected: int, *, cwd=None, env=None) -> None:
    if impl == "agentlang-host (gcc)":
        full_cmd = [*cmd, "--arg", str(seed)]
    else:
        full_cmd = [*cmd, str(seed)]
    out = run_checked(full_cmd, cwd=cwd, env=env)
    actual = parse_output(impl, out)
    if actual != expected:
        raise ValueError(f"{impl} oracle mismatch for seed={seed}: got {actual}, expected {expected}")


def build_measure_helper(out: Path) -> Path:
    helper = out / "measure"
    run_checked(
        ["gcc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", SUITE / "measure.c", "-o", helper]
    )
    return helper


def build_agentlang_host(out: Path) -> tuple[Path, dict]:
    build_dir = out / "runtime"
    run_checked(["make", "-C", ROOT / "runtime", f"BUILD={build_dir}", "CC=gcc", "all"])
    host = build_dir / "agentlang-host"
    stripped = out / "agentlang-host-stripped"
    shutil.copy2(host, stripped)
    run_checked(["strip", "--strip-all", stripped])
    sizes = {
        "agentlang_host_unstripped_bytes": host.stat().st_size,
        "agentlang_host_stripped_bytes": stripped.stat().st_size,
    }
    return host, sizes


def dir_file_sizes(directory: Path) -> dict[str, int]:
    return {
        str(p.relative_to(directory)): p.stat().st_size
        for p in sorted(directory.rglob("*"))
        if p.is_file()
    }


def make_env(base_env: dict, **overrides) -> dict:
    env = dict(base_env)
    for k, v in overrides.items():
        if v is None:
            env.pop(k, None)
        else:
            env[k] = str(v)
    return env


def clean_dir(path: Path) -> Path:
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True, exist_ok=True)
    return path


def warm_toolchains(scratch: Path, base_env: dict, selected: set[str]) -> dict:
    """Warm Go and Zig stdlib/compiler-rt caches outside timed builds."""
    env = dict(base_env)
    if "Go" in selected:
        go_cache = scratch / "go-cache"
        go_cache.mkdir(parents=True, exist_ok=True)
        env["GOCACHE"] = str(go_cache)
        env["GOENV"] = "off"
        env["GOFLAGS"] = ""
        env["GOEXPERIMENT"] = ""
        env["GOTOOLCHAIN"] = "local"
        env["GOPROXY"] = "off"
        env["GOSUMDB"] = "off"
        env["CGO_ENABLED"] = "0"
        warm_go = scratch / "warm-go"
        programs.write_files(warm_go, programs.go_sources(programs.SMALL_SPEC, False, "bench/warm"))
        run_checked(["go", "build", "-trimpath", "-buildvcs=false", "-o", warm_go / "bin", "."], cwd=warm_go, env=env)
    if "Zig" in selected:
        zig_global = scratch / "zig-global-cache"
        zig_global.mkdir(parents=True, exist_ok=True)
        env["ZIG_GLOBAL_CACHE_DIR"] = str(zig_global)
        warm_zig = scratch / "warm-zig"
        programs.write_files(warm_zig, programs.zig_sources(programs.SMALL_SPEC, False))
        run_checked(
            [
                "zig",
                "build-exe",
                "-O",
                "ReleaseSafe",
                "--cache-dir",
                warm_zig / "cache",
                warm_zig / "main.zig",
                f"-femit-bin={warm_zig / 'bin'}",
            ],
            cwd=warm_zig,
            env=env,
        )
    return env


def build_and_measure_impl(
    impl: str,
    spec: programs.ProgramSpec,
    scratch: Path,
    measure_bin: Path,
    cli: Path,
    host: Path,
    rt_dir: Path,
    env: dict,
    seed: int,
    compile_rounds: int,
    native_image_rounds: int,
    shared_state: dict,
) -> dict:
    """Measure clean compile, incremental single-function rebuild, and artifact sizes; return startup command."""
    expected_base = programs.expected_value(spec, seed, edited=False)
    expected_edited = programs.expected_value(spec, seed, edited=True)
    alt_seed = (seed + 1295) & programs.MASK64
    expected_alt = programs.expected_value(spec, alt_seed, edited=False)

    impl_dir = clean_dir(scratch / f"impl-{spec.name}-{impl.replace(' ', '_').replace('(', '').replace(')', '').replace('+', 'p')}")

    # Direct agentlang-host shares the agentlang (gcc) bundle build.
    if impl == "agentlang-host (gcc)":
        al_gcc = shared_state["agentlang (gcc)"]
        run_cmd = [host, al_gcc["so_path"], "--socket-dir", rt_dir]
        verify_command(impl, run_cmd, seed, expected_base, env=env)
        verify_command(impl, run_cmd, alt_seed, expected_alt, env=env)
        return {
            "source_loc": al_gcc["meta"]["source_loc"],
            "source_bytes": al_gcc["meta"]["source_bytes"],
            "source_files": al_gcc["meta"]["source_files"],
            "source_sha256": al_gcc["meta"]["source_sha256"],
            "edited_file": programs.edited_relpath("agentlang", spec),
            "shared_build_from": "agentlang (gcc)",
            "clean_compile": None,
            "incremental_rebuild": None,
            "artifact_size": {
                "kind": "shared_object",
                "unstripped_bytes": al_gcc["so_unstripped_bytes"],
                "stripped_bytes": al_gcc["so_stripped_bytes"],
                "strip_method": "strip --strip-unneeded",
                "breakdown": {
                    "cell_so_unstripped": al_gcc["so_unstripped_bytes"],
                    "cell_so_stripped": al_gcc["so_stripped_bytes"],
                },
            },
            "_run_cmd": run_cmd,
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl in ("agentlang (gcc)", "agentlang (clang)"):
        cc = "gcc" if "gcc" in impl else "clang"
        al_env = make_env(env, CC=cc, AGENTLANG_HOST=host, AGENTLANG_RUNTIME_DIR=rt_dir)
        clean_samples = []
        incr_samples = []
        base_meta = None
        last_bundle = None
        last_so = None
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            entry, meta = programs.write_agentlang(src_dir, spec, edited=False)
            if base_meta is None:
                base_meta = meta
            bundle = rdir / "app.albundle"
            m_clean, out_clean = run_measured(measure_bin, [cli, "--json", "build", entry, "-o", bundle], env=al_env)
            built = json.loads(out_clean)
            if not built.get("ok"):
                raise RuntimeError(f"{impl} build failed: {built}")
            clean_samples.append(m_clean)
            verify_command(impl, [cli, "run", bundle, "--"], seed, expected_base, env=al_env)
            if r == 0:
                verify_command(impl, [cli, "run", bundle, "--"], alt_seed, expected_alt, env=al_env)
            if r == compile_rounds - 1:
                last_bundle = impl_dir / "final.albundle"
                shutil.copytree(bundle, last_bundle)
                last_so = last_bundle / Path(built["result"]["binary"]).name

            # Incremental single-function edit rebuild
            edited_rel = programs.edited_relpath("agentlang", spec)
            edited_sources = programs.al_sources(spec, edited=True)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr, out_incr = run_measured(measure_bin, [cli, "--json", "build", entry, "-o", bundle], env=al_env)
            rebuilt = json.loads(out_incr)
            if not rebuilt.get("ok"):
                raise RuntimeError(f"{impl} incremental rebuild failed: {rebuilt}")
            incr_samples.append(m_incr)
            verify_command(impl, [cli, "run", bundle, "--"], seed, expected_edited, env=al_env)

        breakdown = dir_file_sizes(last_bundle)
        bundle_unstripped = sum(breakdown.values())
        so_unstripped = last_so.stat().st_size
        stripped_so = impl_dir / "cell-stripped.so"
        shutil.copy2(last_so, stripped_so)
        run_checked(["strip", "--strip-unneeded", stripped_so])
        verify_command(impl, [cli, "run", stripped_so, "--"], seed, expected_base, env=al_env)
        so_stripped = stripped_so.stat().st_size
        bundle_stripped = bundle_unstripped - so_unstripped + so_stripped
        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        if impl == "agentlang (gcc)":
            shared_state["agentlang (gcc)"] = {
                "meta": base_meta,
                "so_path": last_so,
                "so_unstripped_bytes": so_unstripped,
                "so_stripped_bytes": so_stripped,
            }
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("agentlang", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "bundle+so",
                "unstripped_bytes": bundle_unstripped,
                "stripped_bytes": bundle_stripped,
                "so_unstripped_bytes": so_unstripped,
                "so_stripped_bytes": so_stripped,
                "strip_method": "strip --strip-unneeded (on cell .so)",
                "breakdown": breakdown,
            },
            "_run_cmd": [cli, "run", last_bundle, "--"],
            "_run_cwd": None,
            "_run_env": al_env,
        }

    if impl in ("C (GCC)", "C (Clang)", "C++ (G++)"):
        is_cpp = impl == "C++ (G++)"
        compiler = "g++" if is_cpp else ("gcc" if "GCC" in impl else "clang")
        std_flag = "-std=c++17" if is_cpp else "-std=c17"
        family = "cpp" if is_cpp else "c"
        gen = programs.cpp_sources if is_cpp else programs.c_sources
        ext = ".cpp" if is_cpp else ".c"
        flags = [std_flag, "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_bin = impl_dir / "app"
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            obj_dir = clean_dir(rdir / "obj")
            meta = programs.write_files(src_dir, gen(spec, edited=False))
            if base_meta is None:
                base_meta = meta
            bin_path = rdir / "app"
            c_files = sorted(src_dir.glob(f"*{ext}"))
            if not spec.multi_module:
                m_clean = sum_measured(measure_bin, [([compiler, *flags, *c_files, "-o", bin_path], src_dir, env)])
            else:
                obj_files = [obj_dir / f"{p.stem}.o" for p in c_files]
                m_clean = sum_measured(
                    measure_bin,
                    [
                        ([compiler, *flags, "-I", src_dir, "-c", *c_files], obj_dir, env),
                        ([compiler, *obj_files, "-o", bin_path], obj_dir, env),
                    ],
                )
            clean_samples.append(m_clean)
            verify_command(impl, [bin_path], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, [bin_path], alt_seed, expected_alt, env=env)
            if r == compile_rounds - 1:
                shutil.copy2(bin_path, final_bin)

            edited_rel = programs.edited_relpath(family, spec)
            edited_sources = gen(spec, edited=True)
            edited_path = src_dir / edited_rel
            edited_path.write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            if not spec.multi_module:
                m_incr = sum_measured(measure_bin, [([compiler, *flags, *c_files, "-o", bin_path], src_dir, env)])
            else:
                obj_files = [obj_dir / f"{p.stem}.o" for p in c_files]
                m_incr = sum_measured(
                    measure_bin,
                    [
                        ([compiler, *flags, "-I", src_dir, "-c", edited_path, "-o", obj_dir / f"{edited_path.stem}.o"], obj_dir, env),
                        ([compiler, *obj_files, "-o", bin_path], obj_dir, env),
                    ],
                )
            incr_samples.append(m_incr)
            verify_command(impl, [bin_path], seed, expected_edited, env=env)

        stripped_bin = impl_dir / "app-stripped"
        shutil.copy2(final_bin, stripped_bin)
        run_checked(["strip", "--strip-all", stripped_bin])
        verify_command(impl, [stripped_bin], seed, expected_base, env=env)
        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath(family, spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "executable",
                "unstripped_bytes": final_bin.stat().st_size,
                "stripped_bytes": stripped_bin.stat().st_size,
                "strip_method": "strip --strip-all",
            },
            "_run_cmd": [final_bin],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl == "Rust (rustc)":
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_bin = impl_dir / "app"
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            meta = programs.write_files(src_dir, programs.rust_sources(spec, edited=False))
            if base_meta is None:
                base_meta = meta
            bin_path = rdir / "app"
            m_clean, _ = run_measured(
                measure_bin,
                ["rustc", "--edition=2021", "-C", "opt-level=2", src_dir / "main.rs", "-o", bin_path],
                cwd=src_dir,
                env=env,
            )
            clean_samples.append(m_clean)
            verify_command(impl, [bin_path], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, [bin_path], alt_seed, expected_alt, env=env)
            if r == compile_rounds - 1:
                shutil.copy2(bin_path, final_bin)

            # Prime incremental cache on base source (untimed), then edit one file and time incremental rebuild.
            incr_dir = clean_dir(rdir / "incr")
            run_checked(
                ["rustc", "--edition=2021", "-C", "opt-level=2", "-C", f"incremental={incr_dir}", src_dir / "main.rs", "-o", bin_path],
                cwd=src_dir,
                env=env,
            )
            edited_rel = programs.edited_relpath("rust", spec)
            edited_sources = programs.rust_sources(spec, edited=True)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr, _ = run_measured(
                measure_bin,
                ["rustc", "--edition=2021", "-C", "opt-level=2", "-C", f"incremental={incr_dir}", src_dir / "main.rs", "-o", bin_path],
                cwd=src_dir,
                env=env,
            )
            incr_samples.append(m_incr)
            verify_command(impl, [bin_path], seed, expected_edited, env=env)

        stripped_bin = impl_dir / "app-stripped"
        shutil.copy2(final_bin, stripped_bin)
        run_checked(["strip", "--strip-all", stripped_bin])
        verify_command(impl, [stripped_bin], seed, expected_base, env=env)
        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("rust", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "executable",
                "unstripped_bytes": final_bin.stat().st_size,
                "stripped_bytes": stripped_bin.stat().st_size,
                "strip_method": "strip --strip-all",
            },
            "_run_cmd": [final_bin],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl == "Go":
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_bin = impl_dir / "app"
        stripped_bin = impl_dir / "app-stripped"
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            # Unique module name ensures clean build compiles all project packages while reusing warm stdlib cache.
            mod_name = f"bench/{spec.name}_r{r}"
            programs.write_files(src_dir, programs.go_sources(spec, edited=False, module_name=mod_name))
            if base_meta is None:
                # Hash canonical module-independent source for reproducibility.
                canonical = programs.write_files(impl_dir / "canonical", programs.go_sources(spec, edited=False))
                base_meta = canonical
            bin_path = rdir / "app"
            m_clean, _ = run_measured(
                measure_bin,
                ["go", "build", "-trimpath", "-buildvcs=false", "-o", bin_path, "."],
                cwd=src_dir,
                env=env,
            )
            clean_samples.append(m_clean)
            verify_command(impl, [bin_path], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, [bin_path], alt_seed, expected_alt, env=env)
            if r == compile_rounds - 1:
                shutil.copy2(bin_path, final_bin)
                run_checked(
                    ["go", "build", "-trimpath", "-buildvcs=false", "-ldflags=-s -w", "-o", stripped_bin, "."],
                    cwd=src_dir,
                    env=env,
                )
                verify_command(impl, [stripped_bin], seed, expected_base, env=env)

            edited_rel = programs.edited_relpath("go", spec)
            edited_sources = programs.go_sources(spec, edited=True, module_name=mod_name)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr, _ = run_measured(
                measure_bin,
                ["go", "build", "-trimpath", "-buildvcs=false", "-o", bin_path, "."],
                cwd=src_dir,
                env=env,
            )
            incr_samples.append(m_incr)
            verify_command(impl, [bin_path], seed, expected_edited, env=env)

        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("go", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "executable",
                "unstripped_bytes": final_bin.stat().st_size,
                "stripped_bytes": stripped_bin.stat().st_size,
                "strip_method": "go build -ldflags=-s -w",
            },
            "_run_cmd": [final_bin],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl == "Java (HotSpot)":
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_classes = impl_dir / "classes"
        final_jar = impl_dir / "app.jar"
        stripped_jar = impl_dir / "app-stripped.jar"
        stripped_classes = impl_dir / "classes-stripped"
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            classes_dir = clean_dir(rdir / "classes")
            meta = programs.write_files(src_dir, programs.java_sources(spec, edited=False))
            if base_meta is None:
                base_meta = meta
            java_files = sorted(src_dir.glob("*.java"))
            m_clean, _ = run_measured(measure_bin, ["javac", "-d", classes_dir, *java_files], cwd=src_dir, env=env)
            clean_samples.append(m_clean)
            verify_command(impl, ["java", "-cp", classes_dir, "Main"], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, ["java", "-cp", classes_dir, "Main"], alt_seed, expected_alt, env=env)
            if r == compile_rounds - 1:
                shutil.copytree(classes_dir, final_classes)
                run_checked(["jar", "cfe", final_jar, "Main", "-C", final_classes, "."], env=env)
                verify_command(impl, ["java", "-jar", final_jar], seed, expected_base, env=env)
                stripped_classes.mkdir(parents=True, exist_ok=True)
                run_checked(["javac", "-g:none", "-d", stripped_classes, *java_files], cwd=src_dir, env=env)
                run_checked(["jar", "cfe", stripped_jar, "Main", "-C", stripped_classes, "."], env=env)
                verify_command(impl, ["java", "-jar", stripped_jar], seed, expected_base, env=env)

            edited_rel = programs.edited_relpath("java", spec)
            edited_sources = programs.java_sources(spec, edited=True)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr, _ = run_measured(
                measure_bin,
                ["javac", "-cp", classes_dir, "-d", classes_dir, src_dir / edited_rel],
                cwd=src_dir,
                env=env,
            )
            incr_samples.append(m_incr)
            verify_command(impl, ["java", "-cp", classes_dir, "Main"], seed, expected_edited, env=env)

        classes_unstripped = sum(dir_file_sizes(final_classes).values())
        classes_stripped = sum(dir_file_sizes(stripped_classes).values())
        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("java", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "jar+classes",
                "unstripped_bytes": final_jar.stat().st_size,
                "stripped_bytes": stripped_jar.stat().st_size,
                "classes_unstripped_bytes": classes_unstripped,
                "classes_stripped_bytes": classes_stripped,
                "strip_method": "javac -g:none",
            },
            "_run_cmd": ["java", "-jar", final_jar],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl == "Java (GraalVM native-image)":
        graal_javac = GRAALVM_HOME / "bin" / "javac"
        native_image = [
            GRAALVM_HOME / "bin" / "native-image",
            "-H:+UnlockExperimentalVMOptions",
            "-H:-DeleteLocalSymbols",
            "-H:-UnlockExperimentalVMOptions",
        ]
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_bin = impl_dir / "app"
        for r in range(native_image_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            classes_dir = clean_dir(rdir / "classes")
            meta = programs.write_files(src_dir, programs.java_sources(spec, edited=False))
            if base_meta is None:
                base_meta = meta
            java_files = sorted(src_dir.glob("*.java"))
            bin_path = rdir / "app"
            m_clean = sum_measured(
                measure_bin,
                [
                    ([graal_javac, "-d", classes_dir, *java_files], src_dir, env),
                    ([*native_image, "-cp", classes_dir, "Main", "-o", bin_path], rdir, env),
                ],
            )
            clean_samples.append(m_clean)
            verify_command(impl, [bin_path], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, [bin_path], alt_seed, expected_alt, env=env)
            if r == native_image_rounds - 1:
                shutil.copy2(bin_path, final_bin)

            edited_rel = programs.edited_relpath("java", spec)
            edited_sources = programs.java_sources(spec, edited=True)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr = sum_measured(
                measure_bin,
                [
                    ([graal_javac, "-cp", classes_dir, "-d", classes_dir, src_dir / edited_rel], src_dir, env),
                    ([*native_image, "-cp", classes_dir, "Main", "-o", bin_path], rdir, env),
                ],
            )
            incr_samples.append(m_incr)
            verify_command(impl, [bin_path], seed, expected_edited, env=env)

        stripped_bin = impl_dir / "app-stripped"
        shutil.copy2(final_bin, stripped_bin)
        run_checked(["strip", "--strip-all", stripped_bin])
        verify_command(impl, [stripped_bin], seed, expected_base, env=env)
        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("java", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "executable",
                "unstripped_bytes": final_bin.stat().st_size,
                "stripped_bytes": stripped_bin.stat().st_size,
                "strip_method": "strip --strip-all",
            },
            "_run_cmd": [final_bin],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl == "Zig":
        clean_samples = []
        incr_samples = []
        base_meta = None
        final_bin = impl_dir / "app"
        stripped_bin = impl_dir / "app-stripped"
        for r in range(compile_rounds):
            rdir = clean_dir(impl_dir / f"r{r}")
            src_dir = rdir / "src"
            local_cache = clean_dir(rdir / "local-cache")
            meta = programs.write_files(src_dir, programs.zig_sources(spec, edited=False))
            if base_meta is None:
                base_meta = meta
            bin_path = rdir / "app"
            m_clean, _ = run_measured(
                measure_bin,
                [
                    "zig",
                    "build-exe",
                    "-O",
                    "ReleaseSafe",
                    "--cache-dir",
                    local_cache,
                    src_dir / "main.zig",
                    f"-femit-bin={bin_path}",
                ],
                cwd=src_dir,
                env=env,
            )
            clean_samples.append(m_clean)
            verify_command(impl, [bin_path], seed, expected_base, env=env)
            if r == 0:
                verify_command(impl, [bin_path], alt_seed, expected_alt, env=env)
            if r == compile_rounds - 1:
                shutil.copy2(bin_path, final_bin)
                run_checked(
                    [
                        "zig",
                        "build-exe",
                        "-O",
                        "ReleaseSafe",
                        "-fstrip",
                        "--cache-dir",
                        local_cache,
                        src_dir / "main.zig",
                        f"-femit-bin={stripped_bin}",
                    ],
                    cwd=src_dir,
                    env=env,
                )
                verify_command(impl, [stripped_bin], seed, expected_base, env=env)

            edited_rel = programs.edited_relpath("zig", spec)
            edited_sources = programs.zig_sources(spec, edited=True)
            (src_dir / edited_rel).write_text("\n".join(edited_sources[edited_rel]) + "\n", encoding="utf-8")
            m_incr, _ = run_measured(
                measure_bin,
                [
                    "zig",
                    "build-exe",
                    "-O",
                    "ReleaseSafe",
                    "--cache-dir",
                    local_cache,
                    src_dir / "main.zig",
                    f"-femit-bin={bin_path}",
                ],
                cwd=src_dir,
                env=env,
            )
            incr_samples.append(m_incr)
            verify_command(impl, [bin_path], seed, expected_edited, env=env)

        clean_stat = summarize_compile(clean_samples)
        incr_stat = summarize_compile(incr_samples)
        incr_stat["ratio_vs_clean"] = incr_stat["median_ms"] / clean_stat["median_ms"]
        return {
            **base_meta,
            "edited_file": programs.edited_relpath("zig", spec),
            "clean_compile": clean_stat,
            "incremental_rebuild": incr_stat,
            "artifact_size": {
                "kind": "executable",
                "unstripped_bytes": final_bin.stat().st_size,
                "stripped_bytes": stripped_bin.stat().st_size,
                "strip_method": "zig build-exe -fstrip",
            },
            "_run_cmd": [final_bin],
            "_run_cwd": None,
            "_run_env": env,
        }

    if impl in ("Node.js", "Python"):
        is_node = impl == "Node.js"
        family = "node" if is_node else "python"
        gen = programs.node_sources if is_node else programs.python_sources
        base_dir = clean_dir(impl_dir / "base")
        edited_dir = clean_dir(impl_dir / "edited")
        base_meta = programs.write_files(base_dir, gen(spec, edited=False))
        programs.write_files(edited_dir, gen(spec, edited=True))
        entry = base_dir / ("main.js" if is_node else "main.py")
        edited_entry = edited_dir / ("main.js" if is_node else "main.py")
        cmd = ["node", entry] if is_node else [sys.executable, "-sEB", entry]
        edited_cmd = ["node", edited_entry] if is_node else [sys.executable, "-sEB", edited_entry]
        verify_command(impl, cmd, seed, expected_base, env=env)
        verify_command(impl, cmd, alt_seed, expected_alt, env=env)
        verify_command(impl, edited_cmd, seed, expected_edited, env=env)
        return {
            **base_meta,
            "edited_file": programs.edited_relpath(family, spec),
            "clean_compile": None,
            "incremental_rebuild": None,
            "artifact_size": {
                "kind": "source",
                "unstripped_bytes": base_meta["source_bytes"],
                "stripped_bytes": None,
                "strip_method": "none (interpreted source)",
            },
            "_run_cmd": cmd,
            "_run_cwd": None,
            "_run_env": env,
        }

    raise ValueError(f"unknown implementation: {impl}")


def rotation(names: list[str], round_index: int) -> list[str]:
    offset = round_index % len(names)
    ordered = names[offset:] + names[:offset]
    if (round_index // len(names)) % 2:
        ordered.reverse()
    return ordered


def cpu_model(cpu: int) -> str:
    try:
        for block in Path("/proc/cpuinfo").read_text(encoding="utf-8").split("\n\n"):
            fields = {}
            for line in block.splitlines():
                if ":" in line:
                    k, v = line.split(":", 1)
                    fields[k.strip()] = v.strip()
            if fields.get("processor") == str(cpu):
                return fields.get("model name", "unknown")
    except OSError:
        pass
    return "unknown"


def cpu_conditions(cpu: int) -> dict:
    def read_opt(path: Path):
        try:
            return path.read_text(encoding="utf-8").strip()
        except OSError:
            return None

    cpufreq = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq")
    return {
        "governor": read_opt(cpufreq / "scaling_governor"),
        "energy_performance_preference": read_opt(cpufreq / "energy_performance_preference"),
    }


def tool_version(cmd: list[str]) -> str:
    proc = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True)
    for line in proc.stdout.splitlines():
        if line.strip():
            return line.strip()
    return ""


def collect_versions() -> dict[str, str]:
    tools = {
        "gcc": ["gcc", "--version"],
        "clang": ["clang", "--version"],
        "g++": ["g++", "--version"],
        "rustc": ["rustc", "--version"],
        "go": ["go", "version"],
        "javac": ["javac", "-version"],
        "java": ["java", "-version"],
        "graalvm_javac": [str(GRAALVM_HOME / "bin" / "javac"), "-version"],
        "native_image": [str(GRAALVM_HOME / "bin" / "native-image"), "--version"],
        "zig": ["zig", "version"],
        "node": ["node", "--version"],
        "python3": [sys.executable, "--version"],
        "strip": ["strip", "--version"],
    }
    return {name: tool_version(cmd) for name, cmd in tools.items()}


def run_benchmark(
    *,
    cli: Path,
    cpu: int,
    sizes: list[str],
    languages: list[str],
    compile_rounds: int,
    native_image_rounds: int,
    startup_samples: int,
    seed: int,
    pin_cpu: bool = True,
) -> dict:
    if "agentlang-host (gcc)" in languages and "agentlang (gcc)" not in languages:
        raise ValueError("agentlang-host (gcc) requires agentlang (gcc) to be selected")
    prev_affinity = os.sched_getaffinity(0)
    if pin_cpu:
        os.sched_setaffinity(0, {cpu})
    try:
        return _run_benchmark_inner(
            cli=cli,
            cpu=cpu if pin_cpu else None,
            sizes=sizes,
            languages=languages,
            compile_rounds=compile_rounds,
            native_image_rounds=native_image_rounds,
            startup_samples=startup_samples,
            seed=seed,
        )
    finally:
        if pin_cpu:
            os.sched_setaffinity(0, prev_affinity)


def _run_benchmark_inner(
    *,
    cli: Path,
    cpu: int | None,
    sizes: list[str],
    languages: list[str],
    compile_rounds: int,
    native_image_rounds: int,
    startup_samples: int,
    seed: int,
) -> dict:
    selected = set(languages)
    status = subprocess.check_output(
        ["git", "status", "--porcelain", "--untracked-files=normal"],
        cwd=ROOT,
        text=True,
        env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"},
    )
    uname = os.uname()
    source_files = [
        Path(__file__),
        SUITE / "measure.c",
        SUITE / "programs.py",
    ]
    probe_cpu = cpu if cpu is not None else min(os.sched_getaffinity(0))
    report = {
        "schema": "agentlang.startup-size-compile/v1",
        "git_revision": run_checked(["git", "-C", ROOT, "rev-parse", "HEAD"]).strip(),
        "worktree_dirty": bool(status),
        "started_utc": datetime.now(timezone.utc).isoformat(),
        "cpu": cpu,
        "cpu_model": cpu_model(probe_cpu),
        "conditions": cpu_conditions(probe_cpu),
        "kernel": uname.release,
        "machine": uname.machine,
        "platform": platform.platform(),
        "compile_rounds": compile_rounds,
        "native_image_rounds": native_image_rounds,
        "startup_samples": startup_samples,
        "seed": seed,
        "agentlang_cli_sha256": hashlib.sha256(cli.read_bytes()).hexdigest(),
        "benchmark_source_sha256": {
            str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in source_files
        },
        "tool_versions": collect_versions(),
        "dockerfile_sha256": hashlib.sha256((ROOT / "bench/docker/Dockerfile").read_bytes()).hexdigest(),
        "method": {
            "timing": "monotonic wall clock via native C17 fork/execvp/wait4 launcher (measure.c); p95 is nearest rank",
            "rss": "Linux wait4 rusage.ru_maxrss in KiB (largest process in waited child tree, not summed); native parent avoids inheriting Python RSS",
            "compile": "clean build compiles all project files; incremental edits one function in the leaf module (m7 for medium, main for small) and verifies the changed oracle output; Go and Zig standard-library caches are pre-warmed outside timed rounds",
            "strip": "every stripped binary/bundle/jar is re-verified against the numerical oracle before reporting its size",
            "cold_startup": "fresh process per sample in balanced rotated order across implementations; runtime seed passed on CLI prevents constant folding",
        },
        "sizes": {},
    }

    with tempfile.TemporaryDirectory(prefix="al-ssc-", dir="/tmp") as tmp:
        scratch = Path(tmp)
        rt_dir = scratch / "al-rt"
        rt_dir.mkdir(mode=0o700)
        measure_bin = build_measure_helper(scratch)
        host, host_sizes = build_agentlang_host(scratch)
        report["runtime_sizes"] = {
            "agentlang_cli_bytes": cli.stat().st_size,
            **host_sizes,
        }
        report["agentlang_host_sha256"] = hashlib.sha256(host.read_bytes()).hexdigest()
        base_env = warm_toolchains(scratch, os.environ, selected)

        for size_name in sizes:
            spec = programs.SPECS[size_name]
            expected_base = programs.expected_value(spec, seed, edited=False)
            expected_edited = programs.expected_value(spec, seed, edited=True)
            shared_state: dict = {}
            built_impls: dict[str, dict] = {}
            for impl in languages:
                print(f"[{size_name}] building & measuring compile/size: {impl}", file=sys.stderr, flush=True)
                built_impls[impl] = build_and_measure_impl(
                    impl,
                    spec,
                    scratch,
                    measure_bin,
                    cli,
                    host,
                    rt_dir,
                    base_env,
                    seed,
                    compile_rounds,
                    native_image_rounds,
                    shared_state,
                )

            # Cold startup: balanced rotation across startup_samples fresh processes per implementation.
            startup_wall: dict[str, list[int]] = {impl: [] for impl in languages}
            startup_rss: dict[str, list[int]] = {impl: [] for impl in languages}
            orders: list[list[str]] = []
            for s_idx in range(startup_samples):
                order = rotation(list(languages), s_idx)
                orders.append(order)
                for impl in order:
                    entry = built_impls[impl]
                    cmd = entry["_run_cmd"]
                    if impl == "agentlang-host (gcc)":
                        full_cmd = [*cmd, "--arg", str(seed)]
                    else:
                        full_cmd = [*cmd, str(seed)]
                    m, out = run_measured(measure_bin, full_cmd, cwd=entry["_run_cwd"], env=entry["_run_env"])
                    actual = parse_output(impl, out)
                    if actual != expected_base:
                        raise ValueError(f"{size_name} {impl} cold sample {s_idx}: {actual} != {expected_base}")
                    startup_wall[impl].append(m["wall_ns"])
                    startup_rss[impl].append(m["peak_rss_kib"])

            cleaned_impls = {}
            for impl in languages:
                entry = {k: v for k, v in built_impls[impl].items() if not k.startswith("_")}
                entry["cold_startup"] = {
                    "samples": startup_samples,
                    "wall_ns": startup_wall[impl],
                    "wall_ms": summarize_ms(startup_wall[impl]),
                    "peak_rss_kib": summarize_int(startup_rss[impl]),
                }
                cleaned_impls[impl] = entry

            report["sizes"][size_name] = {
                "target_loc": spec.target_loc,
                "module_count": len(spec.counts) + (1 if spec.multi_module else 0),
                "function_count": spec.function_count,
                "seed": seed,
                "expected_base": expected_base,
                "expected_edited": expected_edited,
                "startup_order": orders,
                "implementations": cleaned_impls,
            }

    return report


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--sizes", nargs="+", choices=list(programs.SPECS), default=["small", "medium"])
    parser.add_argument("--languages", nargs="+", choices=list(ALL_IMPLEMENTATIONS), default=list(ALL_IMPLEMENTATIONS))
    parser.add_argument("--compile-rounds", type=int, default=3)
    parser.add_argument("--native-image-rounds", type=int, default=1)
    parser.add_argument("--startup-samples", type=int, default=20)
    parser.add_argument("--seed", type=int, default=programs.DEFAULT_SEED)
    parser.add_argument(
        "--agentlang",
        type=Path,
        default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")),
    )
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(argv)
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    if len(set(args.sizes)) != len(args.sizes):
        parser.error("--sizes must be distinct")
    if len(set(args.languages)) != len(args.languages):
        parser.error("--languages must be distinct")
    if args.compile_rounds < 1 or args.native_image_rounds < 1 or args.startup_samples < 1:
        parser.error("--compile-rounds, --native-image-rounds, and --startup-samples must be positive")
    if args.seed < 0 or args.seed > programs.MASK64:
        parser.error("--seed must fit in u64")
    return args


def main(argv=None):
    args = parse_args(argv)
    cli = args.agentlang.resolve()
    if not cli.is_file():
        raise FileNotFoundError(f"agentlang binary missing: {cli}")
    report = run_benchmark(
        cli=cli,
        cpu=args.cpu,
        sizes=args.sizes,
        languages=args.languages,
        compile_rounds=args.compile_rounds,
        native_image_rounds=args.native_image_rounds,
        startup_samples=args.startup_samples,
        seed=args.seed,
    )
    encoded = json.dumps(report, indent=2) + "\n"
    if args.output is not None:
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)


if __name__ == "__main__":
    main()
