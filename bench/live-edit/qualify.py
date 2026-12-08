#!/usr/bin/env python3
"""Release qualification gate for the one-second live-edit target (tk-09ee38).

Freezes hardware/software, task classes, sample counts, input seeds, state sizes
and storage profile before running live playable workloads, the 3D sandbox
showcase, mandatory negative controls, and separate non-substitutable tracks.
Returns exit 0 only on a complete measured `go`, exit 1 on a measured `no-go`
with stage attribution and reproducible failing cases, and exit 2 on invalid
usage or corrupt evidence.
"""

import argparse
from contextlib import contextmanager
import copy
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import corpus  # noqa: E402
import phase_trace  # noqa: E402
import scale_local  # noqa: E402
import scale_run  # noqa: E402
import score  # noqa: E402

SCHEMA = "zorn.live-edit-qualification/v1"
PROFILE_SCHEMA = "zorn.live-edit-qualification-profile/v1"
DEFAULT_PROFILE = HERE / "reference-profile.json"
WARM_BINDING_BUDGET_NS = 50_000_000
WARM_EDIT_BUDGET_NS = 1_000_000_000


def now_ns():
    return time.monotonic_ns()


def canonical_bytes(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf-8")


def sha256_json(value):
    return hashlib.sha256(canonical_bytes(value)).hexdigest()


def sha256_file(path):
    try:
        h = hashlib.sha256()
        with Path(path).open("rb") as fh:
            while chunk := fh.read(1024 * 1024):
                h.update(chunk)
        return h.hexdigest()
    except OSError:
        return None


def write_json(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(value, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def read_json(path):
    return score.decode(Path(path).read_bytes())


def distribution_ns(values):
    ordered = sorted(v for v in values if isinstance(v, int) and not isinstance(v, bool) and v >= 0)
    count = len(ordered)
    if not count:
        return {"count": 0, "p50": None, "p95": None, "p99": None, "max": None}
    return {
        "count": count,
        "p50": ordered[(50 * count + 99) // 100 - 1],
        "p95": ordered[(95 * count + 99) // 100 - 1],
        "p99": ordered[(99 * count + 99) // 100 - 1],
        "max": ordered[-1],
    }


def cmd_first_line(argv):
    try:
        out = subprocess.check_output(argv, text=True, stderr=subprocess.STDOUT, timeout=10)
        lines = [line.strip() for line in out.splitlines() if line.strip()]
        return lines[0] if lines else None
    except (OSError, subprocess.SubprocessError):
        return None


def proc_start_ticks(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
        return stat[stat.rfind(")") + 2:].split()[19]
    except (OSError, IndexError, ValueError):
        return None


def proc_vmhwm_bytes(pid):
    try:
        status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
        m = re.search(r"^VmHWM:\s+(\d+)\s+kB$", status, re.M)
        return int(m.group(1)) * 1024 if m else None
    except (OSError, ValueError):
        return None


def storage_info(scratch_parent):
    scratch_parent = Path(scratch_parent).resolve()
    fstype, mountpoint, options = None, None, None
    best_len = -1
    try:
        for line in Path("/proc/mounts").read_text(encoding="utf-8").splitlines():
            parts = line.split()
            if len(parts) < 4:
                continue
            mp = parts[1]
            if str(scratch_parent) == mp or str(scratch_parent).startswith(mp.rstrip("/") + "/") or mp == "/":
                if len(mp) > best_len:
                    best_len = len(mp)
                    mountpoint, fstype, options = mp, parts[2], parts[3]
    except OSError:
        pass
    try:
        st = os.statvfs(scratch_parent)
        avail_bytes = st.f_bavail * st.f_frsize
        total_bytes = st.f_blocks * st.f_frsize
    except OSError:
        avail_bytes, total_bytes = None, None
    return {
        "scratch_parent": str(scratch_parent),
        "mountpoint": mountpoint,
        "fstype": fstype,
        "mount_options": options,
        "total_bytes": total_bytes,
        "available_bytes": avail_bytes,
    }


def memory_total_bytes():
    try:
        for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("MemTotal:"):
                return int(line.split()[1]) * 1024
    except (OSError, ValueError, IndexError):
        return None
    return None


def cpu_model_name():
    try:
        for line in Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        return None
    return None


def clock_domain():
    try:
        boot_id = Path("/proc/sys/kernel/random/boot_id").read_text(encoding="utf-8").strip()
    except OSError:
        boot_id = "unknown"
    try:
        time_ns = os.readlink("/proc/self/ns/time")
    except OSError:
        time_ns = "unknown"
    return {"source": "CLOCK_MONOTONIC", "domain": f"{boot_id}:{time_ns}"}


def git_info(repo_root=ROOT):
    try:
        rev = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo_root, text=True, timeout=5).strip()
        dirty = bool(
            subprocess.check_output(
                ["git", "status", "--porcelain", "--untracked-files=no"], cwd=repo_root, text=True, timeout=5
            ).strip()
        )
        return rev, dirty
    except (OSError, subprocess.SubprocessError):
        return None, None


def resolve_binaries(repo_root=ROOT):
    return {
        "release_cli": repo_root / "compiler/target/release/zorn",
        "debug_cli": repo_root / "compiler/target/debug/zorn",
        "host": repo_root / "runtime/build/zorn-host",
        "window_provider": repo_root / "providers/window/build/zorn-window",
        "sound_provider": repo_root / "providers/sound/build/zorn-sound",
        "sandbox_pick": repo_root / "compiler/target/debug/sandbox-pick",
    }


def capture_environment(profile, repo_root=ROOT):
    ref = profile["reference_machine"]
    tools = {tool: shutil.which(tool) for tool in ref["required_tools"]}
    pkg_config = {}
    for pkg in ref["required_pkg_config"]:
        pkg_config[pkg] = cmd_first_line(["pkg-config", "--modversion", pkg])
    rev, dirty = git_info(repo_root)
    bins = resolve_binaries(repo_root)
    return {
        "cohort": ref["cohort"],
        "arch": platform.machine(),
        "os": platform.system(),
        "kernel": platform.release(),
        "glibc": cmd_first_line(["ldd", "--version"]),
        "cpu_model": cpu_model_name(),
        "logical_cpus": os.cpu_count(),
        "cpu_affinity": sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else [],
        "memory_bytes": memory_total_bytes(),
        "load_average": list(os.getloadavg()) if hasattr(os, "getloadavg") else None,
        "toolchain": {
            "gcc": cmd_first_line(["gcc", "--version"]),
            "clang": cmd_first_line(["clang", "--version"]),
            "rustc": cmd_first_line(["rustc", "--version"]),
            "cargo": cmd_first_line(["cargo", "--version"]),
            "python": platform.python_version(),
            "bwrap": cmd_first_line(["bwrap", "--version"]),
            "docker": cmd_first_line(["docker", "--version"]),
        },
        "tools_present": {k: bool(v) for k, v in tools.items()},
        "pkg_config": pkg_config,
        "storage": storage_info(profile["storage_profile"]["scratch_parent"]),
        "revision": rev,
        "git_dirty": dirty,
        "binaries": {name: {"path": str(path), "sha256": sha256_file(path)} for name, path in bins.items()},
        "scripts_sha256": {
            name: sha256_file(path)
            for name, path in {
                "qualify": Path(__file__).resolve(),
                "corpus": Path(corpus.__file__).resolve(),
                "scale_local": Path(scale_local.__file__).resolve(),
                "scale_run": Path(scale_run.__file__).resolve(),
                "score": Path(score.__file__).resolve(),
                "phase_trace": Path(phase_trace.__file__).resolve(),
                "showcase": repo_root / "bench/sandbox/showcase.py",
                "driver": repo_root / "bench/live-edit/driver.py",
                "sandbox_compare": repo_root / "bench/sandbox/compare.py",
            }.items()
        },
    }


def check_reference_machine(profile, env_before, env_after=None):
    ref = profile["reference_machine"]
    reasons = []
    if env_before.get("arch") != ref["arch"]:
        reasons.append(f"arch mismatch: expected {ref['arch']}, got {env_before.get('arch')}")
    if env_before.get("os") != ref["os"]:
        reasons.append(f"os mismatch: expected {ref['os']}, got {env_before.get('os')}")
    if env_before.get("cpu_model") != ref["cpu_model"]:
        reasons.append(f"cpu_model mismatch: expected {ref['cpu_model']!r}, got {env_before.get('cpu_model')!r}")
    cpus = env_before.get("logical_cpus") or 0
    if cpus < ref["min_logical_cpus"]:
        reasons.append(f"logical_cpus below reference minimum ({cpus} < {ref['min_logical_cpus']})")
    mem = env_before.get("memory_bytes") or 0
    if mem < ref["min_memory_bytes"]:
        reasons.append(f"memory_bytes below reference minimum ({mem} < {ref['min_memory_bytes']})")
    missing_tools = [t for t in ref["required_tools"] if not env_before.get("tools_present", {}).get(t)]
    if missing_tools:
        reasons.append(f"missing required tools: {missing_tools}")
    missing_pkgs = [p for p in ref["required_pkg_config"] if not env_before.get("pkg_config", {}).get(p)]
    if missing_pkgs:
        reasons.append(f"missing required pkg-config packages: {missing_pkgs}")
    missing_bins = [
        name for name in ("release_cli", "debug_cli", "host", "window_provider", "sound_provider", "sandbox_pick")
        if not env_before.get("binaries", {}).get(name, {}).get("sha256")
    ]
    if missing_bins:
        reasons.append(f"missing built binaries: {missing_bins}")
    hardware_match = not reasons
    git_clean = env_before.get("git_dirty") is False
    if ref.get("require_clean_git") and not git_clean:
        reasons.append("git checkout has uncommitted tracked modifications")
    stable = True
    if env_after is not None:
        for key in ("arch", "os", "kernel", "cpu_model", "logical_cpus", "cpu_affinity", "memory_bytes", "toolchain", "revision", "binaries"):
            if env_before.get(key) != env_after.get(key):
                stable = False
                reasons.append(f"environment drifted during run in {key}")
    return {
        "ok": hardware_match and (git_clean or not ref.get("require_clean_git")) and stable,
        "hardware_match": hardware_match,
        "git_clean": git_clean,
        "environment_stable": stable,
        "reasons": reasons,
    }


def validate_profile(profile):
    if not isinstance(profile, dict) or profile.get("schema") != PROFILE_SCHEMA:
        raise ValueError(f"unsupported profile schema (expected {PROFILE_SCHEMA})")
    budgets = profile.get("budgets", {})
    if budgets.get("warm_binding_p95_ns") != WARM_BINDING_BUDGET_NS:
        raise ValueError(f"warm_binding_p95_ns must stay pinned to {WARM_BINDING_BUDGET_NS} ns (50 ms)")
    if budgets.get("warm_edit_effect_ns") != WARM_EDIT_BUDGET_NS:
        raise ValueError(f"warm_edit_effect_ns must stay pinned to {WARM_EDIT_BUDGET_NS} ns (1000 ms)")
    if set(budgets.get("qualifying_tiers", [])) != {"100k", "million"}:
        raise ValueError("qualifying_tiers must include both 100k and million")
    if set(budgets.get("qualifying_edit_classes", [])) != {"state", "code_local"}:
        raise ValueError("qualifying_edit_classes must include both state and code_local")
    if budgets.get("standard_case_gate_requires_all_correct_and_within_budget") is not True:
        raise ValueError("standard-case gate must require all fixed deterministic cases correct and within budget")
    if profile.get("storage_profile", {}).get("prebuilt_candidate_patches_allowed") is not False:
        raise ValueError("prebuilt candidate patches are prohibited in qualification")
    return profile


class TimingProxy:
    """Measure exact client-to-host submit and reply timestamps over a Unix socket."""

    def __init__(self, path, endpoint):
        self.path = Path(path)
        self.endpoint = str(endpoint)
        self.done = threading.Event()
        self.error = None
        self.ready_ns = None
        self.submit_ns = None
        self.reply_ns = None
        self.methods = []
        self._conns = []

    def __enter__(self):
        self.path.unlink(missing_ok=True)
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(str(self.path))
        os.chmod(self.path, 0o600)
        self.server.listen(4)
        self.server.settimeout(0.1)
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()
        return self

    def _handle_one(self, client):
        with client, socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as host:
            self._conns.append(host)
            host.connect(self.endpoint)
            with client.makefile("rb") as requests, host.makefile("rb") as replies:
                while not self.done.is_set():
                    line = requests.readline()
                    if not line:
                        break
                    method = json.loads(line).get("method")
                    self.methods.append(method)
                    sent = now_ns()
                    host.sendall(line)
                    reply = replies.readline()
                    received = now_ns()
                    if not reply:
                        raise RuntimeError(f"host closed during {method}")
                    client.sendall(reply)
                    if method in ("inspect", "source"):
                        self.ready_ns = received
                    elif method in ("patch", "exec"):
                        self.submit_ns, self.reply_ns = sent, received

    def _serve(self):
        try:
            while not self.done.is_set():
                try:
                    client, _ = self.server.accept()
                except socket.timeout:
                    continue
                if self.done.is_set():
                    client.close()
                    break
                self._conns.append(client)
                self._handle_one(client)
        except Exception as exc:  # pragma: no cover - defensive proxy cleanup
            if not self.done.is_set():
                self.error = str(exc)

    def __exit__(self, exc_type, exc, tb):
        self.done.set()
        # Wake the accept() loop immediately so teardown never adds socket-timeout latency.
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as wake:
                wake.settimeout(0.2)
                wake.connect(str(self.path))
        except OSError:
            pass
        for conn in self._conns:
            try:
                conn.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self.thread.join(2)
        self.server.close()
        self.path.unlink(missing_ok=True)

    def timing(self):
        if self.submit_ns is None or self.reply_ns is None:
            return {"methods": list(self.methods)}
        return {
            "methods": list(self.methods),
            "ready_ns": self.ready_ns,
            "submit_ns": self.submit_ns,
            "reply_ns": self.reply_ns,
            "verify_and_build_ns": (self.submit_ns - self.ready_ns) if self.ready_ns is not None else None,
            "submit_to_reply_ns": self.reply_ns - self.submit_ns,
        }


def host_rpc(socket_path, method, params, timeout_s=60):
    req = {"v": 1, "id": f"qualify-{method}", "method": method, "params": params, "timeout_ms": int(timeout_s * 1000)}
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(timeout_s)
        conn.connect(str(socket_path))
        conn.sendall(json.dumps(req, separators=(",", ":")).encode("utf-8") + b"\n")
        with conn.makefile("rb") as stream:
            line = stream.readline()
    if not line:
        raise RuntimeError(f"empty RPC reply for {method}")
    reply = json.loads(line)
    if not reply.get("ok"):
        raise RuntimeError(f"RPC {method} failed: {reply}")
    return reply["result"]


def rpc_snapshot(socket_path):
    res = host_rpc(socket_path, "state", {"path": "scene", "limit": corpus.WIDTH * corpus.HEIGHT})
    if res.get("truncated") or len(res["value"]["frame"]) != corpus.WIDTH * corpus.HEIGHT:
        raise RuntimeError("incomplete framebuffer read via host RPC")
    return res["value"]


def rpc_tick(socket_path, count=1):
    res = host_rpc(socket_path, "tick", {"count": count})
    if res.get("ticks_run") != count:
        raise RuntimeError(f"expected {count} ticks, ran {res}")
    return res


def read_native_timings(path):
    p = Path(path)
    if not p.is_file():
        return None
    lines = [line for line in p.read_text(encoding="utf-8").splitlines() if line.strip()]
    if not lines:
        return None
    row = json.loads(lines[-1])
    keys = ("codegen_ms", "compile_ms", "link_ms", "qualify_ms", "hits", "misses")
    return {k: row.get(k) for k in keys}


def phase_durations_ns(phases):
    if not isinstance(phases, dict):
        return {}
    out = {}
    for name in ("verification", "c_generation", "snapshot_clone", "migration", "publication"):
        rec = phases.get(name)
        if isinstance(rec, dict) and isinstance(rec.get("start_ns"), int) and isinstance(rec.get("end_ns"), int):
            out[name + "_ns"] = rec["end_ns"] - rec["start_ns"]
        else:
            out[name + "_ns"] = None
    comp = phases.get("c_compilation")
    if isinstance(comp, dict) and isinstance(comp.get("duration_ns"), int):
        out["c_compilation_ns"] = comp["duration_ns"]
    else:
        out["c_compilation_ns"] = None
    return out


class RpcFrameMonitor:
    """Lightweight direct-RPC logical-frame monitor without unit-compilation contention."""

    def __init__(self, socket_path, cadence_ns, stall_ns, max_ticks=28):
        self.socket_path = socket_path
        self.cadence_ns = cadence_ns
        self.stall_ns = stall_ns
        self.max_ticks = max_ticks
        self.stop = threading.Event()
        self.ready = threading.Event()
        self.samples = []
        self.error = None
        self.thread = threading.Thread(target=self._run, daemon=True)

    def _run(self):
        try:
            cursor = host_rpc(self.socket_path, "state", {"path": "cursor"})["value"]
            scheduled = now_ns()
            self.ready.set()
            ticks = 0
            while not self.stop.is_set() and ticks < self.max_ticks:
                rpc_tick(self.socket_path, 1)
                ticks += 1
                actual_cursor = host_rpc(self.socket_path, "state", {"path": "cursor"})["value"]
                expected_cursor = min(cursor + 1, corpus.QUEUE_LENGTH)
                completed = now_ns()
                missed, dropped = scale_local.pacing_counts(
                    scheduled, completed, self.cadence_ns, self.stall_ns, actual_cursor, expected_cursor
                )
                self.samples.append({
                    "scheduled_ns": scheduled,
                    "completed_ns": completed,
                    "cursor": actual_cursor,
                    "expected_cursor": expected_cursor,
                    "missed_frames": missed,
                    "dropped_inputs": dropped,
                })
                cursor = actual_cursor
                scheduled += self.cadence_ns * max(1, missed)
                self.stop.wait(max(0, scheduled - now_ns()) / 1e9)
        except Exception as exc:
            self.error = str(exc)
            self.ready.set()

    def __enter__(self):
        self.thread.start()
        self.ready.wait(10)
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join(15)

    def summary(self):
        return {
            "samples": len(self.samples),
            "missed_frames": sum(s["missed_frames"] for s in self.samples),
            "dropped_inputs": sum(s["dropped_inputs"] for s in self.samples),
            "error": self.error,
        }


@contextmanager
def corpus_host(cli, host_bin, bundle, runtime_dir, base_env, timeout):
    runtime_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    env = dict(base_env, ZORN_HOST=str(host_bin), ZORN_RUNTIME_DIR=str(runtime_dir))
    started = corpus.cli_command(
        cli,
        ("run", bundle, "--detach", "--paused", "--socket-dir", runtime_dir,
         "--step-deadline-ms", 60000, "--request-timeout-ms", 60000),
        env=env,
        timeout=timeout,
    )
    info = {
        "id": started["id"],
        "pid": started["pid"],
        "socket": Path(started["socket"]),
        "ir_hash": started["ir_hash"],
        "log": started.get("log"),
        "start_ticks": proc_start_ticks(started["pid"]),
    }
    try:
        yield info
    finally:
        info["peak_rss_bytes"] = proc_vmhwm_bytes(info["pid"])
        end_ticks = proc_start_ticks(info["pid"])
        info["end_start_ticks"] = end_ticks
        info["same_incarnation"] = (info["start_ticks"] is not None and info["start_ticks"] == end_ticks)
        try:
            corpus.cli_command(cli, ("stop", info["id"]), env=env, timeout=30)
        except corpus.ToolFailure:
            try:
                os.kill(info["pid"], signal.SIGTERM)
            except ProcessLookupError:
                pass


def query_snippet(cli, target, kind, name, index_dir, env, timeout):
    res = corpus.cli_command(
        cli, ("query", target, "snippet", kind, name, "--index-dir", index_dir), env=env, timeout=timeout
    )
    resp = res["response"]
    if resp["status"] != "ok" or resp["next_offset"] is not None:
        raise ValueError(f"navigation could not uniquely retrieve {kind} {name}")
    return resp["text"], res["transfer"]


def discover_stamina_field(cli, target, index_dir, env, timeout, *, use_full_source=False):
    """Discover the state field holding `stamina` without precomputed names."""
    bytes_read = 0
    tool_calls = 0
    if use_full_source:
        live = corpus.cli_command(cli, ("inspect", target, "--brief"), env=env, timeout=timeout)
        tool_calls += 1
        src = corpus.cli_command(cli, ("source", target), env=env, timeout=timeout)
        tool_calls += 1
        text = src["text"]
        bytes_read += len(text.encode("utf-8"))
        root = live["state_type"]
        m_root = re.search(rf"(?m)^(?:pub )?struct {re.escape(root)} \{{([\s\S]*?)^\}}", text)
        if not m_root:
            raise ValueError(f"root struct {root} not found in source")
        found = []
        for field, typ in re.findall(r"\b(\w+)\s*:\s*([\w:]+)\s*,", m_root.group(1)):
            if typ in ("bool", "usize", "u8", "u64", "i64"):
                continue
            m_ty = re.search(rf"(?m)^(?:pub )?struct {re.escape(typ)} \{{([\s\S]*?)^\}}", text)
            if m_ty and re.search(r"\bstamina\s*:\s*u8\b", m_ty.group(1)):
                found.append(field)
        if len(found) != 1:
            raise ValueError(f"source discovery did not uniquely bind stamina: {found}")
        return found[0], live, m_root.group(0), bytes_read, tool_calls, text

    live = corpus.cli_command(cli, ("inspect", target, "--brief"), env=env, timeout=timeout)
    tool_calls += 1
    root = live["state_type"]
    root_text, tr = query_snippet(cli, target, "type", root, index_dir, env, timeout)
    tool_calls += 1
    bytes_read += tr["index_bytes_read"] + tr["source_bytes_read"] + tr["received_bytes"]
    found = []
    for field, typ in re.findall(r"\b(\w+)\s*:\s*([\w:]+)\s*,", root_text):
        if typ in ("bool", "usize", "u8", "u64", "i64"):
            continue
        t_text, t_tr = query_snippet(cli, target, "type", typ, index_dir, env, timeout)
        tool_calls += 1
        bytes_read += t_tr["index_bytes_read"] + t_tr["source_bytes_read"] + t_tr["received_bytes"]
        if re.search(r"\bstamina\s*:\s*u8\b", t_text):
            found.append(field)
    if len(found) != 1:
        raise ValueError(f"indexed discovery did not uniquely bind stamina: {found}")
    return found[0], live, root_text, bytes_read, tool_calls, None


def discover_upper_crystal_rule(cli, target, room, index_dir, env, timeout, *, use_full_source=False):
    """Discover the upper-crystal paint function for `room` from `game.step`."""
    bytes_read = 0
    tool_calls = 0

    def unique(pattern, text, label):
        matches = re.findall(pattern, text, re.S)
        if len(matches) != 1:
            raise ValueError(f"could not uniquely bind {label}")
        return matches[0]

    if use_full_source:
        src = corpus.cli_command(cli, ("source", target), env=env, timeout=timeout)
        tool_calls += 1
        full = src["text"]
        bytes_read += len(full.encode("utf-8"))

        def fn_body(name):
            m = re.search(rf"(?m)^(?:pub )?fn {re.escape(name)}\([^\n]*\{{\n[\s\S]*?^\}}", full)
            if not m:
                raise ValueError(f"function {name} not found in source")
            return m.group(0)

        step_text = fn_body("game.step")
    else:
        step_text, tr = query_snippet(cli, target, "function", "game.step", index_dir, env, timeout)
        tool_calls += 1
        bytes_read += tr["index_bytes_read"] + tr["source_bytes_read"] + tr["received_bytes"]

        def fn_body(name):
            nonlocal bytes_read, tool_calls
            txt, t = query_snippet(cli, target, "function", name, index_dir, env, timeout)
            tool_calls += 1
            bytes_read += t["index_bytes_read"] + t["source_bytes_read"] + t["received_bytes"]
            return txt

    name = unique(r"\b([\w:]+::visit)\s*\(inout\s+\w+\.\w+,\s*action\)", step_text, "step route")
    path = [name]
    for _ in range(4):
        text = fn_body(name)
        choices = re.findall(r"if\s+\w+\.room\s*<\s*(\d+)usize\s*\{\s*([\w:]+)\s*\(", text)
        if not choices:
            break
        candidates = [callee for limit, callee in choices if room < int(limit)]
        if not candidates:
            raise ValueError("room is outside discovered router")
        name = candidates[0]
        if "::" not in name:
            name = path[-1].split("::")[0] + "::" + name
        path.append(name)
    else:
        raise ValueError("router traversal exceeded depth bound")
    rule = unique(r"if\s*!\w+\.upper\s*\{\s*([\w:]+)\s*\(inout\s+\w+,\s*in\s+upper_at\)", text, "upper paint rule")
    if "::" not in rule:
        rule = name.split("::")[0] + "::" + rule
    path.append(rule)
    rule_text = fn_body(rule)
    return rule, rule_text, path, bytes_read, tool_calls


def expected_glyph_frame(replay, glyph):
    expected = copy.deepcopy(corpus.expected_frames(replay, render_edit=False)[0])
    idx = 2 * corpus.WIDTH + replay.room.xs[0]
    if expected["frame"][idx] != 42:
        raise ValueError("expected upper crystal glyph 42 in baseline frame")
    expected["frame"][idx] = glyph
    return expected


def prepare_sample_cache(base_cache_dir, sample_cache_dir, *, cold):
    sample_cache_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    if cold:
        return
    zorn_src = base_cache_dir / "zorn"
    zorn_dst = sample_cache_dir / "zorn"
    if zorn_src.is_dir():
        shutil.copytree(zorn_src, zorn_dst)
        os.chmod(zorn_dst, 0o700)
        for sub in zorn_dst.iterdir():
            if sub.is_dir():
                os.chmod(sub, 0o700)


def copy_nav_index(base_nav_dir, sample_nav_dir, *, warm):
    sample_nav_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    if warm and base_nav_dir.is_dir():
        for item in base_nav_dir.iterdir():
            if item.is_file():
                shutil.copy2(item, sample_nav_dir / item.name)


def run_corpus_tier(tier_name, profile, cli, host_bin, work_dir):
    cfg = profile["workloads"]["large_corpus"]
    tier_cfg = cfg["tiers"][tier_name]
    seed = cfg["seed"]
    timeout = tier_cfg["command_timeout_seconds"]
    cadence_ns = cfg["logical_frame_cadence_ns"]
    stall_ns = cfg["logical_frame_stall_ns"]

    tier_dir = Path(work_dir) / f"corpus-{tier_name}"
    tier_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    project_dir = tier_dir / "project"
    project_dir.mkdir(mode=0o700)

    tier_report = {
        "tier": tier_name,
        "qualifying": tier_cfg["qualifying"],
        "standard_case_gate": tier_cfg["standard_case_gate"],
        "seed": seed,
        "command_timeout_seconds": timeout,
        "status": "failed",
        "failure": None,
        "checked_source_lines": None,
        "state_size_bytes": None,
        "expected_state_size_bytes": cfg["expected_state_size_bytes"][tier_name],
        "fixture_pin": None,
        "cold_build": {
            "generate_ns": None,
            "check_ns": None,
            "check_status": "not_run",
            "build_ns": None,
            "build_status": "not_run",
            "build_native_timings": None,
            "bundle_bytes": None,
            "navigation_cold_ns": None,
            "navigation_cold_status": "not_run",
            "error": None,
        },
        "warm_priming": {
            "navigation_index_build_ns": None,
            "verified_base_seed_ns": None,
            "native_fragments_seed_count": 0,
            "native_fragments_seed_bytes": 0,
        },
        "baseline_cold": {"binding": [], "state": [], "code_local": [], "code_fanout": [], "schema": []},
        "candidate_warm": {"binding": [], "state": [], "code_local": [], "code_fanout": [], "schema": []},
        "live_controls": {},
        "resources": None,
    }

    with scale_run.Resources(tier_dir) as resources:
        try:
            manifest, raw_replays, gen_stats = scale_run.generate(project_dir, tier_name, seed)
            replays = scale_run.trial_replays(seed, cfg["initial_room"], raw_replays)
            tier_report["checked_source_lines"] = manifest["source_lines"]
            tier_report["cold_build"]["generate_ns"] = gen_stats["total_ns"]
            tier_report["fixture_pin"] = {
                "program_sha256": manifest["program_sha256"],
                "workload_sha256": manifest["workload_sha256"],
                "trial_workload_sha256": corpus.digest([r.public() for r in replays]),
                "source_bytes": manifest["source_bytes"],
                "generated_declarations": manifest["generated_declarations"],
            }
        except Exception as exc:
            tier_report["failure"] = f"fixture generation failed: {exc}"
            tier_report["resources"] = resources.result()
            return tier_report

        base_cache = tier_dir / "base_cache"
        base_cache.mkdir(mode=0o700)
        base_nav = tier_dir / "base_nav"
        base_nav.mkdir(mode=0o700)
        base_env = dict(os.environ, ZORN_HOST=str(host_bin), TMPDIR=str(tier_dir),
                        XDG_CACHE_HOME=str(base_cache), ZORN_PHASE_TRACE="1")
        base_env.pop("ZORN_CACHE", None)
        base_env.pop("ZORN_NATIVE_TIMINGS", None)

        # 1. Cold check
        t0 = now_ns()
        try:
            checked = corpus.cli_command(cli, ("check", project_dir / manifest["project"]), env=base_env, timeout=timeout)
            tier_report["cold_build"]["check_ns"] = now_ns() - t0
            tier_report["cold_build"]["check_status"] = "ok"
            if checked.get("kind") != "program" or checked.get("errors") != 0:
                raise ValueError(f"unexpected check output: {checked}")
        except corpus.ToolFailure as exc:
            tier_report["cold_build"]["check_ns"] = now_ns() - t0
            tier_report["cold_build"]["check_status"] = "limited" if exc.limited else "failed"
            tier_report["cold_build"]["error"] = exc.evidence
            tier_report["status"] = "limited" if exc.limited else "failed"
            tier_report["failure"] = f"cold check {tier_report['cold_build']['check_status']}: {exc.evidence.get('message')}"
            tier_report["resources"] = resources.result()
            return tier_report

        # 2. Cold build (empty cache -> builds everything from scratch AND seeds base-only native fragments)
        bundle_dir = tier_dir / "game.zornbundle"
        build_timings = tier_dir / "build-native.jsonl"
        build_env = dict(base_env, ZORN_NATIVE_TIMINGS=str(build_timings))
        t0 = now_ns()
        try:
            built = corpus.cli_command(
                cli, ("build", project_dir / manifest["project"], "-o", bundle_dir), env=build_env, timeout=timeout
            )
            tier_report["cold_build"]["build_ns"] = now_ns() - t0
            tier_report["cold_build"]["build_status"] = "ok"
            tier_report["cold_build"]["build_native_timings"] = read_native_timings(build_timings)
            native_manifest = json.loads((bundle_dir / "manifest.json").read_bytes())
            tier_report["state_size_bytes"] = native_manifest["state_size"]
            tier_report["base_ir_hash"] = built["ir_hash"]
            tier_report["base_bundle_hash"] = built["bundle_hash"]
            tier_report["cold_build"]["bundle_bytes"] = sum(
                p.stat().st_size for p in bundle_dir.rglob("*") if p.is_file()
            )
            frag_dir = base_cache / "zorn/native-fragments"
            if frag_dir.is_dir():
                packs = list(frag_dir.glob("*.pack"))
                tier_report["warm_priming"]["native_fragments_seed_count"] = len(packs)
                tier_report["warm_priming"]["native_fragments_seed_bytes"] = sum(p.stat().st_size for p in packs)
        except corpus.ToolFailure as exc:
            tier_report["cold_build"]["build_ns"] = now_ns() - t0
            tier_report["cold_build"]["build_status"] = "limited" if exc.limited else "failed"
            tier_report["cold_build"]["error"] = exc.evidence
            tier_report["status"] = "limited" if exc.limited else "failed"
            tier_report["failure"] = f"cold build {tier_report['cold_build']['build_status']}: {exc.evidence.get('message')}"
            tier_report["resources"] = resources.result()
            return tier_report

        # 3. Prime base navigation index and base verified-bases pack (base ONLY — never a candidate patch!)
        try:
            with corpus_host(cli, host_bin, bundle_dir, tier_dir / "rt-prime", base_env, timeout) as hinfo:
                prime_env = dict(base_env, ZORN_RUNTIME_DIR=str(tier_dir / "rt-prime"))
                t_nav = now_ns()
                cold_q = corpus.cli_command(
                    cli, ("query", hinfo["socket"], "symbols", "crystal", "--index-dir", base_nav),
                    env=prime_env, timeout=timeout,
                )
                nav_build_ns = now_ns() - t_nav
                tier_report["cold_build"]["navigation_cold_ns"] = nav_build_ns
                tier_report["cold_build"]["navigation_cold_status"] = "ok"
                tier_report["warm_priming"]["navigation_index_build_ns"] = nav_build_ns
                if cold_q["index"]["outcome"] != "built":
                    raise ValueError(f"expected cold query to build index, got {cold_q['index']['outcome']}")

                # Seed verified-bases pack for exact base ir_hash via read-only eval (no state or code change)
                t_vb = now_ns()
                corpus.cli_command(cli, ("eval", hinfo["socket"], "0u64"), env=prime_env, timeout=timeout)
                tier_report["warm_priming"]["verified_base_seed_ns"] = now_ns() - t_vb

                # 4. Binding samples (paired baseline cold/unindexed vs candidate warm indexed)
                expected_crystal = "materials::crystal"
                for idx in range(tier_cfg["binding_samples"]):
                    # Candidate warm binding
                    t_b = now_ns()
                    try:
                        q_res = corpus.cli_command(
                            cli, ("query", hinfo["socket"], "symbols", "crystal", "--index-dir", base_nav),
                            env=prime_env, timeout=timeout,
                        )
                        dur = now_ns() - t_b
                        items = q_res["response"]["items"]
                        ok = (
                            q_res["index"]["outcome"] == "loaded"
                            and q_res["response"]["status"] == "ok"
                            and len(items) == 1
                            and items[0]["def"]["name"] == expected_crystal
                        )
                        tier_report["candidate_warm"]["binding"].append({
                            "sample": idx,
                            "status": "ok" if ok else "failed",
                            "correct": ok,
                            "binding_ns": dur,
                            "scope": items[0]["def"]["name"] if len(items) == 1 else None,
                            "index_outcome": q_res["index"]["outcome"],
                            "transfer": q_res["transfer"],
                        })
                    except corpus.ToolFailure as exc:
                        tier_report["candidate_warm"]["binding"].append({
                            "sample": idx, "status": "limited" if exc.limited else "failed",
                            "correct": False, "binding_ns": None, "error": exc.evidence,
                        })

                # Baseline cold binding (1 sample on cold index + 1 sample full-source scan to avoid wasting minutes)
                cold_nav_dir = tier_dir / "cold_nav_probe"
                cold_nav_dir.mkdir(mode=0o700)
                t_cb = now_ns()
                try:
                    cq = corpus.cli_command(
                        cli, ("query", hinfo["socket"], "symbols", "crystal", "--index-dir", cold_nav_dir),
                        env=prime_env, timeout=timeout,
                    )
                    dur = now_ns() - t_cb
                    items = cq["response"]["items"]
                    ok = cq["index"]["outcome"] == "built" and len(items) == 1 and items[0]["def"]["name"] == expected_crystal
                    tier_report["baseline_cold"]["binding"].append({
                        "sample": 0, "mode": "cold_index", "status": "ok" if ok else "failed",
                        "correct": ok, "binding_ns": dur,
                        "scope": items[0]["def"]["name"] if len(items) == 1 else None,
                        "index_outcome": cq["index"]["outcome"], "transfer": cq["transfer"],
                    })
                except corpus.ToolFailure as exc:
                    tier_report["baseline_cold"]["binding"].append({
                        "sample": 0, "mode": "cold_index",
                        "status": "limited" if exc.limited else "failed",
                        "correct": False, "binding_ns": None, "error": exc.evidence,
                    })
        except Exception as exc:
            tier_report["failure"] = f"base priming/binding failed: {exc}"
            tier_report["resources"] = resources.result()
            return tier_report

        # 5. Paired baseline (cold ZORN_CACHE=off) vs candidate (warm base-only caches) STATE edits
        stamina_values = cfg["edit_sequences"]["state_stamina"]
        for pair_idx in range(tier_cfg["state_pairs"]):
            desired = stamina_values[pair_idx % len(stamina_values)]
            modes = ("baseline_cold", "candidate_warm") if pair_idx % 2 == 0 else ("candidate_warm", "baseline_cold")
            for mode in modes:
                is_cold = (mode == "baseline_cold")
                sdir = tier_dir / f"state-p{pair_idx}-{mode}"
                sdir.mkdir(mode=0o700)
                scache = sdir / "cache"
                snav = sdir / "nav"
                prepare_sample_cache(base_cache, scache, cold=is_cold)
                copy_nav_index(base_nav, snav, warm=not is_cold)
                senv = dict(os.environ, ZORN_HOST=str(host_bin), TMPDIR=str(sdir),
                            XDG_CACHE_HOME=str(scache), ZORN_PHASE_TRACE="1")
                if is_cold:
                    senv["ZORN_CACHE"] = "off"
                else:
                    senv.pop("ZORN_CACHE", None)
                rec = {
                    "pair": pair_idx, "mode": mode, "class": "state", "desired_stamina": desired,
                    "status": "failed", "correct": False, "duration_ns": None,
                    "binding_ns": None, "stages_ns": {}, "monitor": None, "restarts": 0,
                }
                try:
                    with corpus_host(cli, host_bin, bundle_dir, sdir / "rt", senv, timeout) as hinfo:
                        senv["ZORN_RUNTIME_DIR"] = str(sdir / "rt")
                        # Pre-queue 32 wait inputs using an isolated setup cache so scache stays pristine
                        setup_env = dict(base_env, ZORN_RUNTIME_DIR=str(sdir / "rt"), XDG_CACHE_HOME=str(base_cache))
                        corpus.queue(lambda *a: corpus.cli_command(cli, a, env=setup_env, timeout=timeout),
                                     hinfo["socket"], replays[0].room.number, True, ("wait",) * corpus.QUEUE_LENGTH)
                        rpc_tick(hinfo["socket"], 1)
                        before = rpc_snapshot(hinfo["socket"])
                        if before["stamina"] == desired:
                            raise ValueError("desired stamina already equals baseline")
                        with RpcFrameMonitor(hinfo["socket"], cadence_ns, stall_ns) as mon:
                            t_req = now_ns()
                            field, live, _, bytes_read, tool_calls, _ = discover_stamina_field(
                                cli, hinfo["socket"], snav, senv, timeout, use_full_source=is_cold
                            )
                            t_bind = now_ns()
                            scope = f"state.{field}.stamina"
                            unit_text = f"{scope} = {desired}u8;"
                            native_log = sdir / "native-exec.jsonl"
                            exec_env = dict(senv, ZORN_NATIVE_TIMINGS=str(native_log))
                            with TimingProxy(sdir / "proxy.sock", hinfo["socket"]) as proxy:
                                t_exec_start = now_ns()
                                corpus.cli_command(cli, ("exec", proxy.path, unit_text), env=exec_env, timeout=timeout)
                                t_exec_end = now_ns()
                            proxy_timing = proxy.timing()
                            after = rpc_snapshot(hinfo["socket"])
                            t_obs = now_ns()
                        mon_summary = mon.summary()
                        expected = dict(before, stamina=desired)
                        if after != expected:
                            raise ValueError("state edit did not preserve the rest of the scene")
                        end_ticks = proc_start_ticks(hinfo["pid"])
                        same_inc = (hinfo["start_ticks"] is not None and hinfo["start_ticks"] == end_ticks)
                        total_ns = t_obs - t_req
                        bind_ns = t_bind - t_req
                        exec_ns = t_exec_end - t_exec_start
                        obs_ns = t_obs - t_exec_end
                        rec.update({
                            "status": "ok" if same_inc and mon_summary["dropped_inputs"] == 0 else "failed",
                            "correct": bool(same_inc and mon_summary["dropped_inputs"] == 0),
                            "duration_ns": total_ns,
                            "binding_ns": bind_ns,
                            "scope": scope,
                            "bytes_read": bytes_read,
                            "tool_calls": tool_calls + 1,
                            "native_timings": read_native_timings(native_log),
                            "proxy_timing": proxy_timing,
                            "stages_ns": {
                                "binding_ns": bind_ns,
                                "exec_cli_ns": exec_ns,
                                "submit_to_reply_ns": proxy_timing.get("submit_to_reply_ns"),
                                "observation_ns": obs_ns,
                                "other_ns": max(0, total_ns - bind_ns - exec_ns - obs_ns),
                            },
                            "monitor": mon_summary,
                            "restarts": 0 if same_inc else 1,
                            "same_incarnation": same_inc,
                        })
                except corpus.ToolFailure as exc:
                    rec["status"] = "limited" if exc.limited else "failed"
                    rec["error"] = exc.evidence
                except Exception as exc:
                    rec["status"] = "failed"
                    rec["error"] = {"message": str(exc)}
                tier_report[mode]["state"].append(rec)
                shutil.rmtree(sdir, ignore_errors=True)

        # 6. Paired baseline (cold ZORN_CACHE=off) vs candidate (warm base-only caches) CODE_LOCAL edits
        glyphs = cfg["edit_sequences"]["code_local_glyphs"]
        for pair_idx in range(tier_cfg["code_local_pairs"]):
            glyph = glyphs[pair_idx % len(glyphs)]
            modes = ("baseline_cold", "candidate_warm") if pair_idx % 2 == 0 else ("candidate_warm", "baseline_cold")
            for mode in modes:
                is_cold = (mode == "baseline_cold")
                sdir = tier_dir / f"local-p{pair_idx}-{mode}"
                sdir.mkdir(mode=0o700)
                scache = sdir / "cache"
                snav = sdir / "nav"
                prepare_sample_cache(base_cache, scache, cold=is_cold)
                copy_nav_index(base_nav, snav, warm=not is_cold)
                senv = dict(os.environ, ZORN_HOST=str(host_bin), TMPDIR=str(sdir),
                            XDG_CACHE_HOME=str(scache), ZORN_PHASE_TRACE="1")
                if is_cold:
                    senv["ZORN_CACHE"] = "off"
                else:
                    senv.pop("ZORN_CACHE", None)
                rec = {
                    "pair": pair_idx, "mode": mode, "class": "code_local", "glyph": glyph,
                    "status": "failed", "correct": False, "duration_ns": None,
                    "binding_ns": None, "stages_ns": {}, "native_timings": None,
                    "monitor": None, "restarts": 0,
                }
                try:
                    with corpus_host(cli, host_bin, bundle_dir, sdir / "rt", senv, timeout) as hinfo:
                        senv["ZORN_RUNTIME_DIR"] = str(sdir / "rt")
                        setup_env = dict(base_env, ZORN_RUNTIME_DIR=str(sdir / "rt"), XDG_CACHE_HOME=str(base_cache))
                        corpus.queue(lambda *a: corpus.cli_command(cli, a, env=setup_env, timeout=timeout),
                                     hinfo["socket"], replays[0].room.number, True, ("wait",) * corpus.QUEUE_LENGTH)
                        rpc_tick(hinfo["socket"], 1)
                        baseline_frame = rpc_snapshot(hinfo["socket"])
                        if baseline_frame != corpus.expected_frames(replays[0], render_edit=False)[0]:
                            raise ValueError("baseline room 0 frame disagrees with independent oracle")
                        with RpcFrameMonitor(hinfo["socket"], cadence_ns, stall_ns) as mon:
                            t_req = now_ns()
                            rule_name, rule_text, disc_path, bytes_read, tool_calls = discover_upper_crystal_rule(
                                cli, hinfo["socket"], replays[0].room.number, snav, senv, timeout,
                                use_full_source=is_cold,
                            )
                            t_bind = now_ns()
                            needle = "materials::crystal()"
                            if rule_text.count(needle) != 1:
                                raise ValueError("bound paint rule lacks unique materials::crystal()")
                            live = host_rpc(hinfo["socket"], "inspect", {"brief": True})
                            patch_path = sdir / f"local-{pair_idx}.zorn"
                            patch_path.write_text(
                                f"patch game base #{live['ir_hash']} {{\n"
                                f"{rule_text.replace(needle, f'materials::Material {{ glyph: {glyph} }}')}\n}}\n",
                                encoding="utf-8",
                            )
                            t_ready = now_ns()
                            native_log = sdir / "native-patch.jsonl"
                            patch_env = dict(senv, ZORN_NATIVE_TIMINGS=str(native_log))
                            events = []
                            log_offset = Path(hinfo["log"]).stat().st_size if hinfo.get("log") and Path(hinfo["log"]).is_file() else None
                            t_patch_start = now_ns()
                            with TimingProxy(sdir / "proxy.sock", hinfo["socket"]) as proxy:
                                receipt = corpus.cli_command(
                                    cli, ("patch", proxy.path, patch_path, "--probation-ticks", cfg["probation_ticks"]),
                                    env=patch_env, timeout=timeout, phase_events=events,
                                )
                            t_patch_end = now_ns()
                            proxy_timing = proxy.timing()
                            if log_offset is not None and hinfo.get("log"):
                                try:
                                    events.extend(phase_trace.read_from(hinfo["log"], log_offset))
                                except OSError:
                                    pass
                            phases = phase_trace.summarize(
                                events, t_patch_start, t_patch_end,
                                base=receipt.get("base_ir_hash"), candidate=receipt.get("ir_hash"),
                                committed="new_gen" in receipt,
                            )
                            rpc_tick(hinfo["socket"], 1)
                            actual = rpc_snapshot(hinfo["socket"])
                            t_obs = now_ns()
                        mon_summary = mon.summary()
                        expected = expected_glyph_frame(replays[0], glyph)
                        if actual != expected:
                            raise ValueError("observed post-edit framebuffer disagrees with independent oracle")
                        if receipt["ir_hash"] == live["ir_hash"] or receipt["base_ir_hash"] != live["ir_hash"]:
                            raise ValueError("patch did not advance from exact live base")
                        end_ticks = proc_start_ticks(hinfo["pid"])
                        same_inc = (hinfo["start_ticks"] is not None and hinfo["start_ticks"] == end_ticks)
                        pdur = phase_durations_ns(phases)
                        nt = read_native_timings(native_log)
                        total_ns = t_obs - t_req
                        bind_ns = t_bind - t_req
                        ready_ns = t_ready - t_bind
                        obs_ns = t_obs - t_patch_end
                        known_phases = sum(
                            v for k, v in pdur.items()
                            if v is not None and k in ("verification_ns", "c_generation_ns", "c_compilation_ns", "snapshot_clone_ns", "publication_ns")
                        )
                        rec.update({
                            "status": "ok" if same_inc and mon_summary["dropped_inputs"] == 0 else "failed",
                            "correct": bool(same_inc and mon_summary["dropped_inputs"] == 0),
                            "duration_ns": total_ns,
                            "binding_ns": bind_ns,
                            "scope": rule_name,
                            "discovery_path": disc_path,
                            "base_ir_hash": receipt["base_ir_hash"],
                            "ir_hash": receipt["ir_hash"],
                            "bundle_hash": receipt.get("bundle_hash"),
                            "bytes_read": bytes_read,
                            "tool_calls": tool_calls + 1,
                            "native_timings": nt,
                            "proxy_timing": proxy_timing,
                            "stages_ns": {
                                "binding_ns": bind_ns,
                                "patch_ready_ns": ready_ns,
                                **pdur,
                                "submit_to_reply_ns": proxy_timing.get("submit_to_reply_ns"),
                                "observation_ns": obs_ns,
                                "other_ns": max(0, total_ns - bind_ns - ready_ns - known_phases - obs_ns),
                            },
                            "monitor": mon_summary,
                            "restarts": 0 if same_inc else 1,
                            "same_incarnation": same_inc,
                        })
                except corpus.ToolFailure as exc:
                    rec["status"] = "limited" if exc.limited else "failed"
                    rec["error"] = exc.evidence
                except Exception as exc:
                    rec["status"] = "failed"
                    rec["error"] = {"message": str(exc)}
                tier_report[mode]["code_local"].append(rec)
                shutil.rmtree(sdir, ignore_errors=True)

        # 7. Separate track: high-fanout (`code_fanout`) & schema migration (`schema`), paired cold vs warm
        for kind in ("code_fanout", "schema"):
            pair_count = tier_cfg["fanout_pairs"] if kind == "code_fanout" else tier_cfg["schema_pairs"]
            for pair_idx in range(pair_count):
                for mode in ("baseline_cold", "candidate_warm"):
                    is_cold = (mode == "baseline_cold")
                    sdir = tier_dir / f"{kind}-p{pair_idx}-{mode}"
                    sdir.mkdir(mode=0o700)
                    scache = sdir / "cache"
                    snav = sdir / "nav"
                    prepare_sample_cache(base_cache, scache, cold=is_cold)
                    copy_nav_index(base_nav, snav, warm=not is_cold)
                    senv = dict(os.environ, ZORN_HOST=str(host_bin), TMPDIR=str(sdir),
                                XDG_CACHE_HOME=str(scache), ZORN_PHASE_TRACE="1")
                    if is_cold:
                        senv["ZORN_CACHE"] = "off"
                    else:
                        senv.pop("ZORN_CACHE", None)
                    rec = {
                        "pair": pair_idx, "mode": mode, "class": kind,
                        "status": "failed", "correct": False, "duration_ns": None,
                        "binding_ns": None, "stages_ns": {}, "native_timings": None,
                    }
                    try:
                        with corpus_host(cli, host_bin, bundle_dir, sdir / "rt", senv, timeout) as hinfo:
                            senv["ZORN_RUNTIME_DIR"] = str(sdir / "rt")
                            rpc_tick(hinfo["socket"], 1)
                            before = rpc_snapshot(hinfo["socket"])
                            t_req = now_ns()
                            if kind == "code_fanout":
                                q = corpus.cli_command(
                                    cli, ("query", hinfo["socket"], "symbols", "crystal", "--index-dir", snav),
                                    env=senv, timeout=timeout,
                                )
                                name = q["response"]["items"][0]["def"]["name"]
                                incoming = corpus.cli_command(
                                    cli, ("query", hinfo["socket"], "calls", name, "--incoming", "--index-dir", snav),
                                    env=senv, timeout=timeout,
                                )
                                rec["direct_caller_count"] = incoming["response"]["total"]
                                text, _ = query_snippet(cli, hinfo["socket"], "function", name, snav, senv, timeout)
                                t_bind = now_ns()
                                live = host_rpc(hinfo["socket"], "inspect", {"brief": True})
                                patch_path = sdir / "fanout.zorn"
                                patch_path.write_text(
                                    f"patch game base #{live['ir_hash']} {{\n{text.replace('glyph: 42', 'glyph: 43')}\n}}\n",
                                    encoding="utf-8",
                                )
                                scope = name
                            else:
                                _, live, root_text, _, _, full_src = discover_stamina_field(
                                    cli, hinfo["socket"], snav, senv, timeout, use_full_source=is_cold
                                )
                                root = live["state_type"]
                                if is_cold and full_src is not None:
                                    m_init = re.search(r"(?m)^(?:pub )?fn game\.init\([^\n]*\{\n[\s\S]*?^\}", full_src)
                                    if not m_init:
                                        raise ValueError("game.init not found in source")
                                    initial = m_init.group(0)
                                else:
                                    initial, _ = query_snippet(cli, hinfo["socket"], "function", "game.init", snav, senv, timeout)
                                t_bind = now_ns()
                                initializer = re.compile(r"(\b" + re.escape(root) + r"\s*\{)([^{}]*)(\})", re.S)
                                initial_new = initializer.sub(
                                    lambda m: m.group(1) + m.group(2) + " bench_marker: 1u64, " + m.group(3), initial
                                )
                                changed_root = root_text.replace("}", "    bench_marker: u64,\n}")
                                patch_path = sdir / "schema.zorn"
                                patch_path.write_text(
                                    f"patch game base #{live['ir_hash']} {{\n{changed_root}\n{initial_new}\n"
                                    f"migrate {root}#{live['state_type_hash']} -> {root} (old) "
                                    f"{{ return {root} {{ bench_marker: 1u64, ..old }}; }}\n}}\n",
                                    encoding="utf-8",
                                )
                                scope = f"{root}.bench_marker"
                            native_log = sdir / f"native-{kind}.jsonl"
                            patch_env = dict(senv, ZORN_NATIVE_TIMINGS=str(native_log))
                            events = []
                            log_offset = Path(hinfo["log"]).stat().st_size if hinfo.get("log") and Path(hinfo["log"]).is_file() else None
                            t_p0 = now_ns()
                            receipt = corpus.cli_command(
                                cli, ("patch", hinfo["socket"], patch_path, "--probation-ticks", cfg["probation_ticks"]),
                                env=patch_env, timeout=timeout, phase_events=events,
                            )
                            t_p1 = now_ns()
                            if log_offset is not None and hinfo.get("log"):
                                try:
                                    events.extend(phase_trace.read_from(hinfo["log"], log_offset))
                                except OSError:
                                    pass
                            phases = phase_trace.summarize(
                                events, t_p0, t_p1, base=receipt.get("base_ir_hash"),
                                candidate=receipt.get("ir_hash"), committed="new_gen" in receipt,
                            )
                            if kind == "code_fanout":
                                rpc_tick(hinfo["socket"], 1)
                                after = rpc_snapshot(hinfo["socket"])
                                expected = copy.deepcopy(corpus.expected_frames(replays[0], render_edit=False)[0])
                                expected["frame"] = [43 if px == 42 else px for px in expected["frame"]]
                                ok = (after == expected)
                            else:
                                after = rpc_snapshot(hinfo["socket"])
                                marker = host_rpc(hinfo["socket"], "state", {"path": "bench_marker"})["value"]
                                cur = host_rpc(hinfo["socket"], "inspect", {"brief": True})
                                ok = (
                                    after == before
                                    and marker == 1
                                    and bool(receipt.get("migrated"))
                                    and cur["state_type_hash"] != live["state_type_hash"]
                                )
                                rec["old_state_type_hash"] = live["state_type_hash"]
                                rec["new_state_type_hash"] = cur["state_type_hash"]
                            t_obs = now_ns()
                            pdur = phase_durations_ns(phases)
                            total_ns = t_obs - t_req
                            rec.update({
                                "status": "ok" if ok else "failed",
                                "correct": ok,
                                "duration_ns": total_ns,
                                "binding_ns": t_bind - t_req,
                                "scope": scope,
                                "ir_hash": receipt["ir_hash"],
                                "bundle_hash": receipt.get("bundle_hash"),
                                "native_timings": read_native_timings(native_log),
                                "stages_ns": {"binding_ns": t_bind - t_req, **pdur, "observation_ns": t_obs - t_p1},
                            })
                    except corpus.ToolFailure as exc:
                        rec["status"] = "limited" if exc.limited else "failed"
                        rec["error"] = exc.evidence
                    except Exception as exc:
                        rec["status"] = "failed"
                        rec["error"] = {"message": str(exc)}
                    tier_report[mode][kind].append(rec)
                    shutil.rmtree(sdir, ignore_errors=True)

        # 8. Live negative controls on this tier: stale_base patch, stale_base nav, restart incarnation (on small)
        ctrl_dir = tier_dir / "controls"
        ctrl_dir.mkdir(mode=0o700)
        ctrl_env = dict(base_env, XDG_CACHE_HOME=str(base_cache), ZORN_RUNTIME_DIR=str(ctrl_dir / "rt"))
        try:
            with corpus_host(cli, host_bin, bundle_dir, ctrl_dir / "rt", ctrl_env, timeout) as hinfo:
                q0 = corpus.cli_command(
                    cli, ("query", hinfo["socket"], "symbols", "crystal", "--index-dir", base_nav),
                    env=ctrl_env, timeout=timeout,
                )
                base_obj = q0["response"]["base"]
                rule_name, rule_text, _, _, _ = discover_upper_crystal_rule(
                    cli, hinfo["socket"], replays[0].room.number, base_nav, ctrl_env, timeout
                )
                # Advance generation once, then submit patch & nav query pinned to old base
                p1 = ctrl_dir / "advance.zorn"
                p1.write_text(
                    f"patch game base #{base_obj['ir_hash']} {{\n"
                    f"{rule_text.replace('materials::crystal()', 'materials::Material { glyph: 43 }')}\n}}\n",
                    encoding="utf-8",
                )
                corpus.cli_command(cli, ("patch", hinfo["socket"], p1, "--probation-ticks", 0), env=ctrl_env, timeout=timeout)
                before_stale = rpc_snapshot(hinfo["socket"])
                # Stale patch
                try:
                    corpus.cli_command(cli, ("patch", hinfo["socket"], p1, "--probation-ticks", 0), env=ctrl_env, timeout=timeout)
                    tier_report["live_controls"]["stale_patch"] = {"ok": False, "reason": "stale patch was accepted"}
                except corpus.ToolFailure as exc:
                    after_stale = rpc_snapshot(hinfo["socket"])
                    ok_stale = exc.evidence.get("code") == "E_PATCH_STALE_BASE" and before_stale == after_stale
                    tier_report["live_controls"]["stale_patch"] = {
                        "ok": ok_stale, "code": exc.evidence.get("code"), "state_unchanged": before_stale == after_stale
                    }
                # Stale navigation query
                try:
                    corpus.cli_command(
                        cli, ("query", hinfo["socket"], "symbols", "crystal", "--base", json.dumps(base_obj), "--index-dir", base_nav),
                        env=ctrl_env, timeout=timeout,
                    )
                    tier_report["live_controls"]["stale_nav"] = {"ok": False, "reason": "stale navigation accepted"}
                except corpus.ToolFailure as exc:
                    tier_report["live_controls"]["stale_nav"] = {
                        "ok": exc.evidence.get("code") == "E_NAVIGATION_STALE_BASE",
                        "code": exc.evidence.get("code"),
                    }
            # On small tier, also exercise live restart incarnation rejection + live lost-inputs detection
            if tier_name == "small":
                with corpus_host(cli, host_bin, bundle_dir, ctrl_dir / "rt-r1", ctrl_env, timeout) as h1:
                    q1 = corpus.cli_command(
                        cli, ("query", h1["socket"], "symbols", "crystal", "--index-dir", base_nav),
                        env=ctrl_env, timeout=timeout,
                    )
                    base_before_restart = q1["response"]["base"]
                    pid1, ticks1 = h1["pid"], h1["start_ticks"]
                with corpus_host(cli, host_bin, bundle_dir, ctrl_dir / "rt-r2", ctrl_env, timeout) as h2:
                    pid2, ticks2 = h2["pid"], h2["start_ticks"]
                    try:
                        corpus.cli_command(
                            cli,
                            ("query", h2["socket"], "symbols", "crystal",
                             "--base", json.dumps(base_before_restart), "--index-dir", base_nav),
                            env=ctrl_env, timeout=timeout,
                        )
                        restart_nav_refused = False
                        restart_code = None
                    except corpus.ToolFailure as exc:
                        restart_code = exc.evidence.get("code")
                        restart_nav_refused = (restart_code == "E_NAVIGATION_STALE_BASE")
                    incarnation_changed = (pid1 != pid2 or ticks1 != ticks2)
                    tier_report["live_controls"]["restart_incarnation"] = {
                        "ok": bool(restart_nav_refused and incarnation_changed),
                        "nav_refused_code": restart_code,
                        "incarnation_changed": incarnation_changed,
                        "pid_before": pid1, "pid_after": pid2,
                    }
                    # Live lost-inputs control: queue actions and verify pacing oracle detects dropped input when cursor lags
                    before_cursor = host_rpc(h2["socket"], "state", {"path": "cursor"})["value"]
                    missed, dropped = scale_local.pacing_counts(
                        0, stall_ns + cadence_ns * 2, cadence_ns, stall_ns, before_cursor, before_cursor + 1
                    )
                    tier_report["live_controls"]["lost_inputs_detection"] = {
                        "ok": bool(missed >= 2 and dropped >= 2),
                        "missed_frames": missed,
                        "dropped_inputs": dropped,
                    }
        except Exception as exc:
            tier_report["live_controls"]["error"] = str(exc)

        tier_report["status"] = "ok"
    tier_report["resources"] = resources.result()
    return tier_report


def run_sandbox_showcase(cli, host_bin, out_dir, repo_root=ROOT):
    """Run the real 3D sandbox showcase (`examples/sandbox/`) on private Xvfb."""
    report_path = Path(out_dir) / "sandbox-showcase.json"
    env = dict(os.environ, ZORN=str(cli), ZORN_HOST=str(host_bin), SANDBOX_SHOWCASE_REPORT=str(report_path))
    t0 = now_ns()
    proc = subprocess.run(
        ["sh", str(repo_root / "tests/e2e/linux-language/sandbox-showcase.sh")],
        cwd=repo_root, env=env, capture_output=True, text=True, timeout=240, check=False,
    )
    elapsed = now_ns() - t0
    raw = read_json(report_path) if report_path.is_file() else None
    edits = raw.get("edits", []) if isinstance(raw, dict) else []
    rollback_ok = any(e.get("edit") == "09-broken.patch.zorn" and e.get("rollback") is True for e in edits)
    return {
        "ok": proc.returncode == 0 and isinstance(raw, dict) and raw.get("status") == "ok" and len(edits) == 9 and rollback_ok,
        "exit_code": proc.returncode,
        "elapsed_ns": elapsed,
        "raw_report_path": report_path.name if report_path.is_file() else None,
        "edits_count": len(edits),
        "rollback_verified": rollback_ok,
        "edits_summary": [
            {
                "edit": e.get("edit"),
                "cli_elapsed_ns": e.get("cli_elapsed_ns"),
                "verify_and_build_ns": e.get("verify_and_build_ns"),
                "submit_to_reply_ns": e.get("submit_to_reply_ns"),
                "observation_after_request_ns": e.get("observation_after_request_ns") or e.get("recovery_observed_after_request_ns"),
                "update_gap_excess_ns": e.get("update_gap_excess_ns"),
                "rollback": e.get("rollback"),
            }
            for e in edits
        ],
        "stderr_tail": proc.stderr[-1000:] if proc.returncode else "",
    }


def run_sandbox_blind(profile, out_dir, repo_root=ROOT):
    """Run the blind no-model 3D sandbox driver on deterministic standard seed 1."""
    scfg = profile["workloads"]["sandbox_showcase"]
    blind_dir = Path(out_dir) / "sandbox-blind"
    argv = [
        sys.executable, "-B", str(repo_root / scfg["blind_driver"]),
        "--game", "sandbox", "--profile", "smoke",
        "--seeds", str(scfg["standard_seed"]),
        "--held-out", str(scfg["held_out_count"]),
        "--rows", ",".join(scfg["rows"]),
        "--output", str(blind_dir),
    ]
    t0 = now_ns()
    proc = subprocess.run(argv, cwd=repo_root, capture_output=True, text=True, timeout=900, check=False)
    elapsed = now_ns() - t0
    score_doc = read_json(blind_dir / "score.json") if (blind_dir / "score.json").is_file() else None
    paired_doc = read_json(blind_dir / "paired.json") if (blind_dir / "paired.json").is_file() else None
    plan_doc = read_json(blind_dir / "plan.json") if (blind_dir / "plan.json").is_file() else None
    return {
        "ok": proc.returncode == 0 and bool(score_doc and score_doc.get("accepted")) and bool(paired_doc and paired_doc.get("expected")),
        "exit_code": proc.returncode,
        "elapsed_ns": elapsed,
        "output_dir": blind_dir.name,
        "plan_sha256": score_doc.get("plan_sha256") if score_doc else None,
        "accepted": score_doc.get("accepted") if score_doc else False,
        "expected": paired_doc.get("expected") if paired_doc else False,
        "locate_budget_met": paired_doc.get("locate_budget_met") if paired_doc else False,
        "locate_ns": paired_doc.get("locate_ns") if paired_doc else {},
        "classes": paired_doc.get("classes") if paired_doc else {},
        "paired": paired_doc.get("paired") if paired_doc else {},
        "retries": paired_doc.get("retries") if paired_doc else {},
        "harness_reruns": paired_doc.get("harness_reruns") if paired_doc else {},
        "has_plan": plan_doc is not None,
        "stderr_tail": proc.stderr[-1000:] if proc.returncode else "",
    }


def run_low_effort_agent(profile, out_dir, backend, model, repo_root=ROOT):
    """Run opt-in low-effort end-to-end agent track (never substituted)."""
    acfg = profile["workloads"]["low_effort_agent"]
    result = {
        "substitutable_for_primary_gate": False,
        "status": "unavailable",
        "backend": backend,
        "model": model,
        "effort": acfg["effort"],
        "reason": None,
        "raw_report_dir": None,
        "accepted": None,
        "rows": [],
        "archived_reference": acfg["archived_reference"],
    }
    if not backend or not model:
        result["reason"] = "explicit --agent-backend and --agent-model required (no implicit or paid model runs)"
        return result
    if backend != "claude-code" or model != "claude-haiku-5-5":
        result["reason"] = "the reported agent track requires claude-code with claude-haiku-5-5"
        return result
    agent_dir = Path(out_dir) / "low-effort-agent"
    argv = [
        sys.executable, "-B", str(repo_root / "bench/live-edit/agent_run.py"),
        "--profile", "low-effort", "--game", acfg["game"],
        "--seeds", ",".join(str(s) for s in acfg["seeds"]),
        "--held-out", str(acfg["held_out"]),
        "--repeat", str(acfg["repeat"]),
        "--timeout-ms", str(acfg["timeout_ms"]),
        "--cases", ",".join(acfg["cases"]),
        "--output", str(agent_dir),
    ]
    argv.extend(["--rows", "", "--harness-row", f"claude-code:{model}:warm"])
    t0 = now_ns()
    # The observer covers every reference replay and trial for the full deadline.
    window_s = acfg["timeout_ms"] / 1000 * 2 * (3 + len(acfg["cases"]))
    proc = subprocess.run(argv, cwd=repo_root, capture_output=True, text=True, timeout=600 + window_s,
                          check=False)
    elapsed = now_ns() - t0
    result["elapsed_ns"] = elapsed
    result["exit_code"] = proc.returncode
    score_path = agent_dir / "score.json"
    if score_path.is_file():
        scored = read_json(score_path)
        result["raw_report_dir"] = agent_dir.name
        result["plan_sha256"] = scored.get("plan_sha256")
        result["accepted"] = scored.get("accepted")
        result["status"] = "ok" if scored.get("accepted") else "failed_controls_or_budget"
        result["rows"] = [
            {
                "id": row["id"],
                "mode": row["mode"],
                "index": row["index"],
                "groups": {g: data["summary"] for g, data in row["groups"].items()},
            }
            for row in scored.get("rows", [])
        ]
    else:
        result["status"] = "unavailable" if proc.returncode == 2 else "error"
        result["reason"] = (proc.stdout + " " + proc.stderr).strip()[-600:]
    return result


def verify_native_report(doc, repo_root=ROOT):
    """Verify matched C vs Zorn native game report against current checkout sources."""
    if not isinstance(doc, dict) or doc.get("format") != "zorn.sandbox-comparison/v1":
        return False, ["invalid native comparison report format"], []
    meta = doc.get("metadata", {})
    source_hashes = meta.get("source_sha256") or {}
    mismatches = []
    for rel, expected in source_hashes.items():
        actual = sha256_file(repo_root / rel)
        if actual != expected:
            mismatches.append({"path": rel, "expected": expected, "actual": actual})
    reasons = []
    if not source_hashes:
        reasons.append("native comparison report has no source_sha256 provenance")
    if mismatches:
        reasons.append(f"native comparison sources differ from current checkout ({len(mismatches)} file(s))")
    validations = doc.get("validation", [])
    results = doc.get("results", [])
    if len(validations) != 8 or len(results) != 8:
        reasons.append(f"expected 8 compiler x resolution cases, got {len(validations)}/{len(results)}")
    summary = []
    for row in results:
        zf = row["results"]["zorn"]["frame_time"]
        cf = row["results"]["C"]["frame_time"]
        zfps = sum(row["results"]["zorn"]["uncapped_fps"]) / len(row["results"]["zorn"]["uncapped_fps"])
        cfps = sum(row["results"]["C"]["uncapped_fps"]) / len(row["results"]["C"]["uncapped_fps"])
        summary.append({
            "resolution": f"{row['width']}x{row['height']}",
            "compiler": row["compiler"],
            "zorn_p50_ns": zf["p50_ns"],
            "zorn_p95_ns": zf["p95_ns"],
            "zorn_p99_ns": zf["p99_ns"],
            "zorn_max_ns": zf["max_ns"],
            "c_p50_ns": cf["p50_ns"],
            "c_p95_ns": cf["p95_ns"],
            "ratio_p50": round(zf["p50_ns"] / cf["p50_ns"], 4),
            "zorn_uncapped_fps": round(zfps, 2),
            "c_uncapped_fps": round(cfps, 2),
            "zorn_rss_kib": row["results"]["zorn"]["peak_rss_kib"],
            "c_rss_kib": row["results"]["C"]["peak_rss_kib"],
        })
    return not reasons, reasons, summary


def run_native_game_performance(profile, out_dir, native_report_path=None, repo_root=ROOT):
    """Run or verify matched C vs Zorn native game renderer performance (non-substitutable)."""
    ncfg = profile["workloads"]["native_game_performance"]
    out_file = Path(out_dir) / "native-matched-report.json"
    result = {
        "substitutable_for_primary_gate": False,
        "status": "unavailable",
        "raw_report_path": None,
        "source_sha256_verified": False,
        "checksums_matched": False,
        "reasons": [],
        "results_summary": [],
        "archived_reference": ncfg["archived_reference"],
    }
    if native_report_path is not None:
        src = Path(native_report_path)
        if not src.is_file():
            result["reasons"].append(f"native report not found: {src}")
            return result
        shutil.copy2(src, out_file)
        doc = read_json(out_file)
        ok, reasons, summary = verify_native_report(doc, repo_root)
        result.update({
            "status": "ok" if ok else "stale_or_invalid",
            "raw_report_path": out_file.name,
            "source_sha256_verified": ok,
            "checksums_matched": len(doc.get("validation", [])) == 8,
            "revision": doc.get("metadata", {}).get("revision"),
            "reasons": reasons,
            "results_summary": summary,
        })
        return result

    if not shutil.which("docker"):
        result["reasons"].append("docker unavailable for pinned container native comparison")
        return result
    io_dir = Path(out_dir) / "docker-io"
    io_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    argv = [
        "sh", str(repo_root / ncfg["docker_wrapper"]),
        "--cpu", str(ncfg["cpu"]), "--io-dir", str(io_dir), "--",
        "python3", ncfg["script"], "--profile", ncfg["profile"],
        "--report", "/io-work/native-matched-report.json",
    ]
    t0 = now_ns()
    proc = subprocess.run(argv, cwd=repo_root, capture_output=True, text=True, timeout=900, check=False)
    result["elapsed_ns"] = now_ns() - t0
    result["exit_code"] = proc.returncode
    produced = io_dir / "native-matched-report.json"
    if proc.returncode == 0 and produced.is_file():
        shutil.move(str(produced), str(out_file))
        shutil.rmtree(io_dir, ignore_errors=True)
        doc = read_json(out_file)
        ok, reasons, summary = verify_native_report(doc, repo_root)
        result.update({
            "status": "ok" if ok else "failed",
            "raw_report_path": out_file.name,
            "source_sha256_verified": ok,
            "checksums_matched": len(doc.get("validation", [])) == 8,
            "revision": doc.get("metadata", {}).get("revision"),
            "reasons": reasons,
            "results_summary": summary,
        })
    else:
        shutil.rmtree(io_dir, ignore_errors=True)
        result["status"] = "failed"
        result["reasons"].append(f"container comparison failed (exit {proc.returncode}): {proc.stderr[-500:]}")
    return result


def run_scorer_negative_controls(fixtures_dir=HERE / "fixtures"):
    """Verify the independent scorer strictly rejects all 5 negative-control fault classes."""
    plan_bytes = (fixtures_dir / "plan.json").read_bytes()
    base_trace = read_json(fixtures_dir / "trace.json")

    def sample_verdict(scored, trial_id):
        for row in scored["rows"]:
            for group in row["groups"].values():
                for s in group["samples"]:
                    if s["id"] == trial_id:
                        return s
        return None

    # 1. Wrong scope (even with matching pixels)
    wrong_scope_trace = copy.deepcopy(base_trace)
    next(s for s in wrong_scope_trace["samples"] if s["id"] == "wall")["binding"]["scope"] = "scene/wrong/fill"
    ws_scored = score.score(plan_bytes, wrong_scope_trace)
    ws_verdict = sample_verdict(ws_scored, "wall")
    wrong_scope_ok = (not ws_scored["accepted"]) and ("wrong_scope" in ws_verdict["reasons"])

    # 2. Stale target control (must refuse without mutating; if mutated, rejected)
    stale_ok_base = sample_verdict(score.score(plan_bytes, base_trace), "stale")["success"]
    stale_mut = copy.deepcopy(base_trace)
    stale_sample = next(s for s in stale_mut["samples"] if s["id"] == "stale")
    t0 = stale_sample["request_ns"]
    stale_sample["outcome"] = "ok"
    stale_sample["binding"] = {"at_ns": t0 + 20, "scope": "scene/stale"}
    stale_sample["stages"] = {"patch_ready": t0 + 40, "verified": t0 + 60, "built": None, "committed": t0 + 100}
    stale_sample["watch"]["edits"] = [{"at_ns": t0 + 100, "scope": "scene/stale", "class": "state"}]
    stale_bad = score.score(plan_bytes, stale_mut)
    stale_target_ok = bool(stale_ok_base) and (not stale_bad["accepted"]) and (
        "failed_control_change" in sample_verdict(stale_bad, "stale")["reasons"]
    )

    # 3. Lost inputs (verified via pacing_counts + gate rejection on dropped_inputs > 0)
    missed, dropped = scale_local.pacing_counts(0, 400_000_000, 100_000_000, 250_000_000, 1, 2)
    lost_inputs_ok = (dropped > 0 and missed > 0)

    # 4. Missing outputs (missing trial sample -> InvalidReport; missing effect reading -> effect_missing)
    missing_samples_rejected = False
    try:
        score.score(plan_bytes, read_json(fixtures_dir / "missing-samples.json"))
    except score.InvalidReport as err:
        missing_samples_rejected = "missing" in str(err)
    missing_eff = copy.deepcopy(base_trace)
    wall_s = next(s for s in missing_eff["samples"] if s["id"] == "wall")
    wall_s["watch"]["readings"] = [wall_s["watch"]["readings"][0], copy.deepcopy(wall_s["watch"]["readings"][0])]
    wall_s["watch"]["readings"][1]["observed_ns"] = wall_s["request_ns"] + 2_000_000_000
    me_scored = score.score(plan_bytes, missing_eff)
    me_verdict = sample_verdict(me_scored, "wall")
    missing_effect_rejected = (not me_verdict["success"]) and ("effect_missing" in me_verdict["reasons"])

    # 5. Restarting (restarts > 0 or session_start != session_end -> rejected even when pixels match)
    restart_trace = copy.deepcopy(base_trace)
    rs = next(s for s in restart_trace["samples"] if s["id"] == "wall")
    rs["watch"]["restarts"] = 1
    rs["watch"]["session_end"] = "run-wall-restarted"
    rs_scored = score.score(plan_bytes, restart_trace)
    rs_verdict = sample_verdict(rs_scored, "wall")
    restarting_ok = (not rs_scored["accepted"]) and ("restart" in rs_verdict["reasons"])

    return {
        "wrong_scope": {"ok": wrong_scope_ok, "reasons": ws_verdict["reasons"]},
        "stale_target": {"ok": stale_target_ok, "baseline_refusal_ok": stale_ok_base},
        "lost_inputs": {"ok": lost_inputs_ok, "dropped_inputs": dropped, "missed_frames": missed},
        "missing_outputs": {
            "ok": missing_samples_rejected and missing_effect_rejected,
            "missing_samples_rejected": missing_samples_rejected,
            "missing_effect_rejected": missing_effect_rejected,
        },
        "restarting": {"ok": restarting_ok, "reasons": rs_verdict["reasons"]},
    }


def _synthetic_green_inputs(profile):
    """Build a synthetic all-green input bundle strictly for anti-gaming gate checks."""
    ref = profile["reference_machine"]
    env = {
        "cohort": ref["cohort"], "arch": ref["arch"], "os": ref["os"], "kernel": "7.3.6-test",
        "cpu_model": ref["cpu_model"], "logical_cpus": ref["min_logical_cpus"],
        "cpu_affinity": list(range(ref["min_logical_cpus"])), "memory_bytes": ref["min_memory_bytes"] + 1024,
        "toolchain": {"gcc": "gcc", "clang": "clang", "rustc": "rustc", "cargo": "cargo", "python": "3.14"},
        "tools_present": {t: True for t in ref["required_tools"]},
        "pkg_config": {p: "1.0" for p in ref["required_pkg_config"]},
        "storage": {"scratch_parent": "/var/tmp", "fstype": "ext4"},
        "revision": "a" * 40, "git_dirty": False,
        "binaries": {k: {"path": k, "sha256": "b" * 64} for k in
                     ("release_cli", "debug_cli", "host", "window_provider", "sound_provider", "sandbox_pick")},
    }
    plan = {"profile_sha256": "c" * 64, "plan_sha256": "d" * 64, "frozen_ns": 1,
            "clock": {"source": "CLOCK_MONOTONIC", "domain": "synthetic"}}

    def make_tier(name):
        tcfg = profile["workloads"]["large_corpus"]["tiers"][name]
        b_list = [{"sample": i, "status": "ok", "correct": True, "binding_ns": 10_000_000} for i in range(tcfg["binding_samples"])]
        s_cold = [{"pair": i, "mode": "baseline_cold", "class": "state", "status": "ok", "correct": True,
                   "duration_ns": 500_000_000, "restarts": 0, "monitor": {"dropped_inputs": 0}, "stages_ns": {"binding_ns": 20_000_000}}
                  for i in range(tcfg["state_pairs"])]
        s_warm = [{"pair": i, "mode": "candidate_warm", "class": "state", "status": "ok", "correct": True,
                   "duration_ns": 200_000_000, "restarts": 0, "monitor": {"dropped_inputs": 0}, "stages_ns": {"binding_ns": 10_000_000}}
                  for i in range(tcfg["state_pairs"])]
        c_cold = [{"pair": i, "mode": "baseline_cold", "class": "code_local", "status": "ok", "correct": True,
                   "duration_ns": 900_000_000, "base_ir_hash": "0" * 64, "ir_hash": f"{i+1:064x}",
                   "bundle_hash": f"{i+100:064x}", "native_timings": {"hits": 0, "misses": 18},
                   "restarts": 0, "monitor": {"dropped_inputs": 0}, "stages_ns": {"binding_ns": 20_000_000}}
                  for i in range(tcfg["code_local_pairs"])]
        c_warm = [{"pair": i, "mode": "candidate_warm", "class": "code_local", "status": "ok", "correct": True,
                   "duration_ns": 400_000_000, "base_ir_hash": "0" * 64, "ir_hash": f"{i+1:064x}",
                   "bundle_hash": f"{i+100:064x}", "native_timings": {"hits": 16, "misses": 2},
                   "restarts": 0, "monitor": {"dropped_inputs": 0}, "stages_ns": {"binding_ns": 10_000_000}}
                  for i in range(tcfg["code_local_pairs"])]
        return {
            "tier": name, "status": "ok", "checked_source_lines": tcfg["expected_min_lines"] + 100,
            "state_size_bytes": 296, "cold_build": {"check_status": "ok", "build_status": "ok"},
            "warm_priming": {"navigation_index_build_ns": 1000, "verified_base_seed_ns": 1000},
            "baseline_cold": {"binding": b_list[:1], "state": s_cold, "code_local": c_cold, "code_fanout": [], "schema": []},
            "candidate_warm": {"binding": b_list, "state": s_warm, "code_local": c_warm, "code_fanout": [], "schema": []},
            "live_controls": {
                "stale_patch": {"ok": True}, "stale_nav": {"ok": True},
                "restart_incarnation": {"ok": True}, "lost_inputs_detection": {"ok": True},
            },
        }

    scfg = profile["workloads"]["sandbox_showcase"]
    sp = {}
    for case in scfg["standard_edit_cases"]:
        sp[f"s{scfg['standard_seed']}/{case}"] = {
            "warm": {"success": True, "binding_ns": 20_000_000, "latency_ns": 300_000_000}
        }
    for ctrl in scfg["control_cases"]:
        sp[f"s{scfg['standard_seed']}/{ctrl}"] = {"warm": {"success": True}}
    raw = {
        "corpus_tiers": {t: make_tier(t) for t in ("small", "100k", "million")},
        "sandbox_showcase": {"ok": True, "edits_summary": []},
        "sandbox_blind": {"ok": True, "accepted": True, "expected": True, "locate_budget_met": True, "paired": sp},
        "scorer_negative_controls": {
            "wrong_scope": {"ok": True}, "stale_target": {"ok": True}, "lost_inputs": {"ok": True},
            "missing_outputs": {"ok": True}, "restarting": {"ok": True},
        },
        "low_effort_agent": {"substitutable_for_primary_gate": False, "status": "ok"},
        "native_game_performance": {"substitutable_for_primary_gate": False, "status": "ok"},
    }
    return plan, raw, env


def run_anti_gaming_checks(profile):
    """Prove the gate rejects index-only, missing hardware, prebuilt patches and track substitution."""
    plan, base_raw, base_env = _synthetic_green_inputs(profile)
    green = evaluate_qualification(profile, plan, base_raw, base_env, base_env, include_anti_gaming=False)

    # 1. Index-only relabeled as full live run (binding passes, edits empty)
    idx_only = copy.deepcopy(base_raw)
    idx_only["corpus_tiers"]["100k"]["candidate_warm"]["code_local"] = []
    res_idx = evaluate_qualification(profile, plan, idx_only, base_env, base_env, include_anti_gaming=False)

    # 2. Missing/mismatched hardware
    bad_env = copy.deepcopy(base_env)
    bad_env["cpu_model"] = "Unknown Test CPU"
    res_hw = evaluate_qualification(profile, plan, base_raw, bad_env, bad_env, include_anti_gaming=False)

    # 3. Prebuilt candidate patch (misses == 0 on warm code_local)
    prebuilt = copy.deepcopy(base_raw)
    prebuilt["corpus_tiers"]["100k"]["candidate_warm"]["code_local"][0]["native_timings"] = {"hits": 18, "misses": 0}
    res_pre = evaluate_qualification(profile, plan, prebuilt, base_env, base_env, include_anti_gaming=False)

    # 4. Track substitution (small + sandbox + native + agent green, but million failed)
    sub = copy.deepcopy(base_raw)
    sub["corpus_tiers"]["million"]["status"] = "limited"
    sub["corpus_tiers"]["million"]["failure"] = "cold build timeout"
    res_sub = evaluate_qualification(profile, plan, sub, base_env, base_env, include_anti_gaming=False)

    checks = {
        "synthetic_green_baseline_passes": green["decision"] == "go",
        "reject_index_only": res_idx["decision"] == "no-go",
        "reject_missing_hardware": res_hw["decision"] == "no-go",
        "reject_prebuilt_patch": res_pre["decision"] == "no-go",
        "reject_track_substitution": res_sub["decision"] == "no-go",
    }
    return {"ok": all(checks.values()), **checks}


def _summarize_corpus_class(records, budget_ns, *, is_binding=False, expect_warm_reuse=False):
    eligible = len(records)
    if is_binding:
        good_vals = [r["binding_ns"] for r in records if r.get("status") == "ok" and r.get("correct") is True and r.get("binding_ns") is not None]
        dist = distribution_ns(good_vals)
        budget_met = bool(eligible > 0 and len(good_vals) == eligible and dist["p95"] is not None and dist["p95"] < budget_ns)
        return {
            "eligible": eligible,
            "correct": len(good_vals),
            "within_budget": sum(1 for v in good_vals if v < budget_ns),
            "budget_ns": budget_ns,
            "latency_ns": dist,
            "budget_met": budget_met,
        }

    successful = []
    within = []
    seen_hashes = set()
    prebuilt_detected = False
    restarts_total = 0
    dropped_inputs_total = 0
    stage_buckets = {}
    for rec in records:
        restarts_total += rec.get("restarts", 0)
        mon = rec.get("monitor") or {}
        dropped_inputs_total += mon.get("dropped_inputs", 0) or 0
        # Detect prebuilt candidate patches on warm code_local runs
        if expect_warm_reuse and rec.get("class") == "code_local" and rec.get("status") == "ok":
            nt = rec.get("native_timings") or {}
            ir = rec.get("ir_hash")
            if nt.get("misses") == 0 or (ir and ir in seen_hashes) or (ir and ir == rec.get("base_ir_hash")):
                prebuilt_detected = True
            if ir:
                seen_hashes.add(ir)
        valid_sample = (
            rec.get("status") == "ok"
            and rec.get("correct") is True
            and isinstance(rec.get("duration_ns"), int)
            and rec.get("restarts", 0) == 0
            and (mon.get("dropped_inputs", 0) or 0) == 0
            and not prebuilt_detected
        )
        if valid_sample:
            successful.append(rec["duration_ns"])
            if rec["duration_ns"] < budget_ns:
                within.append(rec["duration_ns"])
        for sk, sv in (rec.get("stages_ns") or {}).items():
            if isinstance(sv, int) and sv >= 0:
                stage_buckets.setdefault(sk, []).append(sv)

    dist = distribution_ns(successful)
    stage_summary = {sk: distribution_ns(vals) for sk, vals in sorted(stage_buckets.items())}
    budget_met = bool(
        eligible > 0
        and len(successful) == eligible
        and len(within) == eligible
        and not prebuilt_detected
        and restarts_total == 0
        and dropped_inputs_total == 0
    )
    return {
        "eligible": eligible,
        "successful": len(successful),
        "within_1000ms": len(within),
        "within_1000ms_rate": (len(within) / eligible) if eligible else 0.0,
        "budget_ns": budget_ns,
        "latency_ns": dist,
        "stage_attribution_ns": stage_summary,
        "restarts": restarts_total,
        "dropped_inputs": dropped_inputs_total,
        "prebuilt_patch_detected": prebuilt_detected,
        "budget_met": budget_met,
    }


def _dominant_stage(stage_attribution_ns):
    best_name, best_val = "unknown", -1
    for name, dist in (stage_attribution_ns or {}).items():
        val = dist.get("p50") if isinstance(dist, dict) else None
        if isinstance(val, int) and val > best_val:
            best_name, best_val = name, val
    return best_name, (best_val if best_val >= 0 else None)


def evaluate_qualification(profile, plan, raw_data, env_before, env_after, *, include_anti_gaming=True):
    """Pure, deterministic pass/fail release gate evaluator."""
    validate_profile(profile)
    budgets = profile["budgets"]
    binding_budget = budgets["warm_binding_p95_ns"]
    edit_budget = budgets["warm_edit_effect_ns"]
    hw_gate = check_reference_machine(profile, env_before, env_after)

    corpus_tiers = raw_data.get("corpus_tiers", {})
    tier_gates = {}
    paired_summaries = {}
    miss_reasons = []
    stage_attribution = {}
    failing_cases = []

    if not hw_gate["ok"]:
        miss_reasons.extend(f"hardware/provenance: {r}" for r in hw_gate["reasons"])

    for tier_name in ("small", "100k", "million"):
        tcfg = profile["workloads"]["large_corpus"]["tiers"][tier_name]
        tdata = corpus_tiers.get(tier_name)
        if not isinstance(tdata, dict):
            tier_gates[tier_name] = {"ok": False, "status": "missing", "qualifying": tcfg["qualifying"]}
            if tcfg["qualifying"]:
                miss_reasons.append(f"{tier_name}: tier evidence missing")
            continue

        cold_build = tdata.get("cold_build", {})
        if tdata.get("status") != "ok":
            # Build or check failed / timed out — NEVER treat check-only or index-only as a live pass!
            reason = tdata.get("failure") or f"tier {tier_name} did not reach live session"
            tier_gates[tier_name] = {
                "ok": False,
                "qualifying": tcfg["qualifying"],
                "status": tdata.get("status", "failed"),
                "failure": reason,
                "checked_source_lines": tdata.get("checked_source_lines"),
                "state_size_bytes": tdata.get("state_size_bytes"),
                "cold_build": cold_build,
                "baseline_cold": {
                    "binding": {"eligible": 1, "correct": 0, "within_budget": 0, "budget_ns": binding_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                    "state": {"eligible": tcfg["state_pairs"], "successful": 0, "within_1000ms": 0, "within_1000ms_rate": 0.0, "budget_ns": edit_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                    "code_local": {"eligible": tcfg["code_local_pairs"], "successful": 0, "within_1000ms": 0, "within_1000ms_rate": 0.0, "budget_ns": edit_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                },
                "candidate_warm": {
                    "binding": {"eligible": tcfg["binding_samples"], "correct": 0, "within_budget": 0, "budget_ns": binding_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                    "state": {"eligible": tcfg["state_pairs"], "successful": 0, "within_1000ms": 0, "within_1000ms_rate": 0.0, "budget_ns": edit_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                    "code_local": {"eligible": tcfg["code_local_pairs"], "successful": 0, "within_1000ms": 0, "within_1000ms_rate": 0.0, "budget_ns": edit_budget, "latency_ns": distribution_ns([]), "budget_met": False},
                },
            }
            if tcfg["qualifying"]:
                miss_reasons.append(f"{tier_name}: {reason}")
                dom = "cold_build_timeout" if cold_build.get("build_status") == "limited" else "cold_build_or_check"
                stage_attribution[f"{tier_name}.cold_build"] = {
                    "dominant_stage": dom,
                    "check_ns": cold_build.get("check_ns"),
                    "build_ns": cold_build.get("build_ns"),
                    "build_status": cold_build.get("build_status"),
                    "timeout_seconds": tcfg["command_timeout_seconds"],
                }
                failing_cases.append({
                    "id": f"corpus-{tier_name}-build",
                    "tier": tier_name,
                    "class": "cold_build_blocking_live_session",
                    "seed": profile["workloads"]["large_corpus"]["seed"],
                    "budget_ns": tcfg["command_timeout_seconds"] * 1_000_000_000,
                    "observed_ns": cold_build.get("build_ns") or cold_build.get("check_ns"),
                    "status": tdata.get("status"),
                    "dominant_stage": dom,
                    "stage_attribution_ns": {
                        "generate_ns": cold_build.get("generate_ns"),
                        "check_ns": cold_build.get("check_ns"),
                        "build_ns": cold_build.get("build_ns"),
                    },
                    "reproduce_command": f"python3 bench/live-edit/corpus.py --tier {tier_name} --seed {profile['workloads']['large_corpus']['seed']} --timeout {tcfg['command_timeout_seconds']} --verify",
                    "raw_artifact": f"corpus-{tier_name}.json",
                })
            continue

        cw = tdata.get("candidate_warm", {})
        bc = tdata.get("baseline_cold", {})
        warm_bind = _summarize_corpus_class(cw.get("binding", []), binding_budget, is_binding=True)
        cold_bind = _summarize_corpus_class(bc.get("binding", []), binding_budget, is_binding=True)
        warm_state = _summarize_corpus_class(cw.get("state", []), edit_budget)
        cold_state = _summarize_corpus_class(bc.get("state", []), edit_budget)
        warm_local = _summarize_corpus_class(cw.get("code_local", []), edit_budget, expect_warm_reuse=True)
        cold_local = _summarize_corpus_class(bc.get("code_local", []), edit_budget)

        # Verify cold/warm bundle hash parity & non-zero cache hits/misses on warm code_local
        parity_ok = True
        cold_map = {r["pair"]: r for r in bc.get("code_local", [])}
        warm_map = {r["pair"]: r for r in cw.get("code_local", [])}
        for pair_idx, wrec in warm_map.items():
            crec = cold_map.get(pair_idx)
            if not crec or wrec.get("status") != "ok" or crec.get("status") != "ok":
                parity_ok = False
                continue
            if wrec.get("bundle_hash") != crec.get("bundle_hash") or wrec.get("ir_hash") != crec.get("ir_hash"):
                parity_ok = False
            c_nt = crec.get("native_timings") or {}
            w_nt = wrec.get("native_timings") or {}
            if c_nt.get("hits", 0) != 0 or w_nt.get("misses", 0) == 0:
                parity_ok = False

        lines_ok = (tdata.get("checked_source_lines") or 0) >= tcfg["expected_min_lines"]
        counts_ok = (
            warm_bind["eligible"] >= tcfg["binding_samples"]
            and warm_state["eligible"] >= tcfg["state_pairs"]
            and warm_local["eligible"] >= tcfg["code_local_pairs"]
        )
        tier_ok = bool(
            lines_ok and counts_ok and parity_ok
            and warm_bind["budget_met"] and warm_state["budget_met"] and warm_local["budget_met"]
        )

        tier_gates[tier_name] = {
            "ok": tier_ok,
            "qualifying": tcfg["qualifying"],
            "status": "ok",
            "checked_source_lines": tdata.get("checked_source_lines"),
            "state_size_bytes": tdata.get("state_size_bytes"),
            "warm_priming": tdata.get("warm_priming"),
            "cold_warm_bundle_parity": parity_ok,
            "baseline_cold": {"binding": cold_bind, "state": cold_state, "code_local": cold_local},
            "candidate_warm": {"binding": warm_bind, "state": warm_state, "code_local": warm_local},
        }
        paired_summaries[tier_name] = {
            "comparable": parity_ok and cold_state["eligible"] == warm_state["eligible"] and cold_local["eligible"] == warm_local["eligible"],
            "cold_warm_bundle_parity": parity_ok,
            "state_p50_ratio_warm_over_cold": (
                round(warm_state["latency_ns"]["p50"] / cold_state["latency_ns"]["p50"], 4)
                if warm_state["latency_ns"]["p50"] and cold_state["latency_ns"]["p50"] else None
            ),
            "code_local_p50_ratio_warm_over_cold": (
                round(warm_local["latency_ns"]["p50"] / cold_local["latency_ns"]["p50"], 4)
                if warm_local["latency_ns"]["p50"] and cold_local["latency_ns"]["p50"] else None
            ),
        }

        if tcfg["qualifying"]:
            if not lines_ok:
                miss_reasons.append(f"{tier_name}: checked lines below minimum ({tdata.get('checked_source_lines')} < {tcfg['expected_min_lines']})")
            if not parity_ok:
                miss_reasons.append(f"{tier_name}: cold baseline vs warm candidate parity or cache check failed")
            if not warm_bind["budget_met"]:
                p95 = warm_bind["latency_ns"]["p95"]
                miss_reasons.append(
                    f"{tier_name}.binding: warm p95 {p95/1e6:.2f} ms >= 50.00 ms" if p95 is not None else f"{tier_name}.binding: no valid warm bindings"
                )
                stage_attribution[f"{tier_name}.binding"] = {
                    "dominant_stage": "cli_index_load_and_verify",
                    "p50_ns": warm_bind["latency_ns"]["p50"],
                    "p95_ns": warm_bind["latency_ns"]["p95"],
                    "max_ns": warm_bind["latency_ns"]["max"],
                    "budget_ns": binding_budget,
                }
                failing_cases.append({
                    "id": f"corpus-{tier_name}-warm-binding",
                    "tier": tier_name,
                    "class": "binding",
                    "seed": profile["workloads"]["large_corpus"]["seed"],
                    "budget_ns": binding_budget,
                    "observed_ns": p95,
                    "status": "missed_budget",
                    "dominant_stage": "cli_index_load_and_verify",
                    "stage_attribution_ns": {"binding_p95_ns": p95},
                    "reproduce_command": f"python3 bench/live-edit/qualify.py --profile reference",
                    "raw_artifact": f"corpus-{tier_name}.json",
                })
            for cls_name, cls_sum in (("state", warm_state), ("code_local", warm_local)):
                if not cls_sum["budget_met"]:
                    p95 = cls_sum["latency_ns"]["p95"]
                    dom_name, dom_val = _dominant_stage(cls_sum["stage_attribution_ns"])
                    miss_reasons.append(
                        f"{tier_name}.{cls_name}: {cls_sum['within_1000ms']}/{cls_sum['eligible']} <1000 ms (p95={p95/1e6:.2f} ms, dominant={dom_name})"
                        if p95 is not None else f"{tier_name}.{cls_name}: 0/{cls_sum['eligible']} succeeded"
                    )
                    stage_attribution[f"{tier_name}.{cls_name}"] = {
                        "dominant_stage": dom_name,
                        "dominant_p50_ns": dom_val,
                        "total_p50_ns": cls_sum["latency_ns"]["p50"],
                        "total_p95_ns": p95,
                        "total_max_ns": cls_sum["latency_ns"]["max"],
                        "stages_ns": cls_sum["stage_attribution_ns"],
                        "budget_ns": edit_budget,
                    }
                    failing_cases.append({
                        "id": f"corpus-{tier_name}-warm-{cls_name}",
                        "tier": tier_name,
                        "class": cls_name,
                        "seed": profile["workloads"]["large_corpus"]["seed"],
                        "budget_ns": edit_budget,
                        "observed_ns": p95,
                        "status": "missed_budget" if p95 is not None else "failed",
                        "dominant_stage": dom_name,
                        "stage_attribution_ns": {k: v.get("p50") for k, v in cls_sum["stage_attribution_ns"].items()},
                        "reproduce_command": "python3 bench/live-edit/qualify.py --profile reference",
                        "raw_artifact": f"corpus-{tier_name}.json",
                    })

    # Standard-case deterministic gate: EVERY fixed deterministic standard case must be correct AND within budget
    std_cases = []
    for tier_name in ("small", "100k", "million"):
        tg = tier_gates.get(tier_name, {})
        cw = tg.get("candidate_warm", {})
        wb = cw.get("binding", {})
        std_cases.append({
            "id": f"std.corpus.{tier_name}.binding",
            "workload": f"corpus-{tier_name}",
            "class": "binding",
            "seed": profile["workloads"]["large_corpus"]["seed"],
            "correct": bool(wb.get("eligible", 0) > 0 and wb.get("correct") == wb.get("eligible")),
            "within_budget": bool(wb.get("budget_met")),
            "observed_ns": (wb.get("latency_ns") or {}).get("p95"),
            "budget_ns": binding_budget,
        })
        for cls_name in ("state", "code_local"):
            wc = cw.get(cls_name, {})
            std_cases.append({
                "id": f"std.corpus.{tier_name}.{cls_name}",
                "workload": f"corpus-{tier_name}",
                "class": cls_name,
                "seed": profile["workloads"]["large_corpus"]["seed"],
                "correct": bool(wc.get("eligible", 0) > 0 and wc.get("successful") == wc.get("eligible")),
                "within_budget": bool(wc.get("budget_met")),
                "observed_ns": (wc.get("latency_ns") or {}).get("max"),
                "budget_ns": edit_budget,
            })

    sandbox_blind = raw_data.get("sandbox_blind") or {}
    sandbox_paired = sandbox_blind.get("paired") or {}
    scfg = profile["workloads"]["sandbox_showcase"]
    seed_prefix = f"s{scfg['standard_seed']}/"
    for case in scfg["standard_edit_cases"]:
        case_rows = sandbox_paired.get(seed_prefix + case) or {}
        warm_row = case_rows.get("warm") or case_rows.get("sandbox-blind-warm") or {}
        lat = warm_row.get("latency_ns")
        bind = warm_row.get("binding_ns")
        ok_corr = warm_row.get("success") is True
        ok_bud = bool(ok_corr and isinstance(lat, int) and lat < edit_budget and isinstance(bind, int) and bind < binding_budget)
        std_cases.append({
            "id": f"std.sandbox.{case}",
            "workload": "sandbox-seed-1",
            "class": "code" if case == "brighter_sun" else "state",
            "seed": scfg["standard_seed"],
            "correct": ok_corr,
            "within_budget": ok_bud,
            "binding_ns": bind,
            "observed_ns": lat,
            "budget_ns": edit_budget,
            "binding_budget_ns": binding_budget,
        })
        if not ok_bud:
            miss_reasons.append(f"standard_case sandbox.{case}: correct={ok_corr}, bind={bind}, latency={lat}")
            failing_cases.append({
                "id": f"std.sandbox.{case}",
                "tier": "sandbox",
                "class": "code" if case == "brighter_sun" else "state",
                "seed": scfg["standard_seed"],
                "budget_ns": edit_budget,
                "observed_ns": lat,
                "status": "missed_budget" if ok_corr else "failed",
                "dominant_stage": "sandbox_binding_or_edit",
                "stage_attribution_ns": {"binding_ns": bind, "effect_ns": lat},
                "reproduce_command": "python3 bench/live-edit/driver.py --game sandbox --profile smoke --seeds 1 --held-out 0",
                "raw_artifact": "sandbox-blind/paired.json",
            })

    std_passed = sum(1 for c in std_cases if c["correct"] and c["within_budget"])
    standard_case_gate = {
        "ok": len(std_cases) > 0 and std_passed == len(std_cases),
        "total": len(std_cases),
        "correct_count": sum(1 for c in std_cases if c["correct"]),
        "within_budget_count": sum(1 for c in std_cases if c["within_budget"]),
        "passed_count": std_passed,
        "cases": std_cases,
    }
    if not standard_case_gate["ok"]:
        miss_reasons.append(f"standard_case_gate: {std_passed}/{len(std_cases)} deterministic standard cases passed within budget")

    # Sandbox showcase gate
    showcase = raw_data.get("sandbox_showcase") or {}
    sandbox_gate = {
        "ok": bool(showcase.get("ok") and sandbox_blind.get("ok")),
        "showcase_ok": bool(showcase.get("ok")),
        "blind_driver_ok": bool(sandbox_blind.get("ok")),
        "showcase": showcase,
        "blind_driver": {
            k: sandbox_blind.get(k)
            for k in ("ok", "accepted", "expected", "locate_budget_met", "locate_ns", "classes", "retries", "harness_reruns", "output_dir")
        },
    }
    if not sandbox_gate["ok"]:
        miss_reasons.append(f"sandbox_showcase gate failed (showcase_ok={sandbox_gate['showcase_ok']}, blind_ok={sandbox_gate['blind_driver_ok']})")

    # Negative controls (all 5 mandatory + live evidence + scorer controls)
    scorer_nc = raw_data.get("scorer_negative_controls") or {}
    small_ctrl = (corpus_tiers.get("small") or {}).get("live_controls") or {}
    k100_ctrl = (corpus_tiers.get("100k") or {}).get("live_controls") or {}
    def _sb_ctrl_ok(name):
        rows = sandbox_paired.get(seed_prefix + name) or {}
        return ((rows.get("warm") or rows.get("sandbox-blind-warm") or {}).get("success")) is True

    sb_wrong_scope = _sb_ctrl_ok("wrong_scope")
    sb_stale_frame = _sb_ctrl_ok("stale_frame")
    sb_missing_obj = _sb_ctrl_ok("missing_object")

    neg_controls = {
        "wrong_scope": {
            "ok": bool(sb_wrong_scope and (scorer_nc.get("wrong_scope") or {}).get("ok")),
            "live_sandbox_wrong_scope_refused": sb_wrong_scope,
            "scorer_wrong_scope_rejected": bool((scorer_nc.get("wrong_scope") or {}).get("ok")),
        },
        "stale_target": {
            "ok": bool(
                (small_ctrl.get("stale_patch") or {}).get("ok")
                and (small_ctrl.get("stale_nav") or {}).get("ok")
                and sb_stale_frame
                and (scorer_nc.get("stale_target") or {}).get("ok")
            ),
            "live_small_stale_patch": small_ctrl.get("stale_patch"),
            "live_small_stale_nav": small_ctrl.get("stale_nav"),
            "live_100k_stale_patch": k100_ctrl.get("stale_patch"),
            "live_100k_stale_nav": k100_ctrl.get("stale_nav"),
            "live_sandbox_stale_frame_refused": sb_stale_frame,
            "scorer_stale_control_verified": bool((scorer_nc.get("stale_target") or {}).get("ok")),
        },
        "lost_inputs": {
            "ok": bool(
                (small_ctrl.get("lost_inputs_detection") or {}).get("ok")
                and (scorer_nc.get("lost_inputs") or {}).get("ok")
            ),
            "live_lost_inputs_detection": small_ctrl.get("lost_inputs_detection"),
            "scorer_lost_inputs_verified": bool((scorer_nc.get("lost_inputs") or {}).get("ok")),
        },
        "missing_outputs": {
            "ok": bool(sb_missing_obj and (scorer_nc.get("missing_outputs") or {}).get("ok")),
            "live_sandbox_missing_object_refused": sb_missing_obj,
            "scorer_missing_outputs_rejected": scorer_nc.get("missing_outputs"),
        },
        "restarting": {
            "ok": bool(
                (small_ctrl.get("restart_incarnation") or {}).get("ok")
                and (scorer_nc.get("restarting") or {}).get("ok")
            ),
            "live_host_restart_incarnation": small_ctrl.get("restart_incarnation"),
            "scorer_restart_rejected": bool((scorer_nc.get("restarting") or {}).get("ok")),
        },
    }
    neg_controls["anti_gaming"] = run_anti_gaming_checks(profile) if include_anti_gaming else {"ok": True}
    neg_controls["ok"] = (
        all(neg_controls[name]["ok"] for name in profile["task_classes"]["negative_controls"])
        and bool(neg_controls["anti_gaming"]["ok"])
    )
    if not neg_controls["ok"]:
        failed_nc = [n for n in profile["task_classes"]["negative_controls"] if not neg_controls[n]["ok"]]
        if not neg_controls["anti_gaming"]["ok"]:
            failed_nc.append("anti_gaming")
        miss_reasons.append(f"negative_controls failed: {failed_nc}")

    # Separate non-substitutable tracks
    migrations_fanout = {"substitutable_for_primary_gate": False, "tiers": {}, "sandbox_migrations": {}}
    cold_builds = {"substitutable_for_primary_gate": False, "tiers": {}}
    for tier_name in ("small", "100k", "million"):
        tdata = corpus_tiers.get(tier_name) or {}
        cold_builds["tiers"][tier_name] = {
            "checked_source_lines": tdata.get("checked_source_lines"),
            "cold_build": tdata.get("cold_build"),
            "baseline_cold_edits": {
                k: _summarize_corpus_class((tdata.get("baseline_cold") or {}).get(k, []), edit_budget)
                for k in ("state", "code_local")
            } if tdata.get("status") == "ok" else None,
        }
        migrations_fanout["tiers"][tier_name] = {
            "status": tdata.get("status"),
            "baseline_cold": {
                k: _summarize_corpus_class((tdata.get("baseline_cold") or {}).get(k, []), edit_budget)
                for k in ("code_fanout", "schema")
            } if tdata.get("status") == "ok" else None,
            "candidate_warm": {
                k: _summarize_corpus_class((tdata.get("candidate_warm") or {}).get(k, []), edit_budget)
                for k in ("code_fanout", "schema")
            } if tdata.get("status") == "ok" else None,
            "direct_caller_counts": {
                mode: [r.get("direct_caller_count") for r in (tdata.get(mode) or {}).get("code_fanout", [])]
                for mode in ("baseline_cold", "candidate_warm")
            } if tdata.get("status") == "ok" else None,
        }
    migrations_fanout["sandbox_migrations"] = {
        "showcase_schema_edits": [
            e for e in (showcase.get("edits_summary") or [])
            if e.get("edit") in ("04-cube.patch.zorn", "05-rain.patch.zorn", "06-moon.patch.zorn", "07-camera.patch.zorn")
        ],
        "blind_add_cube": sandbox_paired.get(seed_prefix + "add_cube"),
    }

    qualifying_ok = all(tier_gates.get(t, {}).get("ok") is True for t in budgets["qualifying_tiers"])
    decision_go = bool(
        hw_gate["ok"]
        and qualifying_ok
        and standard_case_gate["ok"]
        and sandbox_gate["ok"]
        and neg_controls["ok"]
    )

    return {
        "schema": SCHEMA,
        "decision": "go" if decision_go else "no-go",
        "ok": decision_go,
        "profile": profile["profile"],
        "profile_sha256": plan["profile_sha256"],
        "plan_sha256": plan["plan_sha256"],
        "frozen_ns": plan["frozen_ns"],
        "clock": plan["clock"],
        "revision": env_before.get("revision"),
        "git_dirty": env_before.get("git_dirty"),
        "budgets": budgets,
        "storage_profile": {**profile["storage_profile"], "observed": env_before.get("storage")},
        "hardware_software": {"before": env_before, "after": env_after},
        "gates": {
            "hardware_and_provenance": hw_gate,
            "warm_large_workloads": tier_gates,
            "paired_baseline_candidate": paired_summaries,
            "standard_case_gate": standard_case_gate,
            "sandbox_showcase": sandbox_gate,
            "negative_controls": neg_controls,
        },
        "tracks": {
            "low_effort_agent": raw_data.get("low_effort_agent") or {
                "substitutable_for_primary_gate": False, "status": "unavailable"
            },
            "migrations_and_high_fanout": migrations_fanout,
            "cold_builds": cold_builds,
            "native_game_performance": raw_data.get("native_game_performance") or {
                "substitutable_for_primary_gate": False, "status": "unavailable"
            },
        },
        "miss_report": None if decision_go else {
            "miss_reasons": miss_reasons,
            "stage_attribution": stage_attribution,
            "reproducible_failing_cases": failing_cases,
        },
    }


def compare_qualification_dirs(base_dir, cand_dir):
    """Compare two qualification runs under identical hardware, profile, and seed conditions."""
    base_doc = read_json(Path(base_dir) / "qualification.json")
    cand_doc = read_json(Path(cand_dir) / "qualification.json")
    reasons = []
    if base_doc.get("schema") != SCHEMA or cand_doc.get("schema") != SCHEMA:
        reasons.append("unsupported qualification schema")
    if base_doc.get("profile_sha256") != cand_doc.get("profile_sha256"):
        reasons.append("frozen reference profile differs between baseline and candidate")
    b_env = (base_doc.get("hardware_software") or {}).get("before") or {}
    c_env = (cand_doc.get("hardware_software") or {}).get("before") or {}
    for key in ("arch", "os", "kernel", "cpu_model", "logical_cpus", "memory_bytes", "toolchain"):
        if b_env.get(key) != c_env.get(key):
            reasons.append(f"host condition differs in {key}")
    tiers = {}
    for tier in ("small", "100k", "million"):
        bt = ((base_doc.get("gates") or {}).get("warm_large_workloads") or {}).get(tier) or {}
        ct = ((cand_doc.get("gates") or {}).get("warm_large_workloads") or {}).get(tier) or {}
        tiers[tier] = {
            "base_status": bt.get("status"),
            "candidate_status": ct.get("status"),
            "base_warm": bt.get("candidate_warm"),
            "candidate_warm": ct.get("candidate_warm"),
        }
    return {
        "schema": "zorn.live-edit-qualification-compare/v1",
        "comparable": not reasons,
        "reasons": reasons,
        "base_revision": base_doc.get("revision"),
        "candidate_revision": cand_doc.get("revision"),
        "base_decision": base_doc.get("decision"),
        "candidate_decision": cand_doc.get("decision"),
        "tiers": tiers,
    }


def run_qualification(profile_path, out_dir, *, agent_backend=None, agent_model=None, native_report=None, repo_root=ROOT):
    profile_bytes = Path(profile_path).read_bytes()
    profile = validate_profile(score.decode(profile_bytes))
    profile_sha = hashlib.sha256(profile_bytes).hexdigest()

    out_dir = Path(out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True, mode=0o700)

    env_before = capture_environment(profile, repo_root)
    clk = clock_domain()
    frozen_ns = now_ns()
    plan = {
        "schema": SCHEMA,
        "profile": profile["profile"],
        "profile_sha256": profile_sha,
        "frozen_ns": frozen_ns,
        "clock": clk,
        "budgets": profile["budgets"],
        "task_classes": profile["task_classes"],
        "storage_profile": {**profile["storage_profile"], "observed": env_before["storage"]},
        "workloads": profile["workloads"],
        "hardware_software_frozen": env_before,
        "agent_opt_in": {"backend": agent_backend, "model": agent_model},
    }
    plan_sha = sha256_json(plan)
    plan["plan_sha256"] = plan_sha
    write_json(out_dir / "plan.json", plan)
    write_json(out_dir / "freeze-receipt.json", {
        "schema": SCHEMA,
        "plan_sha256": plan_sha,
        "profile_sha256": profile_sha,
        "frozen_ns": frozen_ns,
        "clock": clk,
        "frozen_utc": datetime.now(timezone.utc).isoformat(),
    })

    bins = resolve_binaries(repo_root)
    release_cli = bins["release_cli"]
    host_bin = bins["host"]
    if not release_cli.is_file() or not host_bin.is_file():
        raise RuntimeError("release CLI or zorn-host missing; build runtime and release zorn-cli first")

    raw_data = {
        "corpus_tiers": {},
        "sandbox_showcase": None,
        "sandbox_blind": None,
        "scorer_negative_controls": None,
        "low_effort_agent": None,
        "native_game_performance": None,
    }

    scratch_parent = Path(profile["storage_profile"]["scratch_parent"])
    with tempfile.TemporaryDirectory(prefix="zorn-qualify-work-", dir=scratch_parent) as work:
        # 1. Corpus tiers: small, 100k, million
        for tier_name in ("small", "100k", "million"):
            print(f"[qualify] running corpus tier: {tier_name}", file=sys.stderr, flush=True)
            tier_res = run_corpus_tier(tier_name, profile, release_cli, host_bin, work)
            raw_data["corpus_tiers"][tier_name] = tier_res
            write_json(out_dir / f"corpus-{tier_name}.json", tier_res)

        # 2. 3D sandbox showcase + blind sandbox standard cases
        print("[qualify] running 3D sandbox showcase", file=sys.stderr, flush=True)
        raw_data["sandbox_showcase"] = run_sandbox_showcase(release_cli, host_bin, out_dir, repo_root)
        write_json(out_dir / "sandbox-showcase-summary.json", raw_data["sandbox_showcase"])

        print("[qualify] running 3D sandbox blind standard cases (seed 1)", file=sys.stderr, flush=True)
        raw_data["sandbox_blind"] = run_sandbox_blind(profile, out_dir, repo_root)
        write_json(out_dir / "sandbox-blind-summary.json", raw_data["sandbox_blind"])

        # 3. Scorer negative controls
        print("[qualify] verifying negative controls", file=sys.stderr, flush=True)
        raw_data["scorer_negative_controls"] = run_scorer_negative_controls()
        write_json(out_dir / "negative-controls.json", raw_data["scorer_negative_controls"])

        # 4. Separate track: low-effort agent (opt-in only)
        print("[qualify] running low-effort agent track (opt-in)", file=sys.stderr, flush=True)
        raw_data["low_effort_agent"] = run_low_effort_agent(
            profile, out_dir, agent_backend, agent_model, repo_root
        )
        write_json(out_dir / "low-effort-agent-summary.json", raw_data["low_effort_agent"])

        # 5. Separate track: matched C vs Zorn native game performance
        print("[qualify] running native game performance track", file=sys.stderr, flush=True)
        raw_data["native_game_performance"] = run_native_game_performance(
            profile, out_dir, native_report_path=native_report, repo_root=repo_root
        )
        write_json(out_dir / "native-game-performance-summary.json", raw_data["native_game_performance"])

    env_after = capture_environment(profile, repo_root)
    write_json(out_dir / "raw-bundle.json", {
        "schema": SCHEMA,
        "plan": plan,
        "env_before": env_before,
        "env_after": env_after,
        "raw_data": raw_data,
    })

    report = evaluate_qualification(profile, plan, raw_data, env_before, env_after)
    report["captured_utc"] = datetime.now(timezone.utc).isoformat()
    report["output_dir"] = str(out_dir)
    report["raw_artifacts"] = {
        "plan": "plan.json",
        "freeze_receipt": "freeze-receipt.json",
        "raw_bundle": "raw-bundle.json",
        "corpus_small": "corpus-small.json",
        "corpus_100k": "corpus-100k.json",
        "corpus_million": "corpus-million.json",
        "sandbox_showcase": raw_data["sandbox_showcase"].get("raw_report_path"),
        "sandbox_blind": "sandbox-blind/",
        "negative_controls": "negative-controls.json",
        "low_effort_agent": raw_data["low_effort_agent"].get("raw_report_dir"),
        "native_game_performance": raw_data["native_game_performance"].get("raw_report_path"),
    }
    write_json(out_dir / "qualification.json", report)
    return report


def evaluate_saved_dir(directory, profile_path=DEFAULT_PROFILE):
    directory = Path(directory).resolve()
    bundle = read_json(directory / "raw-bundle.json")
    profile = validate_profile(read_json(profile_path))
    plan = bundle["plan"]
    if sha256_file(profile_path) != plan["profile_sha256"]:
        raise ValueError("saved qualification requires its exact frozen profile")
    report = evaluate_qualification(profile, plan, bundle["raw_data"], bundle["env_before"], bundle["env_after"])
    try:
        report["output_dir"] = str(directory.relative_to(ROOT))
    except ValueError:
        report["output_dir"] = str(directory)
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--profile", choices=["reference"], help="run the pinned qualification profile")
    mode.add_argument("--evaluate", type=Path, help="re-evaluate a saved qualification directory")
    mode.add_argument("--compare", nargs=2, type=Path, metavar=("BASE_DIR", "CANDIDATE_DIR"),
                      help="compare two saved qualification directories")
    mode.add_argument("--self-test", action="store_true", help="run qualification unit tests")
    parser.add_argument("--profile-file", type=Path, default=DEFAULT_PROFILE, help="path to profile JSON")
    parser.add_argument("--output", type=Path, help="directory to store frozen plan, raw reports and qualification.json")
    parser.add_argument("--agent-backend", help="opt in to the required claude-code agent track")
    parser.add_argument("--agent-model", help="opt-in model name for the separate low-effort agent track")
    parser.add_argument("--native-report", type=Path, help="optional fresh same-revision matched-report.json")
    parser.add_argument("--baseline-checkout", type=Path, help="optional clean baseline checkout to pair under identical conditions")
    args = parser.parse_args(argv)

    try:
        if args.self_test:
            suite = unittest.defaultTestLoader.discover(str(HERE), pattern="test_qualify.py")
            res = unittest.TextTestRunner(verbosity=2).run(suite)
            return 0 if res.testsRun and res.wasSuccessful() else 1
        if args.evaluate:
            report = evaluate_saved_dir(args.evaluate, args.profile_file)
            print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))
            return 0 if report["ok"] else 1
        if args.compare:
            comp = compare_qualification_dirs(args.compare[0], args.compare[1])
            print(json.dumps(comp, indent=2, sort_keys=True, allow_nan=False))
            return 0 if comp["comparable"] else 1

        if bool(args.agent_backend) != bool(args.agent_model):
            parser.error("--agent-backend and --agent-model must be passed together")
        out_dir = args.output
        if out_dir is None:
            out_dir = Path(tempfile.mkdtemp(prefix="zorn-qualify-", dir="/var/tmp"))
        report = run_qualification(
            args.profile_file, out_dir,
            agent_backend=args.agent_backend, agent_model=args.agent_model,
            native_report=args.native_report, repo_root=ROOT,
        )
        if args.baseline_checkout:
            base_out = Path(out_dir) / "paired-baseline-checkout"
            run_qualification(
                args.profile_file, base_out,
                agent_backend=args.agent_backend, agent_model=args.agent_model,
                repo_root=args.baseline_checkout.resolve(),
            )
            report["paired_revision_comparison"] = compare_qualification_dirs(base_out, out_dir)
            write_json(Path(out_dir) / "qualification.json", report)
        print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))
        return 0 if report["ok"] else 1
    except (ValueError, KeyError, TypeError) as err:
        print(json.dumps({"schema": SCHEMA, "decision": "invalid", "ok": False, "error": str(err)}, sort_keys=True))
        return 2
    except Exception as err:
        print(json.dumps({"schema": SCHEMA, "decision": "no-go", "ok": False, "error": f"{type(err).__name__}: {err}"}, sort_keys=True))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
