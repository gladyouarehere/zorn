#!/usr/bin/env python3
"""Measure the A90 local edit through the two-principal managed wire-3 path."""

import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import pwd
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(os.environ.get("ZORN_A90_ROOT", Path(__file__).resolve().parents[3])).resolve()
sys.dont_write_bytecode = True
sys.path[:0] = [str(ROOT / "bench"), str(ROOT / "tests/e2e/managed"), str(ROOT / "examples/managed-counter")]
import compiler_scaling as scaling
from launcher import Demo, DemoError, main
from qualify import Client
import limits

BUDGETS = {"ZORN_MANAGED_WIRE": "3", "ZORN_MANAGED_JOB_MEMORY": str(2 << 30),
           "ZORN_MANAGED_JOB_SCRATCH": str(256 << 20), "ZORN_MANAGED_JOB_WALL_MS": "180000",
           "ZORN_MANAGED_TRANSFER_STORAGE": str(1 << 30), "ZORN_PHASE_TRACE": "1"}


def require(condition, message):
    if not condition:
        raise DemoError(message)

def native_telemetry(lines, mode):
    records = [json.loads(line[len(b"zorn_native "):]) for line in lines if line.startswith(b"zorn_native ")]
    require(len(records) == 1 and all(key in records[0] for key in
            ("codegen_ms", "compile_ms", "link_ms", "qualify_ms", "hits", "misses")),
            "missing managed native telemetry")
    native = records[0]
    require((native["hits"] > 0 and native["misses"] > 0) if mode == "warm" else native["hits"] == 0,
            f"{mode} native cache observation disagrees: {native}")
    return native


def summary(values):
    values = sorted(values)
    return {"n": len(values), "median_ms": statistics.median(values) / 1e6,
            "p95_ms": values[math.ceil(0.95 * len(values)) - 1] / 1e6, "max_ms": values[-1] / 1e6}


def operations(counts, extra, edited):
    result = []
    for module, count in enumerate(counts):
        indices = [(module - 1, 0)] if module else []
        indices.extend((module, index) for index in range(count))
        for source_module, index in indices:
            add, factor, mask, yes, no = scaling.parameters(index)
            first = (source_module, index) == (0, 0)
            result.append((add + (edited and first), factor, mask, yes, no, extra if first else 0))
    return result


def next_value(value, events, ops):
    value = (14 if events == 0 else 3 * value + 6) & scaling.MASK
    for add, factor, mask, yes, no, extra in ops:
        value = ((value + add) * factor + extra) & scaling.MASK
        value = ((value + yes) & scaling.MASK) if value & mask == 0 else value ^ no
    return value


def state(value, events):
    return {"value": value, "mode": {"Ready": value} if events else "Idle",
            "small": {"value": 5}, "signed": {"value": -2},
            "metrics": {"events": events, "status": {"Active": value} if events else "Cold"}}


def base_values(counts, extra, target):
    ops = operations(counts, extra, False)
    values = [7]
    for events in range(target):
        values.append(next_value(values[-1], events, ops))
    require(values[1] == scaling.expected_value(counts, extra), "base numeric oracle disagrees")
    require(next_value(7, 0, operations(counts, extra, True)) == scaling.expected_value(counts, extra, edited=True),
            "edited numeric oracle disagrees")
    return values


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def command_output(*command):
    return subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True).stdout.strip()


