#!/usr/bin/env python3
"""Embedded B+ tree key-value store and write-ahead log recovery across languages."""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = HERE / "btree"
# Loaded under its own name: other suites (graph/) also have an `oracle` module, and
# unittest discovery imports every suite into one process.
_spec = importlib.util.spec_from_file_location("btree_oracle", SRC / "oracle.py")
oracle = importlib.util.module_from_spec(_spec)
sys.modules["btree_oracle"] = oracle
_spec.loader.exec_module(oracle)

IMPLEMENTATIONS = ("zorn", "C", "C++", "Rust", "Go", "Java", "Node.js")
MEMORY_PHASES = ("insert", "lookup", "scan", "full_scan", "delete")
WAL_PHASES = ("wal_write", "recovery")
LATENCY_KEYS = ("p50", "p95", "p99", "max")
MIB = 1 << 20
RSS_MARKER = "\n__ZORN_PEAK_RSS_KIB__="
ZORN_NO_SYNC = ("Zorn programs have no fsync or fdatasync import: the run-once files imports of "
                "DESIGN.md §10.6.20 read, write, rename and unlink only")
# runtime/src/guard.c CLOCK_REFRESH_NS: the host publishes the clock the cell reads once per millisecond.
ZORN_CLOCK_NS = 1_000_000
ZORN_CLOCK = ("zorn_clock_now_ns returns the host's published monotonic reading, which advances in 1 ms steps "
              "(runtime/src/guard.c CLOCK_REFRESH_NS), so per-operation latencies read 0 or about 1 ms")
TIMEOUT = 3600


def run(*command, env=None):
    p = subprocess.run([str(s) for s in command], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       text=True, env=env)
    if p.returncode:
        raise RuntimeError(f"command failed: {command}\n{p.stdout}\n{p.stderr}")
    return p.stdout.strip()


