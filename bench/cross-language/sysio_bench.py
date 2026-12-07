#!/usr/bin/env python3
"""Process spawn, pipe streaming, poll fan-in and Unix RPC across language runtimes."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import select
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / "sysio"
MIB = 1 << 20
PERIOD = 251
PATTERN = bytes((i * 167 + 13) % PERIOD for i in range(PERIOD))
IMPLEMENTATIONS = ("agentlang", "C", "Rust", "Go", "Java", "Python")
WORKLOADS = ("spawn", "pipe-read", "pipe-write", "fanin", "rpc")
# Cell resource table: 256 slots per cell, one held by the listener (DESIGN.md §10.6.10).
AGENTLANG_MAX_STREAMS = 255
U8_TYPE_HASH = "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe"
# Language runtimes may open these once (Go's netpoller, the JVM's selector wakeup).
RUNTIME_FD_KINDS = ("anon_inode:[eventpoll]", "anon_inode:[eventfd]")
TIMEOUT = 600


def run(*command, env=None, cwd=None):
    p = subprocess.run([str(s) for s in command], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       text=True, env=env, cwd=cwd)
    if p.returncode:
        raise RuntimeError(f"command failed: {command}\n{p.stdout}\n{p.stderr}")
    return p.stdout.strip()


def checksum_oracle(size):
    """count, s1, s2 of the first `size` pattern bytes (s1 += byte; s2 += s1)."""
    block_s1 = sum(PATTERN)
    block_s2 = 0
    running = 0
    for byte in PATTERN:
        running += byte
        block_s2 += running
    blocks, rest = divmod(size, PERIOD)
    s1 = blocks * block_s1
    s2 = blocks * block_s2 + PERIOD * block_s1 * blocks * (blocks - 1) // 2
    for byte in PATTERN[:rest]:
        s1 += byte
        s2 += s1
    return {"bytes": size, "s1": s1, "s2": s2}


def exit_sum_oracle(count):
    return sum(i % PERIOD for i in range(count))


def percentiles(values):
    if not values:
        raise ValueError("empty sample")
    ordered = sorted(values)
    return {f"p{key}": ordered[math.ceil(q * len(ordered)) - 1]
            for key, q in (("50", 0.5), ("95", 0.95), ("99", 0.99), ("99_9", 0.999))}


def build(out, cli, selected):
    tools = {}
    run("make", "-C", ROOT / "runtime", f"BUILD={out / 'runtime'}", "CC=gcc", "all")
    tools["host"] = out / "runtime/agentlang-host"
    tools["broker"] = out / "runtime/tools/agentlang_process"
    flags = ["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
    for name in ("child", "driver"):
        run("gcc", *flags, SRC / f"{name}.c", "-o", out / name)
        tools[name] = out / name
    commands = {}
    if "agentlang" in selected:
        bundle = out / "sysio.albundle"
        run(cli, "--json", "build", SRC / "sysio.al", "-o", bundle, env={**os.environ, "CC": "gcc"})
        manifest = json.loads((bundle / "manifest.json").read_text())
        tools["bundle"] = bundle / manifest["binary"]
        tools["ir_hash"] = manifest["ir_hash"]
    if "C" in selected:
        run("gcc", *flags, SRC / "sysio.c", "-o", out / "sysio-c")
        commands["C"] = [out / "sysio-c"]
    if "Rust" in selected:
        run("rustc", "--edition=2024", "-C", "opt-level=3", "-D", "warnings", SRC / "sysio.rs", "-o", out / "sysio-rust")
        commands["Rust"] = [out / "sysio-rust"]
    if "Go" in selected:
        run("go", "build", "-trimpath", "-buildvcs=false", "-o", out / "sysio-go", SRC / "sysio.go",
            env={**os.environ, "GOENV": "off", "GOFLAGS": "", "GOTOOLCHAIN": "local", "CGO_ENABLED": "0"})
        commands["Go"] = [out / "sysio-go"]
    if "Java" in selected:
        classes = out / "classes"
        classes.mkdir()
        run("javac", "-Werror", "-d", classes, SRC / "SysIo.java")
        commands["Java"] = ["java", "-cp", classes, "SysIo"]
    if "Python" in selected:
        commands["Python"] = [sys.executable, "-IB", SRC / "sysio.py"]
    return tools, commands


# ---- process inspection -------------------------------------------------------

def fd_targets(pid):
    result = {}
    for entry in Path(f"/proc/{pid}/fd").iterdir():
        try:
            result[int(entry.name)] = os.readlink(entry)
        except FileNotFoundError:
            pass
    return result


def children(pid):
    found = []
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            found.extend(int(c) for c in (task / "children").read_text().split())
        except FileNotFoundError:
            pass
    return found


def descendants(pid):
    result, pending = [], children(pid)
    while pending:
        current = pending.pop()
        result.append(current)
        try:
            pending.extend(children(current))
        except FileNotFoundError:
            pass
    return result


def session_members(sid):
    members = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text()
        except (FileNotFoundError, ProcessLookupError):
            continue
        fields = stat[stat.rfind(")") + 2:].split()
        if int(fields[3]) == sid:
            members.append((int(entry.name), fields[0]))
    return members


def settle(check, what, seconds=10):
    """Polls until `check` returns None; asynchronous closes and reaping need a moment."""
    deadline = time.monotonic() + seconds
    while True:
        problem = check()
        if problem is None:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"{what}: {problem}")
        time.sleep(0.02)


class Watched:
    """A process whose descriptors and children must return to their baseline."""

    def __init__(self, pid, name):
        self.pid, self.name = pid, name
        self.baseline = fd_targets(pid)

    def leak(self):
        now = fd_targets(self.pid)
        extra = {fd: t for fd, t in now.items() if fd not in self.baseline or self.baseline[fd] != t}
        leaked = {fd: t for fd, t in extra.items() if t not in RUNTIME_FD_KINDS}
        if leaked:
            return f"{self.name} leaked descriptors {leaked}"
        kids = descendants(self.pid)
        if kids:
            states = {k: Path(f"/proc/{k}/stat").read_text().split(")")[-1].split()[0]
                      for k in kids if Path(f"/proc/{k}").exists()}
            return f"{self.name} still has child processes {states}"
        self.runtime_fds = sorted(extra.values())
        return None


# ---- implementations ------------------------------------------------------------

def rpc_call(path, method, params=None):
    request = {"v": 1, "id": "sysio", "method": method, "params": params or {}}
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(30)
        conn.connect(path)
        conn.sendall(json.dumps(request).encode() + b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline())
    if not reply["ok"]:
        raise RuntimeError(f"agentlang {method}: {reply}")
    return reply["result"]


class Implementation:
    def __init__(self, name, args, tools, commands, out):
        self.name = name
        self.stderr = tempfile.TemporaryFile(mode="w+t", encoding="utf-8")
        self.watched = []
        self.broker = None
        env = {k: v for k, v in os.environ.items() if k not in ("AGENTLANG_PROCESS_SOCKET",)}
        if name == "agentlang":
            rt = Path(tempfile.mkdtemp(prefix="rt-", dir=out))
            rt.chmod(0o700)
            env["AGENTLANG_RUNTIME_DIR"] = str(rt)
            if args[0] in ("spawn", "pipe-read", "pipe-write"):
                env["AGENTLANG_PROCESS_SOCKET"] = str(rt / "process.sock")
                self.broker = subprocess.Popen([str(tools["broker"])], stdin=subprocess.DEVNULL,
                                               stdout=self.stderr, stderr=self.stderr, env=env,
                                               start_new_session=True)
                settle(lambda: None if (rt / "process.sock").exists() or self.broker.poll() is not None
                       else "waiting", "process broker startup")
                if self.broker.poll() is not None:
                    raise RuntimeError(f"process broker exited: {self.read_stderr()}")
            command = [tools["host"], tools["bundle"], "--grant", "args,clock,poll,process,tcp"]
            if args[0] in ("spawn", "pipe-read", "pipe-write"):
                command.append("--paused")
            for arg in args:
                command += ["--arg", arg]
        else:
            command = [*commands[name], *args]
        self.process = subprocess.Popen([str(x) for x in command], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.stderr, text=True, env=env, start_new_session=True)
        try:
            line = self.read_line()
            if name == "agentlang":
                self.socket = json.loads(line)["socket"]
                self.ready = "READY"
                if args[0] == "fanin":
                    self.ready = f"READY {rpc_call(self.socket, 'state', {'path': 'port'})['value']}"
            else:
                self.ready = line
            if not self.ready.startswith("READY"):
                raise RuntimeError(f"{name}: unexpected readiness line {line!r}")
            self.watched.append(Watched(self.process.pid, name))
            if self.broker:
                self.watched.append(Watched(self.broker.pid, "process broker"))
        except BaseException:
            self.kill()
            raise

    def read_stderr(self):
        self.stderr.seek(0)
        return self.stderr.read()[-4000:]

    def read_line(self, timeout=60):
        readable, _, _ = select.select([self.process.stdout], [], [], timeout)
        if not readable:
            raise TimeoutError(f"{self.name}: no control response within {timeout} s: {self.read_stderr()}")
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError(f"{self.name}: exited: {self.read_stderr()}")
        return line.strip()

    def command(self, text):
        self.process.stdin.write(text + "\n")
        self.process.stdin.flush()

    def one_shot(self, rounds):
        """Runs every round and returns the reported round objects."""
        if self.name != "agentlang":
            self.command("go")
            return json.loads(self.read_line(TIMEOUT))["rounds"]
        rpc_call(self.socket, "resume")
        deadline = time.monotonic() + TIMEOUT
        while not rpc_call(self.socket, "state", {"path": "done"})["value"]:
            status = rpc_call(self.socket, "inspect", {"brief": True})
            if status["status"] == "parked":
                raise RuntimeError(f"agentlang parked: {status.get('last_fault')}")
            if time.monotonic() >= deadline:
                raise TimeoutError("agentlang rounds did not finish")
            time.sleep(0.01)
        value = rpc_call(self.socket, "state", {"path": "results", "limit": 64})["value"]
        self.retries = {k: rpc_call(self.socket, "state", {"path": k})["value"]
                        for k in ("busy_retries", "start_retries", "pipe_restarts")}
        return value[:rounds]

    def stats(self):
        if self.name == "agentlang":
            return {"connections": rpc_call(self.socket, "state", {"path": "accepted"})["value"],
                    "bytes": rpc_call(self.socket, "state", {"path": "echoed"})["value"]}
        self.command("stats")
        return json.loads(self.read_line())

    def check_clean(self):
        for watched in self.watched:
            settle(watched.leak, "resource check")
        return {w.name: w.runtime_fds for w in self.watched if w.runtime_fds}

    def stop(self):
        if self.name == "agentlang":
            rpc_call(self.socket, "shutdown")
        else:
            self.command("exit")
        status = self.process.wait(timeout=60)
        if status:
            raise RuntimeError(f"{self.name} exited {status}: {self.read_stderr()}")
        if self.broker:
            self.broker.send_signal(signal.SIGTERM)
            if self.broker.wait(timeout=30):
                raise RuntimeError(f"process broker exited {self.broker.returncode}: {self.read_stderr()}")
        for proc in (self.process, self.broker):
            if proc:
                settle(lambda: f"survivors {session_members(proc.pid)}" if session_members(proc.pid) else None,
                       f"{self.name} session after exit")
        self.close_pipes()

    def close_pipes(self):
        for stream in (self.process.stdin, self.process.stdout):
            try:
                stream.close()
            except OSError:
                pass
        self.stderr.close()

    def kill(self):
        for proc in (self.process if hasattr(self, "process") else None, self.broker):
            if proc and proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait()
        if hasattr(self, "process"):
            self.close_pipes()


# ---- workloads -----------------------------------------------------------------

def summarize_rounds(rounds, warmup, unit_of):
    timed = rounds[warmup:]
    elapsed = [r["elapsed_ns"] for r in timed]
    median = statistics.median(elapsed)
    return {"rounds": rounds, "warmup_rounds": warmup, "timed_elapsed_ns": elapsed,
            "median_elapsed_ns": median, "min_elapsed_ns": min(elapsed), "max_elapsed_ns": max(elapsed),
            **unit_of(median)}


def run_spawn(name, cfg, tools, commands, out):
    result = {}
    for inflight in cfg.spawn_inflight:
        rounds = cfg.warmup_rounds + cfg.rounds
        impl = Implementation(name, ["spawn", str(tools["child"]), str(cfg.spawn_count), str(inflight), str(rounds)],
                              tools, commands, out)
        try:
            reported = impl.one_shot(rounds)
            runtime_fds = impl.check_clean()
            impl.stop()
        except BaseException:
            impl.kill()
            raise
        expected = exit_sum_oracle(cfg.spawn_count)
        if len(reported) != rounds:
            raise ValueError(f"{name}: {len(reported)} spawn rounds, expected {rounds}")
        for r in reported:
            if r["count"] != cfg.spawn_count or r["exit_sum"] != expected:
                raise ValueError(f"{name}: spawn round {r} differs from count {cfg.spawn_count} sum {expected}")
        entry = summarize_rounds(reported, cfg.warmup_rounds,
                                 lambda m: {"spawns_per_second": cfg.spawn_count * 1e9 / m,
                                            "mean_spawn_wait_ns": m / cfg.spawn_count})
        entry.update(count=cfg.spawn_count, inflight=inflight, exit_sum_oracle=expected, runtime_fds=runtime_fds)
        if name == "agentlang":
            entry["broker_retries"] = impl.retries
        result[str(inflight)] = entry
        print(f"{name} spawn inflight={inflight}: {entry['spawns_per_second']:.0f}/s", file=sys.stderr, flush=True)
    return result


def run_pipe(name, cfg, tools, commands, out, direction):
    result = {}
    for mib in cfg.pipe_mib:
        size = mib * MIB
        rounds = cfg.warmup_rounds + cfg.rounds
        impl = Implementation(name, [direction, str(tools["child"]), str(size), str(rounds)], tools, commands, out)
        try:
            reported = impl.one_shot(rounds)
            runtime_fds = impl.check_clean()
            impl.stop()
        except BaseException:
            impl.kill()
            raise
        oracle = checksum_oracle(size)
        if len(reported) != rounds:
            raise ValueError(f"{name}: {len(reported)} pipe rounds, expected {rounds}")
        for r in reported:
            if {k: r[k] for k in oracle} != oracle:
                raise ValueError(f"{name}: {direction} round {r} differs from oracle {oracle}")
        entry = summarize_rounds(reported, cfg.warmup_rounds, lambda m: {"mib_per_second": mib * 1e9 / m})
        entry.update(bytes=size, checksum_oracle=oracle, runtime_fds=runtime_fds)
        if name == "agentlang":
            entry["broker_retries"] = impl.retries
        result[str(mib)] = entry
        print(f"{name} {direction} {mib} MiB: {entry['mib_per_second']:.0f} MiB/s", file=sys.stderr, flush=True)
    return result


def driver(tools, *args):
    p = subprocess.run([str(tools["driver"]), *map(str, args)], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       text=True, timeout=TIMEOUT)
    if p.returncode:
        raise RuntimeError(f"driver {args}: {p.stderr.strip()}")
    return json.loads(p.stdout)


def run_fanin(name, cfg, tools, commands, out):
    result = {}
    impl = Implementation(name, ["fanin"], tools, commands, out)
    try:
        port = int(impl.ready.split()[1])
        for conns in cfg.fanin_conns:
            if name == "agentlang" and conns > AGENTLANG_MAX_STREAMS:
                result[str(conns)] = {"unsupported": f"a cell has 256 resource slots and the listener holds one, "
                                                     f"so at most {AGENTLANG_MAX_STREAMS} streams (DESIGN.md §10.6.10)"}
                continue
            warmup = max(cfg.fanin_warmup, conns)
            before = impl.stats()
            measured = driver(tools, "fanin", port, conns, warmup, cfg.fanin_messages, cfg.fanin_size)
            expected = {"connections": before["connections"] + conns,
                        "bytes": before["bytes"] + (warmup + cfg.fanin_messages) * cfg.fanin_size}
            settle(lambda: None if impl.stats() == expected else f"{impl.stats()} != {expected}",
                   f"{name} fan-in counters")
            runtime_fds = impl.check_clean()
            if measured["messages"] != cfg.fanin_messages or \
                    measured["payload_bytes"] != cfg.fanin_messages * cfg.fanin_size:
                raise ValueError(f"{name}: driver counted {measured}")
            result[str(conns)] = {**measured, "warmup_messages": warmup, "message_bytes": cfg.fanin_size,
                                  "server_counters_before": before, "server_counters_after": expected,
                                  "runtime_fds": runtime_fds}
            print(f"{name} fanin conns={conns}: {measured['per_second']:.0f} msg/s", file=sys.stderr, flush=True)
        impl.stop()
    except BaseException:
        impl.kill()
        raise
    return result


def run_rpc(name, cfg, tools, commands, out):
    result = {}
    path = out / f"rpc-{name.lower()}.sock"
    args = ["rpc"] if name == "agentlang" else ["rpc", str(path)]
    impl = Implementation(name, args, tools, commands, out)
    try:
        if name == "agentlang":
            path = Path(impl.socket)
        for method in ("ping", "state"):
            result[method] = {}
            for clients in cfg.rpc_clients:
                warmup = max(cfg.rpc_warmup, clients)
                before = None if name == "agentlang" else impl.stats()["requests"]
                measured = driver(tools, "rpc", path, method, clients, warmup, cfg.rpc_requests)
                if measured["requests"] != cfg.rpc_requests:
                    raise ValueError(f"{name}: driver counted {measured}")
                entry = {**measured, "warmup_requests": warmup}
                if before is not None:
                    after = impl.stats()["requests"]
                    if after - before != warmup + cfg.rpc_requests:
                        raise ValueError(f"{name}: server counted {after - before} requests")
                    entry["server_requests"] = after - before
                entry["runtime_fds"] = impl.check_clean()
                result[method][str(clients)] = entry
                print(f"{name} rpc {method} clients={clients}: {measured['per_second']:.0f} req/s "
                      f"p99 {measured['latency_ns']['p99'] / 1000:.0f} us", file=sys.stderr, flush=True)
        impl.stop()
    except BaseException:
        impl.kill()
        raise
    if name != "agentlang" and path.exists():
        raise RuntimeError(f"{name} left its socket {path}")
    return result


def check_rpc_shapes(tools, commands, out, selected):
    """Every server answers both methods with the agentlang host's result fields."""
    shapes = {}
    for name in selected:
        path = out / f"shape-{name.lower()}.sock"
        impl = Implementation(name, ["rpc"] if name == "agentlang" else ["rpc", str(path)], tools, commands, out)
        try:
            if name == "agentlang":
                path = impl.socket
            ping = rpc_call(str(path), "ping")
            state = rpc_call(str(path), "state", {"path": "mode"})
            impl.stop()
        except BaseException:
            impl.kill()
            raise
        if set(ping) != {"pid", "cell_name", "status", "step_running_ms", "queued"} or \
                ping["cell_name"] != "sysio" or ping["status"] != "running":
            raise ValueError(f"{name}: ping result {ping}")
        if state != {"type": "u8", "type_hash": U8_TYPE_HASH, "value": 4, "truncated": False}:
            raise ValueError(f"{name}: state result {state}")
        shapes[name] = {"ping": sorted(ping), "state": state}
    return shapes


