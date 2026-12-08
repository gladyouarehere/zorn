"""Build and measure the Go benchmark executable."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
SOURCES = ("runner.go", "kernels.go", "nbody.go", "storage.go", "towers.go", "list.go", "word_count.go", "http.go", "bounce.go")
FLAGS = ["-trimpath", "-buildvcs=false"]
RSS_MARKER = "__ZORN_PEAK_RSS_KIB__="


def build(out):
    binary = out / "go-bench"
    # Ignore per-user Go configuration, including flags that could disable checks.
    env = {**os.environ, "GOENV": "off", "GOFLAGS": "", "GOEXPERIMENT": "",
           "GOTOOLCHAIN": "local", "CGO_ENABLED": "0"}
    version = subprocess.check_output(["go", "version"], env=env, text=True).strip()
    goarch = subprocess.check_output(["go", "env", "GOARCH"], env=env, text=True).strip()
    start = time.perf_counter_ns()
    subprocess.run(["go", "build", *FLAGS, "-o", binary, *(HERE / name for name in SOURCES)],
                   env=env, check=True)
    return binary, {
        "version": version,
        "goarch": goarch,
        "build_flags": FLAGS,
        "build_ns": time.perf_counter_ns() - start,
        "binary_bytes": binary.stat().st_size,
    }


def sample(command, launcher, on_ready=None):
    """Measure until the first JSON line and retain RSS and GC traces for the whole child."""
    env = {**os.environ, "GODEBUG": "gctrace=1"}
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as stderr:
        start = time.perf_counter_ns()
        with subprocess.Popen([launcher, *command], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=stderr, text=True, env=env) as process:
            startup = process.stdout.readline()
            startup_ns = time.perf_counter_ns() - start
            first = process.stdout.readline()
            cold_ns = time.perf_counter_ns() - start
            try:
                result = json.loads(first) if first else {}
                if first and on_ready is not None:
                    result.update(on_ready(result))
            finally:
                process.stdin.close()
            rest = process.stdout.read()
            process.wait()
            stderr.seek(0)
            log = stderr.read().splitlines()
        if process.returncode:
            raise RuntimeError(f"Go benchmark failed (exit {process.returncode}):\n" + "\n".join(log))
    if not startup or not json.loads(startup).get("started") or not first or not rest:
        raise RuntimeError("Go benchmark did not report startup and both results")
    if not log or not log[-1].startswith(RSS_MARKER):
        raise RuntimeError("Go benchmark did not report both results and peak RSS")
    result.update(json.loads(rest))
    result["cold_startup_ns"] = startup_ns
    result["cold_process_ns"] = cold_ns
    result["peak_rss_kib"] = int(log.pop()[len(RSS_MARKER):])
    result["gc_log"] = [line for line in log if line.startswith("gc ")]
    return result