def build(out, cli, selected):
    """Builds every selected implementation and returns {name: argv prefix}, the RSS launcher and the Zorn IR hash."""
    flags = ["-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
    launcher = out / "storage_rss"
    run("gcc", "-std=c17", *flags, HERE / "storage_rss.c", "-o", launcher)
    commands, ir_hash, env = {}, None, dict(os.environ)
    if "zorn" in selected:
        runtime = out / "runtime"
        run("make", "-C", ROOT / "runtime", f"BUILD={runtime}", "CC=gcc", "all")
        env.update(ZORN_HOST=str(runtime / "zorn-host"), ZORN_RUNTIME_DIR=str(out / "rt"), CC="gcc")
        bundle = out / "btree.zornbundle"
        run(cli, "--json", "build", SRC / "btree.zorn", "-o", bundle, env=env)
        ir_hash = json.loads((bundle / "manifest.json").read_text())["ir_hash"]
        commands["zorn"] = [cli, "run", bundle, "--"]
    if "C" in selected:
        run("gcc", "-std=c17", *flags, SRC / "btree.c", "-o", out / "btree-c")
        commands["C"] = [out / "btree-c"]
    if "C++" in selected:
        run("g++", "-std=c++17", *flags, SRC / "btree.cpp", "-o", out / "btree-cpp")
        commands["C++"] = [out / "btree-cpp"]
    if "Rust" in selected:
        run("rustc", "--edition=2024", "-C", "opt-level=3", "-D", "warnings", SRC / "btree.rs", "-o", out / "btree-rust")
        commands["Rust"] = [out / "btree-rust"]
    if "Go" in selected:
        run("go", "build", "-trimpath", "-buildvcs=false", "-o", out / "btree-go", SRC / "btree.go",
            env={**os.environ, "GOENV": "off", "GOFLAGS": "", "GOTOOLCHAIN": "local", "CGO_ENABLED": "0"})
        commands["Go"] = [out / "btree-go"]
    if "Java" in selected:
        classes = out / "classes"
        classes.mkdir()
        run("javac", "-Werror", "-d", classes, SRC / "BTree.java")
        commands["Java"] = ["java", "-cp", classes, "BTree"]
    if "Node.js" in selected:
        commands["Node.js"] = ["node", SRC / "btree.js"]
    return commands, launcher, ir_hash, env


def execute(name, command, args, launcher, env, io_dir):
    """Runs one implementation process; returns its JSON report and peak RSS."""
    work = io_dir / re.sub(r"[^A-Za-z0-9]+", "-", f"{name}-{'-'.join(args[:1] + args[3:])}").strip("-")
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(mode=0o700)
    argv = list(args)
    if args[0] == "wal":
        argv.insert(3, str(work))
    env = {**env, "ZORN_FILES_ROOT": str(work)}
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        process = subprocess.Popen([str(x) for x in (launcher, *command, *argv)], stdin=subprocess.DEVNULL,
                                   stdout=stdout, stderr=stderr, env=env, start_new_session=True)
        try:
            process.wait(timeout=TIMEOUT)
        except BaseException:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
            raise
        stdout.seek(0)
        stderr.seek(0)
        out, err = stdout.read().decode(), stderr.read().decode()
    if RSS_MARKER not in err:
        raise RuntimeError(f"{name}: no RSS measurement; exit {process.returncode}: {err[-4000:]}")
    detail, rss = err.rsplit(RSS_MARKER, 1)
    if process.returncode or detail.strip():
        raise RuntimeError(f"{name} {' '.join(argv)}: exit {process.returncode}: {detail[-4000:]}")
    lines = out.splitlines()
    if len(lines) != 1:
        raise ValueError(f"{name}: expected one output line, got {len(lines)}")
    report = json.loads(lines[0])
    wal = None
    if args[0] == "wal":
        wal = hashlib.sha256((work / "btree.wal").read_bytes()).hexdigest()
    shutil.rmtree(work)
    return report, int(rss.strip()), wal


def check_latency(name, latency, phases):
    if set(latency) != set(phases):
        raise ValueError(f"{name}: latency phases {sorted(latency)} != {sorted(phases)}")
    for phase, values in latency.items():
        if list(values) != list(LATENCY_KEYS) or not all(isinstance(values[k], int) for k in LATENCY_KEYS) or \
                not 0 <= values["p50"] <= values["p95"] <= values["p99"] <= values["max"]:
            raise ValueError(f"{name}: bad {phase} latency {values}")


def check_report(name, report, mode, n, group, rounds, expected, phases, latency_phases):
    """Every round must report exactly the oracle's checks and positive timings (Zorn's may read 0)."""
    least = 0 if name == "zorn" else 1
    if (report.get("mode"), report.get("n"), report.get("group")) != (mode, n, group):
        raise ValueError(f"{name}: header {report.get('mode')} {report.get('n')} {report.get('group')}")
    if list(report) != ["mode", "n", "group", "rounds", "latency_round"] or len(report["rounds"]) != rounds:
        raise ValueError(f"{name}: expected {rounds} rounds and a latency round, got keys {list(report)}")
    for index, r in enumerate([*report["rounds"], report["latency_round"]]):
        if r["check"] != expected:
            raise ValueError(f"{name}: round {index} check {json.dumps(r['check'])} differs from the oracle "
                             f"{json.dumps(expected)}")
        if list(r["ns"]) != list(phases) or not all(isinstance(v, int) and v >= least for v in r["ns"].values()):
            raise ValueError(f"{name}: round {index} timings {r['ns']}")
    check_latency(name, report["latency_round"]["latency"], latency_phases)


def summarize(name, report, warmup, ops):
    """Median, mean, minimum and maximum of the timed rounds of each phase, and the throughput.

    Throughput uses the median, except for Zorn: its clock advances in 1 ms steps, so a phase reads a whole
    number of steps, and the mean over rounds (unbiased when phase starts fall at random between steps) is
    used instead. A Zorn phase whose rounds all read 0 has no throughput."""
    timed = report["rounds"][warmup:]
    result = {}
    for phase, count in ops.items():
        values = [r["ns"][phase] for r in timed]
        median, mean = statistics.median(values), statistics.fmean(values)
        statistic = "mean" if name == "zorn" else "median"
        basis = mean if name == "zorn" else median
        result[phase] = {"timed_ns": values, "median_ns": median, "mean_ns": mean, "min_ns": min(values),
                         "max_ns": max(values), "throughput_statistic": statistic,
                         "per_second": count * 1e9 / basis if basis else None}
    return result


def latency_of(name, report):
    latency = report["latency_round"]["latency"]
    if name == "zorn":
        return {"unsupported": ZORN_CLOCK, "raw": latency}
    return latency


def rate(value, unit=""):
    return "below clock resolution" if value is None else f"{value:,.0f}{unit}"


def per(phase, key, amount):
    """Adds a derived rate (entries, MiB, fsyncs) at the throughput statistic of `phase`."""
    basis = phase["mean_ns" if phase["throughput_statistic"] == "mean" else "median_ns"]
    phase[key] = amount * 1e9 / basis if basis else None


def memory_run(name, command, cfg, launcher, env, io_dir, expected):
    rounds = cfg.warmup_rounds + cfg.rounds
    report, rss, _ = execute(name, command, ["memory", str(cfg.n), str(rounds)], launcher, env, io_dir)
    check_report(name, report, "memory", cfg.n, 0, rounds, expected, MEMORY_PHASES, ("insert", "lookup", "scan", "delete"))
    scans = expected["scan"]["scans"]
    phases = summarize(name, report, cfg.warmup_rounds, {"insert": cfg.n, "lookup": cfg.n, "scan": scans,
                                                           "full_scan": cfg.n, "delete": (cfg.n + 1) // 2})
    per(phases["scan"], "entries_per_second", expected["scan"]["entries"])
    print(f"{name} memory: " + ", ".join(f"{p} {rate(v['per_second'], '/s')}" for p, v in phases.items()) +
          f", peak RSS {rss} KiB", file=sys.stderr, flush=True)
    return {"phases": phases, "latency_ns": latency_of(name, report), "peak_rss_kib": rss,
            "rounds": report["rounds"], "latency_round_ns": report["latency_round"]["ns"]}


def wal_run(name, command, cfg, launcher, env, io_dir, deleted, group):
    if name == "zorn" and group:
        return {"unsupported": ZORN_NO_SYNC}
    n = cfg.sync_n if group else cfg.n
    rounds = cfg.warmup_rounds + cfg.rounds
    expected = oracle.wal_check(n, group, deleted[n])
    report, rss, wal = execute(name, command, ["wal", str(n), str(rounds), str(group)], launcher, env, io_dir)
    check_report(name, report, "wal", n, group, rounds, expected, WAL_PHASES,
                 ("wal_write", "fsync") if group else ("wal_write",))
    if wal != oracle.wal_sha256(n):
        raise ValueError(f"{name}: WAL file SHA-256 {wal} differs from the oracle")
    written = expected["written"]
    phases = summarize(name, report, cfg.warmup_rounds, {"wal_write": written["records"],
                                                           "recovery": written["records"]})
    for phase in WAL_PHASES:
        per(phases[phase], "mib_per_second", written["bytes"] / MIB)
    if group:
        per(phases["wal_write"], "fsyncs_per_second", written["fsyncs"])
    label = f"group {group}" if group else "buffered"
    print(f"{name} wal {label}: write {rate(phases['wal_write']['per_second'], ' records/s')}, "
          f"recovery {rate(phases['recovery']['per_second'], ' records/s')}, peak RSS {rss} KiB",
          file=sys.stderr, flush=True)
    return {"n": n, "group": group, "phases": phases, "latency_ns": latency_of(name, report),
            "peak_rss_kib": rss, "wal_sha256": wal, "rounds": report["rounds"],
            "latency_round_ns": report["latency_round"]["ns"]}


def machine_conditions(cpu):
    info = Path("/proc/cpuinfo").read_text().splitlines()
    model = next((line.split(":", 1)[1].strip() for line in info if line.startswith("model name")), None)
    governor = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor")
    return {"cpu_model": model, "cpu_affinity": sorted(os.sched_getaffinity(0)),
            "governor": governor.read_text().strip() if governor.is_file() else None}


def filesystem(path, given):
    return {"path": str(path), "type": run("stat", "-f", "-c", "%T", path),
            "source": "--io-dir" if given else "temporary directory"}


def toolchains(selected):
    versions = {"gcc": ["gcc", "--version"], "python": [sys.executable, "--version"]}
    for name, key, command in (("C++", "g++", ["g++", "--version"]), ("Rust", "rust", ["rustc", "--version"]),
                               ("Go", "go", ["go", "version"]), ("Java", "java", ["java", "--version"]),
                               ("Node.js", "node", ["node", "--version"])):
        if name in selected:
            versions[key] = command
    return {name: run(*command).splitlines()[0] for name, command in versions.items()}


def compare(out, io_dir, cli, cfg):
    commands, launcher, ir_hash, env = build(out, cli, cfg.implementations)
    memory = oracle.memory_check(cfg.n)
    deleted = {cfg.n: memory["deleted"]}
    if cfg.sync_groups and cfg.sync_n != cfg.n:
        deleted[cfg.sync_n] = oracle.memory_check(cfg.sync_n)["deleted"]
    report = {"schema": "zorn.btree/v1", "cpu": cfg.cpu, "platform": platform.platform(),
              "started_utc": datetime.now(timezone.utc).isoformat(), "conditions": machine_conditions(cfg.cpu),
              "loadavg_start": Path("/proc/loadavg").read_text().split()[:3],
              "revision": run("git", "-C", ROOT, "rev-parse", "HEAD"),
              "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest()
                                for p in [Path(__file__), ROOT / "bench/docker/Dockerfile", HERE / "storage_rss.c",
                                          *sorted(SRC.iterdir())] if p.is_file()},
              "zorn_ir_hash": ir_hash, "zorn_clock_resolution_ns": ZORN_CLOCK_NS, "toolchains": toolchains(cfg.implementations), "io_filesystem": filesystem(io_dir, cfg.io_dir is not None),
              "parameters": {k: v for k, v in vars(cfg).items() if k not in ("zorn", "io_dir")},
              "oracle": {"memory": memory, "wal_sha256": {str(n): oracle.wal_sha256(n) for n in deleted}},
              "runs": {}}
    for name in cfg.implementations:
        runs = report["runs"][name] = {}
        if "memory" in cfg.workloads:
            runs["memory"] = memory_run(name, commands[name], cfg, launcher, env, io_dir, memory)
        if "wal" in cfg.workloads:
            runs["wal"] = {"buffered": wal_run(name, commands[name], cfg, launcher, env, io_dir, deleted, 0)}
            for group in cfg.sync_groups:
                runs["wal"][f"group_{group}"] = wal_run(name, commands[name], cfg, launcher, env, io_dir, deleted, group)
    report["finished_utc"] = datetime.now(timezone.utc).isoformat()
    report["loadavg_end"] = Path("/proc/loadavg").read_text().split()[:3]
    report["conditions_after"] = machine_conditions(cfg.cpu)
    if report["conditions"] != report["conditions_after"]:
        raise RuntimeError("machine conditions changed during the benchmark")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zorn", type=Path,
                        default=Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")))
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--io-dir", type=Path, default=Path(os.environ["BENCH_IO_DIR"]) if os.environ.get("BENCH_IO_DIR") else None,
                        help="directory for WAL files (default: $BENCH_IO_DIR, else a temporary directory)")
    parser.add_argument("--implementations", nargs="+", choices=IMPLEMENTATIONS, default=list(IMPLEMENTATIONS))
    parser.add_argument("--workloads", nargs="+", choices=("memory", "wal"), default=["memory", "wal"])
    parser.add_argument("--n", type=int, default=100000, help="keys inserted per round")
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--warmup-rounds", type=int, default=1)
    parser.add_argument("--sync-groups", nargs="*", type=int, default=[128],
                        help="fdatasync after every GROUP WAL records (one tier each)")
    parser.add_argument("--sync-n", type=int, default=None, help="keys per round in the fdatasync tiers (default: --n)")
    cfg = parser.parse_args()
    cfg.sync_n = cfg.sync_n or cfg.n
    if not 100 <= cfg.n <= 10_000_000 or not 100 <= cfg.sync_n <= 10_000_000:
        parser.error("key counts are 100..10000000")
    if cfg.rounds < 1 or cfg.warmup_rounds < 0:
        parser.error("need rounds >= 1 and warmup rounds >= 0")
    if any(g < 1 for g in cfg.sync_groups) or len(set(cfg.sync_groups)) != len(cfg.sync_groups):
        parser.error("sync groups are distinct positive record counts")
    if len(set(cfg.implementations)) != len(cfg.implementations):
        parser.error("implementations must not repeat")
    if cfg.cpu not in os.sched_getaffinity(0):
        parser.error(f"CPU {cfg.cpu} is outside the available affinity mask")
    os.sched_setaffinity(0, {cfg.cpu})
    with tempfile.TemporaryDirectory(prefix="zorn-btree-") as temp:
        io_temp = None
        if cfg.io_dir is None:
            io_dir = Path(temp) / "io"
            io_dir.mkdir()
        else:
            io_temp = tempfile.TemporaryDirectory(prefix="zorn-btree-", dir=cfg.io_dir.resolve())
            io_dir = Path(io_temp.name)
        try:
            report = compare(Path(temp), io_dir, cfg.zorn.resolve(), cfg)
        finally:
            if io_temp:
                io_temp.cleanup()
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
