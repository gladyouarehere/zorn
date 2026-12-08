#!/usr/bin/env python3
"""Compare the checked sandbox renderer with its C control on one container CPU."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
REFERENCE = HERE / "reference"
RESOLUTIONS = ((320, 180), (640, 360), (1280, 720), (1920, 1080))
COMPILERS = ("gcc", "clang")
PATH_FRAMES = 64
WARMUP = 8
SAMPLES = 100
BATCHES = 3
BATCH_FRAMES = 32
PERIOD_NS = 16_000_000
C_FLAGS = ("-std=c17", "-O2", "-fno-strict-aliasing", "-ffp-contract=off",
           "-Wall", "-Wextra", "-Wpedantic", "-Werror")
COMMANDS = []


def command(args, *, env=None, cwd=None):
    args = [str(x) for x in args]
    COMMANDS.append({"argv": args, "cwd": str(cwd or ROOT),
                     "cc": env.get("CC") if env else None})
    result = subprocess.run(args, cwd=cwd or ROOT, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=600)
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {args}\n{result.stdout}\n{result.stderr}")
    return result.stdout


def checked_json(args, *, env=None):
    output = json.loads(command(args, env=env))
    if output.get("ok") is False:
        raise RuntimeError(f"command refused: {output}")
    return output


def rpc(socket_path, method, params):
    import socket
    request = {"v": 1, "id": "sandbox-bench", "method": method, "params": params,
               "timeout_ms": 120000}
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(180)
        conn.connect(str(socket_path))
        conn.sendall(json.dumps(request).encode() + b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline())
    if not reply.get("ok"):
        raise RuntimeError(f"{method} failed: {reply}")
    return reply["result"]


def tick(path, count):
    result = rpc(path, "tick", {"count": count})
    if result.get("ticks_run") != count:
        raise RuntimeError(f"skipped or failed frames: {result}")


def state(path, field):
    return rpc(path, "state", {"path": field})["value"]


def last_step(path, expected_steps):
    timing = rpc(path, "inspect", {"brief": True})["timing"]
    start, end = timing["last_step_start_ns"], timing["last_step_end_ns"]
    if timing["steps"] != expected_steps or not (0 < start < end):
        raise RuntimeError(f"invalid host timing: {timing}")
    return end - start


def process_rss(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmHWM:"):
            words = line.split()
            if len(words) == 3 and words[2] == "kB" and int(words[1]) > 0:
                return int(words[1])
    raise RuntimeError("host did not report peak RSS")


@contextmanager
def running_host(host, binary, runtime):
    runtime.mkdir(mode=0o700)
    args = [str(host), str(binary), "--paused", "--socket-dir", str(runtime),
            "--tick-ms", "16", "--request-timeout-ms", "120000"]
    COMMANDS.append({"argv": args, "cwd": str(ROOT), "cc": None})
    process = subprocess.Popen(args, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    path = None
    try:
        line = process.stdout.readline()
        try:
            ready = json.loads(line)
            if not ready.get("ready") or ready.get("pid") != process.pid:
                raise ValueError(f"invalid ready message: {ready}")
            path = Path(ready["socket"])
        except (ValueError, KeyError) as error:
            raise RuntimeError(f"host failed before ready: {line!r}") from error
        yield process, path
    finally:
        if process.poll() is None:
            if path is not None:
                try:
                    rpc(path, "shutdown", {})
                except (OSError, ValueError, RuntimeError):
                    process.terminate()
            else:
                process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        stderr = process.stderr.read()
        process.stdout.close()
        process.stderr.close()
        if process.returncode:
            raise RuntimeError(f"host exited {process.returncode}: {stderr}")


def verify_checksums(expected, actual, label):
    if len(expected) != PATH_FRAMES or len(actual) != PATH_FRAMES:
        raise ValueError(f"{label}: incomplete camera path ({len(expected)}, {len(actual)})")
    for index, (c, zorn) in enumerate(zip(expected, actual)):
        if (not isinstance(c, str) or len(c) != 16 or
                any(ch not in "0123456789abcdef" for ch in c) or c != zorn):
            raise ValueError(f"{label}: frame {index} checksum mismatch: C={c!r} Zorn={zorn!r}")
    if len(set(actual)) < 2:
        raise ValueError(f"{label}: camera path did not produce changing frames")


def preflight_then_measure(cases, validate, measure):
    """No timed run is started unless every compiler and resolution passes."""
    verified = [validate(case) for case in cases]
    return verified, [measure(case, index) for index, case in enumerate(cases)]


def distribution(values):
    if not values or any(type(value) is not int or value <= 0 for value in values):
        raise ValueError("missing or invalid timing samples")
    ordered = sorted(values)
    nearest = lambda p: ordered[math.ceil(p * len(ordered)) - 1]
    return {"p50_ns": statistics.median(ordered), "p95_ns": nearest(.95),
            "p99_ns": nearest(.99), "max_ns": ordered[-1]}


def summarize(sample):
    for key, count in (("warmup_ns", WARMUP), ("latency_ns", SAMPLES),
                       ("schedule_lateness_ns", SAMPLES), ("throughput_batch_ns", BATCHES)):
        values = sample.get(key)
        if not isinstance(values, list) or len(values) != count:
            raise ValueError(f"missing {key} samples")
        if any(type(x) is not int or x < (0 if key == "schedule_lateness_ns" else 1) for x in values):
            raise ValueError(f"invalid {key} samples")
    if type(sample.get("peak_rss_kib")) is not int or sample["peak_rss_kib"] <= 0:
        raise ValueError("invalid peak RSS")
    return {**sample, "frame_time": distribution(sample["latency_ns"]),
            "uncapped_fps": [BATCH_FRAMES * 1_000_000_000 / ns for ns in sample["throughput_batch_ns"]]}


def zorn_checksums(host, binary, runtime):
    with running_host(host, binary, runtime) as (_, path):
        checksums = []
        for _ in range(PATH_FRAMES):
            tick(path, 1)
            checksums.append(f"{state(path, 'checksum'):016x}")
        if state(path, "frames") != PATH_FRAMES or state(path, "validate") is not True:
            raise RuntimeError("Zorn validation did not execute every frame")
        return checksums


def zorn_measure(host, binary, runtime, cli, cc):
    with running_host(host, binary, runtime) as (process, path):
        env = dict(os.environ, CC=cc, ZORN_HOST=str(host))
        checked_json([cli, "--json", "exec", path, "state.validate = false;"], env=env)
        if state(path, "validate") is not False or state(path, "frames") != 0:
            raise RuntimeError("unexpected measurement state")
        step_count = rpc(path, "inspect", {"brief": True})["timing"]["steps"]
        warmup = []
        for _ in range(WARMUP):
            tick(path, 1)
            step_count += 1
            warmup.append(last_step(path, step_count))
        latency, late = [], []
        deadline = time.monotonic_ns()
        for _ in range(SAMPLES):
            remaining = deadline - time.monotonic_ns()
            if remaining > 0:
                time.sleep(remaining / 1e9)
            start = time.monotonic_ns()
            late.append(max(0, start - deadline))
            tick(path, 1)
            step_count += 1
            latency.append(last_step(path, step_count))
            deadline += PERIOD_NS
        batches = []
        for _ in range(BATCHES):
            start = time.monotonic_ns()
            tick(path, BATCH_FRAMES)
            batches.append(time.monotonic_ns() - start)
            step_count += BATCH_FRAMES
            last_step(path, step_count)
        frames = WARMUP + SAMPLES + BATCHES * BATCH_FRAMES
        if state(path, "frames") != frames or state(path, "validate") is not False:
            raise RuntimeError("Zorn measurement skipped or added frames")
        return {"warmup_ns": warmup, "latency_ns": latency, "schedule_lateness_ns": late,
                "throughput_batch_ns": batches, "peak_rss_kib": process_rss(process.pid)}


def load_fixture():
    spec = importlib.util.spec_from_file_location("sandbox_bench_fixture", REFERENCE / "zorn/fixture.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def file_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run():
    affinity = sorted(os.sched_getaffinity(0))
    if not Path("/.dockerenv").exists() or len(affinity) != 1 or os.environ.get("BENCH_CPU") != str(affinity[0]):
        raise RuntimeError("run inside bench/docker/run.sh --cpu N on exactly one CPU")
    cli = Path(os.environ["ZORN"]).resolve()
    if not cli.is_file() or not os.access(cli, os.X_OK):
        raise RuntimeError("ZORN must name the container-built CLI")
    fixture = load_fixture()
    cpuinfo = Path("/proc/cpuinfo").read_text().splitlines()
    metadata = {"utc": datetime.now(timezone.utc).isoformat(), "platform": platform.platform(),
                "cpu": affinity[0], "cpu_model": next((x.split(":", 1)[1].strip() for x in cpuinfo
                                                         if x.startswith("model name")), None),
                "revision": command(["git", "rev-parse", "HEAD"]).strip(),
                "zorn_sha256": file_hash(cli),
                "compilers": {cc: command([cc, "--version"]).splitlines()[0] for cc in COMPILERS}}
    source_paths = [*sorted((ROOT / "examples/sandbox").glob("*.zorn*")),
                    *sorted((ROOT / "examples/sandbox/render").glob("*.zorn*")),
                    *sorted((ROOT / "stdlib/math3d").glob("*.zorn*")),
                    REFERENCE / "scene.c", REFERENCE / "scene.h", REFERENCE / "driver.c",
                    REFERENCE / "zorn/fixture.py", HERE / "compare.py"]
    metadata["source_sha256"] = {str(p.relative_to(ROOT)): file_hash(p) for p in source_paths}
    with tempfile.TemporaryDirectory(prefix="sandbox-bench-", dir="/tmp") as temp:
        out = Path(temp)
        build = out / "host"
        command(["make", "-C", ROOT / "runtime", f"BUILD={build}", f"{build}/zorn-host.profile"])
        host = build / "zorn-host"
        if not (build / "zorn-host.profile").is_file():
            raise RuntimeError("production host did not qualify")
        metadata["host_sha256"] = file_hash(host)
        drivers = {}
        for cc in COMPILERS:
            driver = out / f"reference-{cc}"
            command([cc, *C_FLAGS, REFERENCE / "scene.c", REFERENCE / "driver.c", "-lm", "-o", driver])
            drivers[cc] = driver
        cases = []
        for width, height in RESOLUTIONS:
            project = fixture.prepare(ROOT, out / f"p{width}", width, height)
            for cc in COMPILERS:
                bundle = out / f"{width}-{cc}.zornbundle"
                env = dict(os.environ, CC=cc, ZORN_HOST=str(host))
                checked_json([cli, "--json", "build", project, "-o", bundle], env=env)
                manifest = json.loads((bundle / "manifest.json").read_text())
                cases.append({"width": width, "height": height, "cc": cc,
                              "binary": bundle / manifest["binary"], "manifest": manifest})
        validated_by_size = {}

        def validate(case):
            width, height, cc = case["width"], case["height"], case["cc"]
            ref = json.loads(command([drivers[cc], "verify", width, height, PATH_FRAMES]))["checksums"]
            actual = zorn_checksums(host, case["binary"], out / f"v{width}-{cc}")
            verify_checksums(ref, actual, f"{width}x{height} {cc}")
            if width in validated_by_size and validated_by_size[width] != actual:
                raise ValueError(f"{width}x{height}: gcc and clang frames differ")
            validated_by_size[width] = actual
            return {"width": width, "height": height, "compiler": cc, "checksums": actual}

        def measure(case, index):
            width, height, cc = case["width"], case["height"], case["cc"]
            def native():
                return json.loads(command([drivers[cc], "measure", width, height, WARMUP, SAMPLES,
                                           BATCHES, BATCH_FRAMES, PERIOD_NS]))
            def zorn():
                return zorn_measure(host, case["binary"], out / f"m{width}-{cc}", cli, cc)
            order = (("C", native), ("zorn", zorn)) if index % 2 == 0 else (("zorn", zorn), ("C", native))
            results = {name: summarize(work()) for name, work in order}
            manifest = case["manifest"]
            return {"width": width, "height": height, "compiler": cc, "order": [name for name, _ in order],
                    "zorn_build": {key: manifest.get(key) for key in ("ir_hash", "bundle_hash", "compiler_version", "build")},
                    "results": results}

        validations, results = preflight_then_measure(cases, validate, measure)
        return {"format": "zorn.sandbox-comparison/v1", "metadata": metadata,
                "reproduce": "bench/docker/run.sh --cpu 5 -- python3 bench/sandbox/compare.py --profile matched",
                "configuration": {"resolutions": RESOLUTIONS, "camera_path_frames": PATH_FRAMES,
                                  "fixed_dt_seconds": 0.016, "warmup_frames": WARMUP,
                                  "real_time_samples": SAMPLES, "frame_period_ns": PERIOD_NS,
                                  "throughput_batches": BATCHES, "frames_per_batch": BATCH_FRAMES,
                                  "checksum": "FNV-1a 64 of row-major RGBA bytes"},
                "limitations": ["Headless full-scene rendering; excludes window presentation, input and picking metadata.",
                                "Live-authoring speed is a separate measurement, not compared with C here.",
                                "Zorn step times use host timestamps; C uses CLOCK_MONOTONIC around the direct call.",
                                "Zorn uncapped batches include one RPC round trip; C batches use in-process wall time.",
                                "Peak RSS is process high-water RSS, including the Zorn host or C driver respectively.",
                                "Paced frames use a 16 ms period; schedule lateness is recorded separately.",
                                "Checksum calculation is validation-only and excluded from both timed renderers.",
                                "Container scheduling, host load and hash collisions can affect interpretation."],
                "validation": validations, "results": results, "commands": COMMANDS}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=["matched"], required=True)
    parser.add_argument("--report", type=Path, help="write JSON report instead of stdout")
    args = parser.parse_args()
    report = json.dumps(run(), indent=2) + "\n"
    if args.report:
        args.report.write_text(report)
    else:
        sys.stdout.write(report)


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, ValueError, OSError, subprocess.SubprocessError) as error:
        print(f"sandbox comparison: {error}", file=sys.stderr)
        sys.exit(1)