class Measurement(Demo):
    cold = False
    ready_timeout = 240

    def operator_env(self):
        env = super().operator_env()
        env.update(BUDGETS)
        env["ZORN_BENCH_PATCH_TICK"] = os.environ["A90_PATCH_TICK"]
        if self.cold:
            env["ZORN_CACHE"] = "off"
        return env

    def cleanup(self):
        super().cleanup()
        if Path(self.home).exists():
            shutil.rmtree(self.home)

    def pack(self, project, dest):
        with open(dest, "wb") as out:
            proc = self.spawn("operator", [str(Path(self.bin) / "zorn"), "pack", str(project)],
                              env=self.operator_env(), cwd=self.op_dir, stdout=out, stderr=subprocess.PIPE)
            _, err = proc.communicate(timeout=300)
        require(proc.returncode == 0, "project pack failed: " + err.decode(errors="replace")[-2000:])

    def source(self, g, name):
        path = Path(self.home, name)
        path.unlink(missing_ok=True)
        fd = str(self.daemon["agent_end"].fileno())
        start = time.monotonic_ns()
        proc = g.process("agent", [str(Path(self.kit) / "zorn"), "--json", "managed", "--fd", fd,
                                   "--wire", "3", "source", "--out", name])
        out, err = g.communicate(proc, "{}", timeout=300)
        elapsed = time.monotonic_ns() - start
        require(proc.returncode == 0, f"source failed: {out[-1000:]} {err[-1000:]}")
        envelope = json.loads(out)
        require(envelope.get("ok") is True, f"source failed: {envelope}")
        data = path.read_bytes()
        require(envelope["result"]["artifact"] == limits.desc(data), "source artifact mismatch")
        return envelope["result"], data, elapsed

    def run_demo(self):
        with contextlib.redirect_stdout(sys.stderr):
            self.check_namespace()
            self.provision()
            self.probe_sandbox()
            size = int(os.environ.get("A90_SIZE", "50000"))
            pairs = int(os.environ["A90_PAIRS"])
            target = int(os.environ["A90_PATCH_TICK"])
            counts, extra = scaling.project_shape(size)
            base = scaling.write_zorn(Path(self.op_dir) / "project", counts, extra)
            edited = scaling.write_zorn(Path(self.op_dir) / "edited", counts, extra, edited=True)
            require(base["loc"] == edited["loc"] == size, "incorrect generated line count")
            require(scaling.expected_value(counts, extra) != scaling.expected_value(counts, extra, edited=True),
                    "the edit does not alter the first step")
            values = base_values(counts, extra, target)
            edited_ops = operations(counts, extra, True)
            self.cell = "workload"
            self.seed = str(Path(self.op_dir) / "workload.zorn")
            expected_source = Path(self.op_dir) / "edited.zorn"
            self.pack(base["project"], self.seed)
            self.pack(edited["project"], expected_source)
            source_digest = sha256(self.seed)
            edited_digest = sha256(expected_source)
            patch_template = json.loads(Path(base["config"]).read_text())["patch"]
            rows = {"cold": [], "warm": []}
            reuse_rows = {"cold": [], "warm": []}
            base_hash = candidate_hash = None
            for index in range(pairs):
                order = ("cold", "warm") if index % 2 == 0 else ("warm", "cold")
                for mode in order:
                    print(f"pair {index + 1}/{pairs}: {mode}", file=sys.stderr, flush=True)
                    self.cold = mode == "cold"
                    bridge = None
                    try:
                        self.start_daemon(initial=True)
                        g = Client(self)
                        captured, source, capture_ns = self.source(g, "base.zorn")
                        require(hashlib.sha256(source).hexdigest() == source_digest, "base source differs from project")
                        pair = (captured["commit_id"], captured["ir_hash"])
                        if base_hash is None:
                            base_hash = pair[1]
                        require(pair[1] == base_hash, "samples do not start from the same base IR")
                        if mode == "warm":
                            cache = Path(self.runtime, "compiler-cache", "verified-bases")
                            require(any(cache.glob(f"{base_hash}-*.pack")), "verified seed cache was not published")
                        bridge, call = limits.bridge(g, negotiate=False)

                        def rpc(method, params):
                            reply = call(method, params)
                            require(reply.get("ok") is True, f"{method} failed: {reply}")
                            return reply["result"]

                        before_head = rpc("inspect", {})
                        require(before_head.get("host_status") == "running" and before_head.get("granted") == [],
                                f"host is not running without grants: {before_head}")
                        before = rpc("state", {})["value"]
                        events = before["metrics"]["events"]
                        require(events <= target and before == state(values[events], events),
                                f"base state disagrees with the independent oracle: {before}")
                        patch = patch_template.replace("##BASE#", "#" + base_hash).encode()
                        start = time.monotonic_ns()
                        opened = limits.open_patch(call, pair, limits.desc(patch))
                        require(opened.get("ok") is True, f"patch_open failed: {opened}")
                        ref = {"transfer_id": opened["result"]["transfer_id"]}
                        limits.send(call, ref["transfer_id"], patch)
                        require(rpc("put_seal", ref)["artifact"] == limits.desc(patch), "patch seal mismatch")
                        upload_ns = time.monotonic_ns() - start
                        log = Path(self.daemon["log"])
                        offset = log.stat().st_size
                        with g.phase(f"{mode}_submit") as metrics:
                            start = time.monotonic_ns()
                            receipt = rpc("submit", {**ref, "nonce": f"{index:032x}"})
                            submit_ns = time.monotonic_ns() - start
                        with log.open("rb") as f:
                            f.seek(offset)
                            lines = f.readlines()
                        benches = [line.split() for line in lines if line.startswith(b"bench ")]
                        timings = {parts[1].decode(): int(parts[2]) for parts in benches}
                        require(set(timings) == {"build_ns", "sync_ns", "host_ns"}, f"missing benchmark timings: {benches}")
                        traces = [json.loads(line[len(b"ZORN_PHASE "):]) for line in lines if line.startswith(b"ZORN_PHASE ")]
                        phases = {item["phase"]: item for item in traces}
                        require(len(phases) == len(traces) and {"verification", "c_build", "patch_queue_entry",
                                "probation_complete", "snapshot_clone", "publication"}.issubset(phases),
                                f"missing or repeated phase trace: {traces}")
                        trial = phases["probation_complete"]
                        require(trial["initial_tick"] == target and trial["completed_tick"] == target + 1,
                                f"patch did not run from the selected equivalent live state: {trial}")
                        queue_ns = trial["time_ns"] - phases["patch_queue_entry"]["time_ns"]
                        require(queue_ns > 0 and timings["build_ns"] > 0, "invalid phase interval")
                        reuse = [line.split() for line in lines if line.startswith(b"zorn_reuse ")]
                        require(len(reuse) == 1 and len(reuse[0]) == 5 and reuse[0][1] in (b"true", b"false"),
                                "missing managed reuse telemetry")
                        cached = reuse[0][1] == b"true"
                        units, checked, reused = map(int, reuse[0][2:])
                        require((cached and reused > 0) if mode == "warm" else (not cached and reused == 0),
                                f"{mode} cache observation disagrees: {reuse[0]!r}")
                        native = native_telemetry(lines, mode)
                        reuse_rows[mode].append({"cached_base": cached, "units": units, "checked": checked,
                                                 "reused": reused, "native": native})
                        require(receipt["status"] == "committed" and receipt["generation"] == 2,
                                f"candidate did not commit through probation: {receipt}")
                        after = rpc("state", {})["value"]
                        after_events = after["metrics"]["events"]
                        require(after_events > target, f"candidate state did not include probation: {after}")
                        value = values[target]
                        for event in range(target, after_events):
                            value = next_value(value, event, edited_ops)
                        require(after == state(value, after_events), f"candidate state disagrees with the oracle: {after}")
                        head = rpc("inspect", {})
                        require(head["host_status"] == "running" and head["commit_id"] == receipt["commit_id"]
                                and head["ir_hash"] != base_hash and head["granted"] == [], f"wrong head: {head}")
                        if candidate_hash is None:
                            candidate_hash = head["ir_hash"]
                        require(head["ir_hash"] == candidate_hash == phases["verification"]["ir_hash"],
                                "candidate IR differs across trials")
                        require(rpc("proposal", {"proposal_id": receipt["proposal_id"]}) == receipt,
                                "receipt lookup mismatch")
                        projected = rpc("source_open", {})
                        require(projected["commit_id"] == receipt["commit_id"] and projected["ir_hash"] == candidate_hash
                                and projected["artifact"] == {"length": expected_source.stat().st_size,
                                                              "sha256": edited_digest},
                                "candidate canonical source differs from independently packed project")
                        rpc("transfer_close", {"transfer_id": projected["transfer_id"]})
                        rpc("transfer_close", ref)
                        limits.close_bridge(bridge)
                        bridge = None
                        rows[mode].append({"capture_ns": capture_ns, "patch_upload_ns": upload_ns,
                                           "verification_ns": phases["verification"]["end_ns"] - phases["verification"]["start_ns"],
                                           "c_build_ns": phases["c_build"]["end_ns"] - phases["c_build"]["start_ns"],
                                           "build_ns": timings["build_ns"], "queue_to_probation_ns": queue_ns,
                                           "synchronization_ns": timings["sync_ns"], "submit_ns": submit_ns,
                                           "peak_sampled_rss_bytes": metrics["peak_rss_bytes"],
                                           "observed_final_tick": after_events})
                    finally:
                        if bridge is not None:
                            limits.close_bridge(bridge)
                        self.stop_daemon()
                        for path in (Path(self.store), Path(self.runtime)):
                            if path.exists():
                                shutil.rmtree(path)
            report = self.report(base, base_hash, candidate_hash, source_digest, edited_digest,
                                 target, values[target], rows, reuse_rows)
        print(json.dumps(report, indent=2, sort_keys=True), flush=True)

    def report(self, base, base_hash, candidate_hash, source_digest, edited_digest, target, target_value, rows, reuse):
        timing_keys = [key for key in rows["cold"][0] if key.endswith("_ns")]
        phases = {mode: {key: summary([row[key] for row in samples]) for key in timing_keys}
                  for mode, samples in rows.items()}
        native_phases = {mode: {key: summary([int(row["native"][key] * 1e6) for row in samples])
                                for key in ("codegen_ms", "compile_ms", "link_ms", "qualify_ms")}
                         for mode, samples in reuse.items()}
        warm, cold = phases["warm"], phases["cold"]
        ratios = {key: warm[key]["median_ms"] / cold[key]["median_ms"]
                  for key in ("verification_ns", "build_ns")}
        fractions = [r["checked"] / r["units"] for r in reuse["warm"] if r["units"]]
        require(len(fractions) == len(rows["warm"]), "warm verifier unit counts were not reported")
        return {"revision": command_output("git", "rev-parse", "HEAD"), "loc": base["loc"],
                "pairs": len(rows["cold"]), "cpu": min(os.sched_getaffinity(0)),
                "cpu_model": scaling.cpu_model(min(os.sched_getaffinity(0))), "platform": platform.platform(),
                "memory": next(line for line in Path("/proc/meminfo").read_text().splitlines() if line.startswith("MemTotal:")),
                "load_average_at_end": os.getloadavg(), "cc": command_output("cc", "--version").splitlines()[0],
                "rustc": command_output("rustc", "--version"), "operator_budgets": BUDGETS,
                "seed_ready_timeout_seconds": self.ready_timeout,
                "store_quota": self.args.quota, "isolation": "two_uid", "wire": 3,
                "binary_sha256": {name: sha256(Path(self.bin, name)) for name in
                                  ("zorn", "zornd", "zorn-build-job", "zorn-build-worker", "zorn-host", "zorn-host.profile")},
                "instrumentation_sha256": {name: sha256(ROOT / name) for name in
                    ("runtime/src/host.c", "runtime/src/rpc.c", "compiler/crates/zorn-cli/src/managed_host/rpc.rs",
                     "examples/managed-counter/launcher.py", "tests/projects/incremental-proof/managed_measure.py")},
                "source_sha256": base["source_sha256"], "base_source_sha256": source_digest,
                "candidate_source_sha256": edited_digest, "base_ir_hash": base_hash, "candidate_ir_hash": candidate_hash,
                "initial_state_at_patch": state(target_value, target), "direct_callers": ["m0::run", "m1::run"],
                "transitive_callers": ["workload.step"], "phases": phases, "native_phases": native_phases,
                "samples": rows, "reuse": reuse,
                "warm_to_cold_median": ratios,
                "targets_met": {"body_checks": max(fractions) <= 0.10,
                                "verification": ratios["verification_ns"] <= 0.50,
                                "complete_build": ratios["build_ns"] <= 0.50},
                "measurement_notes": [
                    "The host runs its ordinary 16 ms scheduled steps; benchmark-only private inspect calls defer dispatch to the same tick without pausing it.",
                    "Queue timing starts at actual host queue insertion and ends after the successful probation step and invariant check; it excludes publication.",
                    "Synchronization is outside the build and queue intervals but included in submit; it deliberately delays dispatch and is not normal submit latency.",
                    "Enabled phase tracing adds clock reads and stderr writes; RSS sampling scans the process tree every 50 ms. Their overhead is included, not subtracted.",
                    "RSS is sampled during submit, sums shared pages and may miss short peaks; it is not unique resident memory.",
                    "Capture includes client startup and source download; patch upload is separate. C build includes C generation; phase intervals overlap.",
                    "Cold verifier unit counters may be zero when not collected; warm counters establish the observed reuse."]}


