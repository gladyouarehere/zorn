#!/usr/bin/env python3
"""Measure real paused-host steps; run from any directory with python3 bench.py."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import socket
import statistics
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
ZORN = Path(os.environ.get("ZORN", ROOT / "compiler/target/debug/zorn"))
HOST = Path(os.environ.get("ZORN_HOST", ROOT / "runtime/build/zorn-host"))
CC = os.environ.get("CC", "cc")
WARMUP = 3
SAMPLES = 30


def command(env, *args):
    p = subprocess.run([str(ZORN), "--json", *map(str, args)], env=env,
                       capture_output=True, text=True, timeout=300)
    if p.returncode:
        raise RuntimeError(f"zorn {args}: {p.stdout} {p.stderr}")
    reply = json.loads(p.stdout)
    if not reply["ok"]:
        raise RuntimeError(f"zorn {args}: {reply}")
    return reply["result"]


def rpc(path, method, params):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(120)
        conn.connect(path)
        conn.sendall(json.dumps({"v": 1, "id": "bench", "method": method, "params": params}).encode() + b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline())
    if not reply["ok"]:
        raise RuntimeError(f"{method}: {reply}")
    return reply["result"]


def distribution(samples):
    ordered = sorted(samples)
    return {"median_ms": statistics.median(samples),
            "p95_ms": ordered[math.ceil(0.95 * len(ordered)) - 1],
            "max_ms": ordered[-1], "samples_ms": samples}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", type=Path, help="write the full measurement report to this path")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="zorn-bench-") as tmp:
        runtime = Path(tmp) / "rt"
        runtime.mkdir(mode=0o700)
        env = dict(os.environ, ZORN_RUNTIME_DIR=str(runtime), ZORN_HOST=str(HOST), CC=CC)
        started = command(env, "run", HERE / "bench.zornproj", "--paused", "--detach")
        try:
            rows = []
            for width, height in ((320, 180), (640, 360), (1280, 720)):
                for triangles in (1000, 10000):
                    command(env, "call", started["id"], "configure", width, height, triangles)
                    samples = []
                    warmup = []
                    timing = rpc(started["socket"], "inspect", {"brief": True})["timing"]
                    steps = timing["steps"]
                    for i in range(WARMUP + SAMPLES):
                        rpc(started["socket"], "tick", {"count": 1})
                        timing = rpc(started["socket"], "inspect", {"brief": True})["timing"]
                        if timing["steps"] != steps + 1:
                            raise RuntimeError(f"step did not complete: {timing}")
                        steps += 1
                        elapsed = (timing["last_step_end_ns"] - timing["last_step_start_ns"]) / 1e6
                        if i < WARMUP:
                            warmup.append(elapsed)
                        else:
                            samples.append(elapsed)
                        if width == 320 and triangles == 1000 and elapsed > 16:
                            raise RuntimeError(f"320x180/1000 exceeded 16 ms: {elapsed:.3f} ms")
                    visible = command(env, "call", started["id"], "visible")
                    if visible.get("value") is not True:
                        raise RuntimeError(f"no visible fragments: {visible}")
                    row = {"width": width, "height": height, "triangles": triangles,
                           "warmup_ms": warmup, **distribution(samples)}
                    rows.append(row)
                    print(f"{width}x{height} {triangles}: median {row['median_ms']:.3f} ms, "
                          f"p95 {row['p95_ms']:.3f} ms, max {row['max_ms']:.3f} ms", flush=True)
            report = {"host": platform.platform(), "cpu": platform.processor() or
                      next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                            if line.startswith("model name")), "unknown"),
                      "compiler": subprocess.check_output([CC, "--version"], text=True).splitlines()[0],
                      "zorn_sha256": hashlib.sha256(ZORN.read_bytes()).hexdigest(),
                      "warmup_steps": WARMUP, "measured_steps": SAMPLES,
                      "reproduce": "python3 examples/sandbox/tests/raster/bench.py --report examples/sandbox/tests/raster/bench-report.json",
                      "workload": "40x25 visible front-facing triangles, with 1 or 10 successively nearer layers; Gouraud lighting; clear each step",
                      "measurement": "host monotonic step timestamps; includes clear and triangle rendering; p95 is nearest rank",
                      "acceptance": "all 320x180/1000 steps including warmup must complete without traps and at most 16 ms",
                      "results": rows}
            if args.report:
                args.report.write_text(json.dumps(report, indent=2) + "\n")
        finally:
            command(env, "stop", started["id"])


if __name__ == "__main__":
    main()
