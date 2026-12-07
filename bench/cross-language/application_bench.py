#!/usr/bin/env python3
"""Compare the shipped word-count and loopback HTTP workloads with Go."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import go_bench
import run as common

LANGUAGES = ["agentlang", "Go"]
# Preserve the original small-text fixture for this cross-language comparison.
TEXT = "alpha café β delta café\n" * 256
REQUEST = b"GET / HTTP/1.1\r\nHost: perf\r\n\r\n"
RESPONSE = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n"
REQUESTS = 8


def word_fixture(text):
    return "".join(f"{word}\t{count}\n" for word, count in sorted(Counter(text.split()).items())).encode()


def agentlang_word_count(command, data, expected, warmup, samples, env):
    times = []
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        actual = subprocess.run(command, input=data, capture_output=True, check=True, timeout=60, env=env)
        elapsed = time.perf_counter_ns() - start
        if actual.stdout != expected or actual.stderr:
            raise ValueError(f"agentlang word-count byte oracle mismatch: {actual.stdout!r} {actual.stderr!r}")
        if i >= warmup:
            times.append(elapsed)
    return {"cold_process_ns": times[0], "ns_per_step": times}


def http_traffic(port, warmup, samples):
    if not 0 < port <= 65535:
        raise ValueError(f"invalid loopback port: {port}")

    def client(barrier):
        barrier.wait(timeout=10)
        times = []
        for _ in range(REQUESTS):
            start = time.perf_counter_ns()
            with socket.create_connection(("127.0.0.1", port), timeout=10) as conn:
                conn.sendall(REQUEST)
                with conn.makefile("rb") as stream:
                    response = stream.read(len(RESPONSE) + 1)
            elapsed = time.perf_counter_ns() - start
            if response != RESPONSE:
                raise ValueError(f"HTTP byte oracle mismatch: {response!r}")
            times.append(elapsed)
        return times

    times, batch_times = [], []
    with ThreadPoolExecutor(max_workers=2) as pool:
        for i in range(warmup + samples):
            barrier = threading.Barrier(2)
            start = time.perf_counter_ns()
            jobs = [pool.submit(client, barrier) for _ in range(2)]
            batch = [ns for job in jobs for ns in job.result()]
            elapsed = time.perf_counter_ns() - start
            if i >= warmup:
                times.extend(batch)
                batch_times.append(elapsed)
    return {"ns_per_step": times, "batch_ns": batch_times}


def agentlang_http(bundle, warmup, samples, env):
    manifest = json.loads((bundle / "manifest.json").read_text())
    command = [env["AGENTLANG_HOST"], bundle / manifest["binary"], "--grant", "poll,tcp"]
    start = time.perf_counter_ns()
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=env) as process:
        try:
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("agentlang HTTP server exited before readiness")
            socket_path = json.loads(line)["socket"]

            def rpc(method):
                request = {"v": 1, "id": "benchmark", "method": method, "params": {}}
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
                    conn.settimeout(10)
                    conn.connect(socket_path)
                    conn.sendall(json.dumps(request).encode() + b"\n")
                    with conn.makefile("rb") as stream:
                        reply = json.loads(stream.readline())
                if not reply["ok"]:
                    raise RuntimeError(f"agentlang HTTP {method}: {reply}")
                return reply["result"]

            try:
                initial = rpc("state")["value"]
                cold_ns = time.perf_counter_ns() - start
                if initial["requests"] != 0:
                    raise ValueError(f"unexpected initial server counters: {initial}")
                result = http_traffic(initial["port"], warmup, samples)
                state = rpc("state")["value"]
                count = (warmup + samples) * 2 * REQUESTS
                if (state["requests"], state["accepted"], state["completed"], state["active"]) != (count, count, count, 0):
                    raise ValueError(f"HTTP server did not account for all requests: {state}")
                result["cold_process_ns"] = cold_ns
            finally:
                rpc("shutdown")
            if process.wait(timeout=10):
                raise RuntimeError(f"agentlang HTTP server exited with status {process.returncode}")
            return result
        finally:
            if process.poll() is None:
                process.kill()


def compare(out, cli, cpu, rounds, warmup, samples):
    host_dir = out / "runtime"
    common.output("make", "-C", ROOT / "runtime", f"BUILD={host_dir}", "CC=gcc", "all")
    env = {**os.environ, "AGENTLANG_HOST": str(host_dir / "agentlang-host"),
           "AGENTLANG_RUNTIME_DIR": str(out / "rt"), "CC": "gcc"}
    word_bundle, http_bundle = out / "word.albundle", out / "http.albundle"
    common.output(cli, "--json", "build", ROOT / "examples/word-count/word-count.alproj", "-o", word_bundle, env=env)
    common.output(cli, "--json", "build", ROOT / "examples/http-server.alproj", "-o", http_bundle, env=env)
    go, build = go_bench.build(out)
    launcher = out / "storage_rss"
    common.output("gcc", *common.steady.HOST_FLAGS, HERE / "storage_rss.c", "-o", launcher)
    data, expected = TEXT.encode(), word_fixture(TEXT)
    fixture, oracle = out / "words.txt", out / "counts.txt"
    fixture.write_bytes(data)
    oracle.write_bytes(expected)

    def word_count(language):
        if language == "Go":
            result = go_bench.sample([go, "word-count", fixture, oracle, str(warmup), str(samples)], launcher)
            if (result.get("result"), result.get("result_final")) != (len(expected), len(expected)):
                raise ValueError(f"Go word-count oracle mismatch: {result}")
            return result
        return agentlang_word_count([cli, "run", word_bundle, "--"], data, expected, warmup, samples, env)

    def http(language):
        if language == "Go":
            return go_bench.sample([go, "http"], launcher, lambda ready: http_traffic(ready["port"], warmup, samples))
        return agentlang_http(http_bundle, warmup, samples, env)

    conditions = common.conditions(cpu)
    orders = [common.rotation(LANGUAGES, i) for i in range(rounds)]
    workloads = {}
    for name, run in (("word_count", word_count), ("http", http)):
        runs = {language: [] for language in LANGUAGES}
        for order in orders:
            for language in order:
                runs[language].append(run(language))
        workloads[name] = {
            language: {
                "latency_ns": common.stats([ns for sample in batch for ns in sample["ns_per_step"]]),
                "cold_process_ns": common.stats([sample["cold_process_ns"] for sample in batch]),
                "runs": batch,
            }
            for language, batch in runs.items()
        }
        for metric in ("cold_startup_ns", "peak_rss_kib"):
            workloads[name]["Go"][metric] = common.stats([run[metric] for run in runs["Go"]])
    if conditions != common.conditions(cpu):
        raise RuntimeError("machine settings changed during the timed runs")
    return {
        "project_revision": common.output("git", "-C", ROOT, "rev-parse", "HEAD"),
        "sha256": {name: hashlib.sha256((HERE / name).read_bytes()).hexdigest()
                   for name in (*go_bench.SOURCES, "go_bench.py", "storage_rss.c", "application_bench.py")},
        "cpu": cpu, "conditions": conditions, "rounds": rounds, "order": orders,
        "warmup": warmup, "samples": samples, "http_clients": 2, "http_requests_per_client": REQUESTS,
        "oracle_sha256": {name: hashlib.sha256(blob).hexdigest()
                          for name, blob in (("word_count_input", data), ("word_count_output", expected),
                                             ("http_request", REQUEST), ("http_response", RESPONSE))},
        "go": build, "workloads": workloads,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--warmup", type=int, default=4)
    parser.add_argument("--samples", type=int, default=20)
    args = parser.parse_args()
    if args.rounds < 2 or args.rounds % 2:
        parser.error("--rounds must be a positive multiple of 2 for balanced ordering")
    if args.warmup < 0 or args.samples < 1:
        parser.error("--warmup must be nonnegative and --samples must be positive")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-app-") as tmp:
        report = compare(Path(tmp), args.agentlang.resolve(), args.cpu, args.rounds, args.warmup, args.samples)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