def outer():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--pairs", type=int, default=30)
    parser.add_argument("--patch-tick", type=int, default=15000)
    parser.add_argument("--bin-dir", type=Path, default=ROOT / "compiler/target/release")
    parser.add_argument("--host", type=Path, default=ROOT / "runtime/build/zorn-host")
    parser.add_argument("--quota", default="1g")
    args = parser.parse_args()
    if os.getuid() == 0 or args.cpu not in os.sched_getaffinity(0) or args.pairs < 1 or args.patch_tick < 1:
        parser.error("requires an unprivileged user, available CPU, positive pair count and patch tick")
    user = pwd.getpwuid(os.getuid()).pw_name

    def subid(path):
        for line in Path(path).read_text().splitlines():
            fields = line.split(":")
            if len(fields) == 3 and fields[0] in (user, str(os.getuid())) and int(fields[2]) >= 1:
                return int(fields[1])
        raise RuntimeError(f"no subordinate ID in {path}")

    uid, gid = os.getuid(), os.getgid()
    auid, agid = subid("/etc/subuid"), subid("/etc/subgid")
    if auid in (0, uid) or agid in (0, gid) or os.stat(Path.home()).st_mode & 0o007:
        parser.error("invalid subordinate IDs or operator home accessible to others")
    with tempfile.TemporaryDirectory(prefix="zorn-a90-", dir="/tmp") as work:
        env = os.environ.copy()
        env.update(A90_PAIRS=str(args.pairs), A90_PATCH_TICK=str(args.patch_tick), ZORN_A90_ROOT=str(ROOT))
        cmd = ["taskset", "-c", str(args.cpu), "unshare", "--user", "--mount", "--keep-caps",
               f"--map-users={uid}:{uid}:1", f"--map-users={auid}:{auid}:1",
               f"--map-groups={gid}:{gid}:1", f"--map-groups={agid}:{agid}:1", "--",
               "/usr/bin/python3", "-I", str(Path(__file__).resolve()), "--inside",
               "--example", str(ROOT / "examples/managed-counter"), "--work", work,
               "--bin-dir", str(args.bin_dir.resolve()), "--host", str(args.host.resolve()),
               "--operator", f"{uid}:{gid}", "--agent", f"{auid}:{agid}",
               "--operator-home", str(Path.home()), "--quota", args.quota]
        return subprocess.call(cmd, env=env)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--inside":
        del sys.argv[1]
        sys.exit(main(Measurement))
    sys.exit(outer())
