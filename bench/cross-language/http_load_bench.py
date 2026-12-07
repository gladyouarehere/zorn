#!/usr/bin/env python3
"""Sustained, oracle-checked HTTP/1.1 loopback load across language runtimes."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import platform
import re
import select
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / "http_load"
LEVELS = (1, 8, 32, 64)
SIZES = (3, 65536)
MODES = ("close", "keep-alive")
IMPLEMENTATIONS = ("agentlang", "C++", "Rust", "Go", "Java JDK", "Java Netty", "Node.js", "Python")


def run(*command, env=None):
    p = subprocess.run([str(s) for s in command], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       text=True, env=env)
    if p.returncode:
        raise RuntimeError(f"command failed: {command}\n{p.stdout}\n{p.stderr}")
    return p.stdout.strip()


def build(out, cli):
    env = {**os.environ, "CC": "gcc"}
    host_dir = out / "runtime"
    run("make", "-C", ROOT / "runtime", f"BUILD={host_dir}", "CC=gcc", "all")
    bundles = {}
    for size in SIZES:
        project = ROOT / "examples/http-server.alproj"
        if size == 65536:
            # Keep the shipped example intact. Only its response function changes
            # in this separately identified benchmark-only project.
            project_dir = out / "large"
            project_dir.mkdir()
            source = (ROOT / "examples/http-server.al").read_text()
            replacement = ('fn ok_response() -> Bytes {\n'
                           '    let mut data = string_to_bytes(in string_from('
                           '"HTTP/1.1 200 OK\\r\\nContent-Length: 65536\\r\\nConnection: close\\r\\n\\r\\n"));\n'
                           '    for _i in 0..65536usize { bytes_push(inout data, 120); }\n'
                           '    return move data;\n}')
            source, changed = re.subn(r'fn ok_response\(\) -> Bytes \{.*?\n\}', lambda _: replacement,
                                      source, count=1, flags=re.DOTALL)
            if changed != 1:
                raise RuntimeError("could not derive large-body response from shipped example")
            (project_dir / "server.al").write_text(source)
            project = project_dir / "server.alproj"
            project.write_text(json.dumps({"format": "agentlang.project/v2", "sources": ["server.al"],
                                           "libraries": [os.path.relpath(ROOT / "stdlib/http/http.alproj", project_dir)]}))
        bundle = out / f"http-{size}.albundle"
        run(cli, "--json", "build", project, "-o", bundle, env=env)
        manifest = json.loads((bundle / "manifest.json").read_text())
        bundles[size] = {"binary": bundle / manifest["binary"], "ir_hash": manifest["ir_hash"]}
    cpp, rust, go = out / "http-cpp", out / "http-rust", out / "http-go"
    run("g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-pthread",
        SRC / "server.cpp", "-o", cpp)
    run("rustc", "--edition=2024", "-C", "opt-level=2", "-D", "warnings", SRC / "server.rs", "-o", rust)
    run("go", "build", "-trimpath", "-buildvcs=false", "-o", go, SRC / "server.go",
        env={**env, "GOENV": "off", "GOFLAGS": "", "GOTOOLCHAIN": "local"})
    classes = out / "classes"
    classes.mkdir()
    run("javac", "-cp", "/opt/netty-all.jar", "-d", classes, SRC / "JdkServer.java", SRC / "NettyServer.java")
    commands = {"C++": [cpp], "Rust": [rust], "Go": [go],
                "Java JDK": ["java", "-Dsun.net.httpserver.maxReqHeaderSize=8192", "-cp", classes, "JdkServer"],
                "Java Netty": ["java", "-cp", f"{classes}:/opt/netty-all.jar", "NettyServer"],
                "Node.js": ["node", SRC / "server.js"], "Python": [sys.executable, "-IB", SRC / "server.py"]}
    return host_dir / "agentlang-host", bundles, commands


def rpc(path, method):
    request = {"v": 1, "id": "http-load", "method": method, "params": {}}
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(20)
        conn.connect(path)
        conn.sendall(json.dumps(request).encode() + b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline())
    if not reply["ok"]:
        raise RuntimeError(f"agentlang {method}: {reply}")
    return reply["result"]


class Server:
    def __init__(self, name, size, workers, host, bundle, commands, out):
        self.name = name
        self.agent = name == "agentlang"
        self.stderr = tempfile.TemporaryFile(mode="w+t", encoding="utf-8")
        env = os.environ.copy()
        if self.agent:
            env["AGENTLANG_RUNTIME_DIR"] = str(out / "rt")
            command = [host, bundle["binary"], "--grant", "poll,tcp"]
        else:
            command = [*commands[name], str(size), str(workers)]
        self.process = subprocess.Popen([str(x) for x in command], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.stderr, text=True, env=env, start_new_session=True)
        self.path = None
        try:
            line = self.read_line()
            if self.agent:
                self.path = json.loads(line)["socket"]
                initial = self.state()
                self.port = initial["port"]
                if initial["requests"] != 0:
                    raise ValueError(f"unexpected initial state: {initial}")
            else:
                prefix, port = line.split()
                if prefix != "PORT":
                    raise ValueError(f"unexpected server readiness: {line!r}")
                self.port = int(port)
            if not 0 < self.port <= 65535:
                raise ValueError(f"invalid server port: {self.port}")
        except BaseException:
            self.kill()
            raise

    def read_line(self):
        readable, _, _ = select.select([self.process.stdout], [], [], 30)
        if not readable:
            raise TimeoutError(f"{self.name}: timed out waiting for server control response")
        line = self.process.stdout.readline()
        if not line:
            self.stderr.seek(0)
            raise RuntimeError(f"{self.name}: server exited: {self.stderr.read()}")
        return line.strip()

    def state(self):
        if self.agent:
            # Wait for the close that follows the last completed write.
            deadline = time.monotonic() + 20
            while True:
                state = rpc(self.path, "state")["value"]
                if state["active"] == 0 and state["accepted"] == state["completed"]:
                    return state
                if time.monotonic() >= deadline:
                    raise TimeoutError(f"agentlang peers did not drain: {state}")
                time.sleep(0.01)
        self.process.stdin.write("stats\n")
        self.process.stdin.flush()
        prefix, value = self.read_line().split()
        if prefix != "COUNT":
            raise ValueError(f"{self.name}: invalid counter reply")
        return {"requests": int(value)}

    def stop(self):
        if self.agent:
            rpc(self.path, "shutdown")
        else:
            self.process.stdin.write("stop\n")
            self.process.stdin.flush()
        status = self.process.wait(timeout=20)
        if status:
            self.stderr.seek(0)
            raise RuntimeError(f"{self.name} exited {status}: {self.stderr.read()}")
        self.process.stdin.close()
        self.process.stdout.close()
        self.stderr.close()

    def kill(self):
        if self.process.poll() is None:
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.process.wait()
        self.process.stdin.close()
        self.process.stdout.close()
        self.stderr.close()


def body_for(size):
    return b"ok\n" if size == 3 else b"x" * size


def phase(port, clients, requests, mode, body, measure=None):
    """One closed-loop request at a time per client; no pipelining or retries."""
    barrier = threading.Barrier(clients + 1)
    def client(index):
        count = requests // clients + (index < requests % clients)
        conn = None
        first_socket = None
        samples = []
        try:
            barrier.wait(timeout=60)
            for _ in range(count):
                start = time.perf_counter_ns()
                if conn is None:
                    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
                conn.request("GET", "/", headers={"Host": "bench", "Connection": mode})
                response = conn.getresponse()
                payload = response.read()
                finished = time.perf_counter_ns()
                headers = response.getheaders()
                lengths = [value for name, value in headers if name.lower() == "content-length"]
                if response.status != 200 or response.version != 11 or lengths != [str(len(body))]:
                    raise ValueError(f"bad HTTP response: {response.status}, {response.version}, {headers!r}")
                if payload != body:
                    raise ValueError("HTTP response body differs from byte oracle")
                if mode == "keep-alive":
                    if response.will_close or conn.sock is None:
                        raise ValueError("server closed a keep-alive connection")
                    if first_socket is None:
                        first_socket = conn.sock
                    elif conn.sock is not first_socket:
                        raise ValueError("HTTP client silently reconnected")
                elif not response.will_close:
                    raise ValueError("server did not honor Connection: close")
                samples.append(finished - start)
                if mode == "close":
                    conn.close()
                    conn = None
            return samples
        finally:
            if conn is not None:
                conn.close()
    with ThreadPoolExecutor(max_workers=clients) as pool:
        futures = [pool.submit(client, i) for i in range(clients)]
        if measure:
            measure.start()
        try:
            start = time.perf_counter_ns()
            barrier.wait(timeout=60)
            samples = [v for future in futures for v in future.result()]
            elapsed = time.perf_counter_ns() - start
            telemetry = measure.stop(elapsed) if measure else None
        finally:
            if measure:
                measure.cancel()
    if len(samples) != requests:
        raise ValueError(f"wrong number of HTTP responses: {len(samples)} != {requests}")
    return samples, elapsed, telemetry


def descendants(pid):
    result = []
    pending = [pid]
    while pending:
        current = pending.pop()
        result.append(current)
        try:
            children = Path(f"/proc/{current}/task/{current}/children").read_text().split()
            pending.extend(map(int, children))
        except FileNotFoundError:
            pass
    return result


def process_usage(pid):
    ticks, rss, high_water = 0, 0, 0
    processes = 0
    for current in descendants(pid):
        try:
            stat = Path(f"/proc/{current}/stat").read_text()
            fields = stat[stat.rfind(")") + 2:].split()
            ticks += int(fields[11]) + int(fields[12])
            processes += 1
            for line in Path(f"/proc/{current}/status").read_text().splitlines():
                if line.startswith("VmRSS:"):
                    rss += int(line.split()[1])
                elif line.startswith("VmHWM:"):
                    high_water += int(line.split()[1])
        except FileNotFoundError:
            pass
    return ticks, rss, high_water, processes


class Monitor:
    def __init__(self, pid):
        self.pid = pid
        self.peak = 0
        self.done = threading.Event()
        self.thread = threading.Thread(target=self.sample)

    def sample(self):
        while not self.done.is_set():
            _, rss, _, _ = process_usage(self.pid)
            self.peak = max(self.peak, rss)
            self.done.wait(0.01)

    def start(self):
        self.before, rss, _, _ = process_usage(self.pid)
        self.peak = rss
        self.thread.start()

    def stop(self, elapsed):
        after, rss, high_water, processes = process_usage(self.pid)
        self.peak = max(self.peak, rss)
        self.done.set()
        self.thread.join()
        if self.peak <= 0 or high_water <= 0 or after < self.before:
            raise RuntimeError("server process telemetry unavailable")
        cpu_seconds = (after - self.before) / os.sysconf("SC_CLK_TCK")
        return {"server_cpu_percent_one_core": 100 * cpu_seconds / (elapsed / 1e9),
                "peak_rss_kib": high_water,
                "peak_rss_scope": "process_lifetime" if processes == 1 else "sum_of_process_lifetime_peaks",
                "peak_rss_kib_sampled": self.peak, "rss_sampling_ms": 10}

    def cancel(self):
        self.done.set()
        if self.thread.is_alive():
            self.thread.join()


def percentiles(values):
    if not values:
        raise ValueError("empty latency sample")
    ordered = sorted(values)
    return {f"p{key}": ordered[math.ceil(quantile * len(ordered)) - 1]
            for key, quantile in (("50", 0.5), ("95", 0.95), ("99", 0.99), ("99_9", 0.999))}


def rejection(port, payload):
    with socket.create_connection(("127.0.0.1", port), timeout=15) as conn:
        conn.settimeout(15)
        try:
            conn.sendall(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass
        data = bytearray()
        while b"\r\n\r\n" not in data:
            try:
                chunk = conn.recv(4096)
            except ConnectionResetError:
                break
            if not chunk:
                break
            data.extend(chunk)
            if len(data) > 65536:
                raise ValueError("invalid rejection response")
    if not data:
        return "closed"
    match = re.match(rb"HTTP/1\.[01] ([0-9]{3}) ", data)
    if not match or not 400 <= int(match.group(1)) < 500:
        raise ValueError(f"server did not reject invalid request: {bytes(data[:200])!r}")
    return int(match.group(1))


def verify_rejections(server):
    before = server.state()["requests"]
    malformed = rejection(server.port, b"THIS IS NOT HTTP\r\n\r\n")
    oversized = rejection(server.port, b"GET / HTTP/1.1\r\nHost: bench\r\nX-Large: " + b"x" * 70000 + b"\r\n\r\n")
    after = server.state()["requests"]
    if before != after:
        raise ValueError(f"{server.name} counted invalid requests: {before} -> {after}")
    return {"malformed": malformed, "oversized": oversized}


def machine_conditions(cpu):
    info = Path("/proc/cpuinfo").read_text().splitlines()
    model = next((line.split(":", 1)[1].strip() for line in info if line.startswith("model name")), None)
    governor = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor")
    return {"cpu_model": model, "cpu_affinity": sorted(os.sched_getaffinity(0)),
            "governor": governor.read_text().strip() if governor.is_file() else None}


def compare(out, cli, cpu, sizes, levels, modes, samples, warmup, selected):
    host, bundles, commands = build(out, cli)
    report = {"schema": "agentlang.http-load/v1", "cpu": cpu, "platform": platform.platform(),
              "started_utc": datetime.now(timezone.utc).isoformat(), "conditions": machine_conditions(cpu),
              "revision": run("git", "-C", ROOT, "rev-parse", "HEAD"),
              "source_sha256": {str(path.relative_to(ROOT)): hashlib.sha256(path.read_bytes()).hexdigest()
                                for path in [Path(__file__), ROOT / "examples/http-server.alproj",
                                             ROOT / "examples/http-server.al", ROOT / "bench/docker/Dockerfile",
                                             *sorted(SRC.iterdir())]
                                if path.is_file()},
              "agentlang_ir_hashes": {str(size): bundles[size]["ir_hash"] for size in sizes},
              "body_oracle_sha256": {str(size): hashlib.sha256(body_for(size)).hexdigest() for size in sizes},
              "toolchains": {name: run(*command) for name, command in {
                  "gcc": ["gcc", "--version"], "rust": ["rustc", "--version"],
                  "go": ["go", "version"], "node": ["node", "--version"],
                  "python": ["python3", "--version"], "java": ["java", "--version"]}.items()},
              "netty": "4.1.68.Final", "warmup_requests_per_tier": warmup,
              "timed_requests_per_tier": samples, "qualifying_request_count": samples >= 10000,
              "levels": levels, "sizes": sizes, "connection_modes": modes, "runs": {}}
    for name in selected:
        report["runs"][name] = {}
        for workers in ((1,) if name == "agentlang" else (1, 4)):
            key = "single" if workers == 1 else "multi"
            report["runs"][name][key] = {}
            for size in sizes:
                server = Server(name, size, workers, host, bundles[size], commands, out)
                try:
                    entry = {"rejections": verify_rejections(server), "tiers": {}}
                    report["runs"][name][key][str(size)] = entry
                    for mode in modes:
                        if name == "agentlang" and mode == "keep-alive":
                            entry["tiers"][mode] = {"unsupported": "shipped example closes after one request"}
                            continue
                        entry["tiers"][mode] = {}
                        for level in levels:
                            print(f"{name} {key} {size} B {mode} clients={level}", file=sys.stderr, flush=True)
                            before = server.state()["requests"]
                            phase(server.port, level, warmup, mode, body_for(size))
                            after_warmup = server.state()["requests"]
                            if after_warmup - before != warmup:
                                raise ValueError(f"{name}: warmup counter mismatch: {before} -> {after_warmup}")
                            samples_ns, elapsed, telemetry = phase(server.port, level, samples, mode, body_for(size),
                                                                   Monitor(server.process.pid))
                            after = server.state()["requests"]
                            if after - after_warmup != samples:
                                raise ValueError(f"{name}: request counter mismatch: {after_warmup} -> {after}")
                            entry["tiers"][mode][str(level)] = {
                                "requests": samples, "warmup_requests": warmup,
                                "verified_response_body_bytes": samples * size,
                                "server_counter_before": after_warmup, "server_counter_after": after,
                                "elapsed_ns": elapsed, "requests_per_second": samples * 1e9 / elapsed,
                                "latency_ns": percentiles(samples_ns), **telemetry}
                    server.stop()
                except BaseException:
                    server.kill()
                    raise
    report["finished_utc"] = datetime.now(timezone.utc).isoformat()
    report["conditions_after"] = machine_conditions(cpu)
    if report["conditions"] != report["conditions_after"]:
        raise RuntimeError("machine conditions changed during the benchmark")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path, default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--samples", type=int, default=10000)
    parser.add_argument("--warmup", type=int, default=256)
    parser.add_argument("--levels", nargs="+", type=int, choices=LEVELS, default=list(LEVELS))
    parser.add_argument("--sizes", nargs="+", type=int, choices=SIZES, default=list(SIZES))
    parser.add_argument("--modes", nargs="+", choices=MODES, default=list(MODES))
    parser.add_argument("--implementations", nargs="+", choices=IMPLEMENTATIONS, default=list(IMPLEMENTATIONS))
    args = parser.parse_args()
    if args.samples < 1 or args.warmup < 1:
        parser.error("samples and warmup must be positive")
    if any(len(items) != len(set(items)) for items in (args.levels, args.sizes, args.modes, args.implementations)):
        parser.error("tiers and implementations must not contain duplicates")
    if args.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {args.cpu} is outside the available affinity mask")
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="al-hl-") as temp:
        report = compare(Path(temp), args.agentlang.resolve(), args.cpu, args.sizes, args.levels,
                         args.modes, args.samples, args.warmup, args.implementations)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