def machine_conditions(cpu):
    info = Path("/proc/cpuinfo").read_text().splitlines()
    model = next((line.split(":", 1)[1].strip() for line in info if line.startswith("model name")), None)
    governor = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor")
    return {"cpu_model": model, "cpu_affinity": sorted(os.sched_getaffinity(0)),
            "governor": governor.read_text().strip() if governor.is_file() else None}


def toolchains(selected):
    versions = {"gcc": ["gcc", "--version"], "python": [sys.executable, "--version"]}
    if "Rust" in selected:
        versions["rust"] = ["rustc", "--version"]
    if "Go" in selected:
        versions["go"] = ["go", "version"]
    if "Java" in selected:
        versions["java"] = ["java", "--version"]
    return {name: run(*command).splitlines()[0] for name, command in versions.items()}


def compare(out, cli, cfg):
    tools, commands = build(out, cli, cfg.implementations)
    report = {"schema": "agentlang.sysio/v1", "cpu": cfg.cpu, "platform": platform.platform(),
              "started_utc": datetime.now(timezone.utc).isoformat(), "conditions": machine_conditions(cfg.cpu),
              "loadavg_start": Path("/proc/loadavg").read_text().split()[:3],
              "revision": run("git", "-C", ROOT, "rev-parse", "HEAD"),
              "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest()
                                for p in [Path(__file__), ROOT / "bench/docker/Dockerfile",
                                          ROOT / "runtime/tools/agentlang_process.c", *sorted(SRC.iterdir())]
                                if p.is_file()},
              "agentlang_ir_hash": tools.get("ir_hash"), "toolchains": toolchains(cfg.implementations),
              "parameters": {k: v for k, v in vars(cfg).items() if k != "agentlang"},
              "rpc_result_shapes": check_rpc_shapes(tools, commands, out, cfg.implementations),
              "runs": {}}
    for name in cfg.implementations:
        runs = report["runs"][name] = {}
        if "spawn" in cfg.workloads:
            runs["spawn"] = run_spawn(name, cfg, tools, commands, out)
        for direction in ("pipe-read", "pipe-write"):
            if direction in cfg.workloads:
                runs[direction] = run_pipe(name, cfg, tools, commands, out, direction)
        if "fanin" in cfg.workloads:
            runs["fanin"] = run_fanin(name, cfg, tools, commands, out)
        if "rpc" in cfg.workloads:
            runs["rpc"] = run_rpc(name, cfg, tools, commands, out)
    report["finished_utc"] = datetime.now(timezone.utc).isoformat()
    report["loadavg_end"] = Path("/proc/loadavg").read_text().split()[:3]
    report["conditions_after"] = machine_conditions(cfg.cpu)
    if report["conditions"] != report["conditions_after"]:
        raise RuntimeError("machine conditions changed during the benchmark")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentlang", type=Path,
                        default=Path(os.environ.get("AGENTLANG", ROOT / "compiler/target/release/agentlang")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--implementations", nargs="+", choices=IMPLEMENTATIONS, default=list(IMPLEMENTATIONS))
    parser.add_argument("--workloads", nargs="+", choices=WORKLOADS, default=list(WORKLOADS))
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--warmup-rounds", type=int, default=1)
    parser.add_argument("--spawn-count", type=int, default=1000)
    parser.add_argument("--spawn-inflight", nargs="+", type=int, default=[1, 8, 16])
    parser.add_argument("--pipe-mib", nargs="+", type=int, default=[1, 8, 64])
    parser.add_argument("--fanin-conns", nargs="+", type=int, default=[16, 64, 256])
    parser.add_argument("--fanin-messages", type=int, default=100000)
    parser.add_argument("--fanin-warmup", type=int, default=5000)
    parser.add_argument("--fanin-size", type=int, default=64)
    parser.add_argument("--rpc-clients", nargs="+", type=int, default=[1, 8])
    parser.add_argument("--rpc-requests", type=int, default=20000)
    parser.add_argument("--rpc-warmup", type=int, default=2000)
    cfg = parser.parse_args()
    if cfg.rounds < 1 or cfg.warmup_rounds < 0 or cfg.warmup_rounds + cfg.rounds > 64:
        parser.error("need 1 <= rounds and warmup + rounds <= 64")
    if any(not 1 <= n <= 16 for n in cfg.spawn_inflight):
        parser.error("spawn in-flight levels are 1..16 (the process broker serves 16 children)")
    if any(not 1 <= n <= 64 for n in cfg.pipe_mib):
        parser.error("pipe sizes are 1..64 MiB")
    if any(not 1 <= n <= 1000 for n in cfg.fanin_conns) or not 1 <= cfg.fanin_size <= 4096:
        parser.error("fan-in uses 1..1000 connections and 1..4096-byte messages")
    for items in (cfg.implementations, cfg.workloads, cfg.spawn_inflight, cfg.pipe_mib, cfg.fanin_conns, cfg.rpc_clients):
        if len(items) != len(set(items)):
            parser.error("lists must not contain duplicates")
    if cfg.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {cfg.cpu} is outside the available affinity mask")
    os.sched_setaffinity(0, {cfg.cpu})
    with tempfile.TemporaryDirectory(prefix="al-sysio-") as temp:
        report = compare(Path(temp), cfg.agentlang.resolve(), cfg)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
