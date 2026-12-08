#!/usr/bin/env python3
"""Blind no-model controller runner for held-out 3D Sandbox scenes.

Implements the frozen plan/trace protocol (`bench/live-edit/PROTOCOL.md`,
`zorn.live-edit/v1`) so `driver.py --game sandbox`, `score.py`, and
`regression.py` score and compare the sandbox workload alongside Grid Runner.
"""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import secrets
import select
import socketserver
import subprocess as sp
import sys
import tempfile
import threading
import time
import unittest

HERE = Path(__file__).resolve().parent
LIVE_EDIT = HERE.parent
if str(LIVE_EDIT) not in sys.path:
    sys.path.insert(0, str(LIVE_EDIT))

import grid_baseline as gb  # noqa: E402
import score  # noqa: E402
from sandbox_cases import scenes  # noqa: E402
from sandbox_cases.grader import (  # noqa: E402
    EDITED, ORIGINAL, PARTIAL, PROTECTED, WRONG, SandboxGrader, SandboxReading,
)

ROOT, CLI, MS = gb.ROOT, gb.CLI, gb.MS
CLIENT = HERE / "client.py"
X11_SRC = ROOT / "examples/sandbox/tests/x11.c"
PICK_FRONTEND = ROOT / "compiler/target/debug/sandbox-pick"
PICK_MANIFEST = ROOT / "examples/sandbox/pick/frontend/Cargo.toml"
ROWS = (("baseline", "none"), ("cold", "cold"), ("warm", "warm"))
PROFILES = {"smoke": dict(dev=[1], held_out=1), "full": dict(dev=[1, 2], held_out=3)}
SETTINGS = dict(tick_ms=scenes.TICK_MS, frame_grace_ms=90, poll_ms=5, stall_ms=350, timeout_ms=6000)
LOCATE_BUDGET_NS = 1_000_000_000
PROXY_METHODS = {
    "inspect", "source", "history", "state", "eval", "exec", "patch",
    "eval_prepare", "eval_run", "eval_release",
}
HARNESS_GAP = re.compile(r"matched frame observations|timed out after|missed delivery frame|did not start")
REFERENCE_ATTEMPTS = 3
TRIAL_ATTEMPTS = 2
MATCHED_FRAME_PERCENT = 85

now, encode, digest, write = gb.now, gb.encode, gb.digest, gb.write


def state_scope(text):
    """Extract the exact state place written by an `exec` unit."""
    places = sorted(set(re.findall(r"(?<![\w.])(state(?:\.\w+)+)\s*=", text)))
    if not places:
        return "<unknown>"
    if len(places) == 1:
        return places[0]
    parts = [p.split(".") for p in places]
    prefix = []
    for col in zip(*parts):
        if len(set(col)) != 1:
            break
        prefix.append(col[0])
    return ".".join(prefix) or "<unknown>"


def classify_state_scope(owner, variant):
    """Independently classify a written state path using the variant's private schema."""
    nm = variant.names
    w, mats, ov, spd = nm["world"], nm["materials"], nm["material_override"], nm["speed"]
    if owner.endswith(f".{ov}"):
        return f"instance:{owner}"
    if owner.startswith(f"state.{w}.{mats}."):
        return f"shared_asset:{owner}"
    if owner.endswith(f".{spd}"):
        return f"behaviour_parameter:{owner}"
    return f"unknown:{owner}"


def _extract_struct_fields(source, struct_name):
    m = re.search(rf"(?m)^struct {re.escape(struct_name)} \{{([\s\S]*?)^\}}", source)
    if not m:
        return None
    return re.findall(r"(?m)^\s*(\w+)\s*:\s*([^,\n]+?),?\s*$", m.group(1))


def patch_binding_owner(text, scope_kind):
    """Extract the target owner declared in a submitted patch text."""
    if scope_kind == "new_entity":
        m = re.search(r"migrate\s+(\w+)#[a-f0-9]+\s*->\s*\1\s*\(\w+\)\s*\{\s*return\s+\1\s*\{\s*(\w+)\s*:", text)
        if m:
            return f"{m.group(1)}.{m.group(2)}"
        return "<unknown>"
    return gb.patch_scope(text)


def schema_scope(before, after, variant):
    """Independently verify a new-entity schema migration and return `new_entity:<State>.<field>`."""
    state_ty = variant.names["Sandbox"]
    cell = variant.names["sandbox"]
    before_fields = _extract_struct_fields(before, state_ty)
    after_fields = _extract_struct_fields(after, state_ty)
    if not before_fields or not after_fields:
        return "schema:<missing-state-struct>"
    if after_fields[:len(before_fields)] != before_fields or len(after_fields) != len(before_fields) + 1:
        return "schema:<unexpected-field-diff>"
    added_field, added_type = after_fields[-1]
    if added_type != variant.names["Entity"]:
        return f"schema:<wrong-field-type:{added_type}>"
    # Verify only lifecycle hooks (init/step) changed among pre-existing functions.
    defn = re.compile(r"(?m)^fn ([\w.:]+)\([^\n]*\{\n[\s\S]*?^\}\n")
    left = {m[1]: m[0] for m in defn.finditer(before)}
    right = {m[1]: m[0] for m in defn.finditer(after)}
    modified_existing = {name for name in left if right.get(name) != left[name]}
    if not modified_existing <= {f"{cell}.init", f"{cell}.step"}:
        return f"schema:<unexpected-fn-changes:{','.join(sorted(modified_existing))}>"
    return f"new_entity:{state_ty}.{added_field}"


def read_window_trace(path):
    """Return latest `(seq, present_ns)` from `zorn-window --trace` JSONL."""
    latest_seq = 0
    latest_ns = None
    try:
        with open(path, "r", encoding="utf-8") as fh:
            for line in fh:
                if not line.endswith("\n"):
                    continue
                try:
                    rec = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if rec.get("stage") == "window_frame":
                    seq = int(rec.get("seq", 0))
                    if seq >= latest_seq:
                        latest_seq = seq
                        latest_ns = int(rec.get("present_ns", 0))
    except FileNotFoundError:
        pass
    return latest_seq, latest_ns


def _normalize_override(val, bc_field):
    if val is None:
        return None
    if isinstance(val, dict) and "some" in val and isinstance(val["some"], dict):
        inner = val["some"]
        return {"base_color": inner.get(bc_field), "emissive": inner.get("emissive")}
    return val


def _normalize_materials(mats, bc_field):
    if not isinstance(mats, dict):
        return {}
    return {
        k: {"base_color": v.get(bc_field), "emissive": v.get("emissive")}
        for k, v in mats.items() if isinstance(v, dict)
    }


def read_state_summary(host, variant, extra_field=None):
    """Read compact typed state summary through the variant's private field names."""
    nm = variant.names
    w, mats, ov, bc, spd = nm["world"], nm["materials"], nm["material_override"], nm["base_color"], nm["speed"]
    world_val = host.call("state", path=w, depth=6)["value"]
    summary = {
        "closed": host.call("state", path="closed")["value"],
        "display_error": host.call("state", path="display_error")["value"],
        "window": host.call("state", path="window")["value"],
        "world": {
            "materials": _normalize_materials(world_val[mats], bc),
            "car_override": _normalize_override(world_val["car"][ov], bc),
            "person_override": _normalize_override(world_val["person"][ov], bc),
            "trunk_a_override": _normalize_override(world_val["tree_a_trunk"][ov], bc),
            "trunk_b_override": _normalize_override(world_val["tree_b_trunk"][ov], bc),
            "car_phase": world_val["car"]["path"]["phase"],
            "person_phase": world_val["person"]["path"]["phase"],
            "car_pos": world_val["car"]["transform"]["position"],
            "person_pos": world_val["person"]["transform"]["position"],
            "sun_pos": world_val["sun"]["transform"]["position"],
            "time_of_day": world_val["time_of_day"],
        },
    }
    # Read pre-existing cube or newly migrated entity if present on root state.
    root_top = host.call("state", depth=1)["value"]
    c_field = nm["cube_field"]
    if isinstance(root_top, dict) and c_field in root_top:
        cval = host.call("state", path=c_field, depth=5)["value"]
        summary["cube"] = {
            "name": cval["name"]["text"],
            "speed": cval[spd],
            "rotation_y": cval["transform"]["rotation"]["y"],
            "mesh": cval["mesh"],
        }
    if extra_field and isinstance(root_top, dict) and extra_field in root_top:
        nval = host.call("state", path=extra_field, depth=5)["value"]
        summary["new_entity"] = {
            "name": nval["name"]["text"],
            "speed": nval[spd],
            "rotation_y": nval["transform"]["rotation"]["y"],
            "mesh": nval["mesh"],
        }
    return summary


def read_ids(host):
    """Read the exact 320x180 pixel ID plane (`image.ids`) for reference runs."""
    total = 320 * 180
    out = []
    for offset in range(0, total, 4096):
        chunk = host.call("state", path="image.ids", offset=offset, limit=min(4096, total - offset))["value"]
        out.extend(chunk)
    if len(out) != total:
        raise RuntimeError(f"expected {total} image.ids entries, got {len(out)}")
    return out


class SandboxGame:
    """One live running sandbox instance with private Xvfb, window provider and X11 oracle."""

    def __init__(self, stack, directory, x11_bin, settings, bundle, variant):
        self.variant = variant
        self.settings = settings
        self.directory = directory
        directory.mkdir(mode=0o700)
        self.trace_path = directory / "window-trace.jsonl"
        self.cap_path = directory / "capture.rgb"
        self.env = dict(
            os.environ,
            SDL_VIDEODRIVER="x11",
            SDL_RENDER_DRIVER="software",
            ZORN_RUNTIME_DIR=str(directory / "rt"),
            XAUTHORITY=str(directory / "auth"),
            ZORN_HOST=str(ROOT / "runtime/build/zorn-host"),
            ZORN_WINDOW_SOCKET=str(directory / "w.sock"),
        )
        (directory / "rt").mkdir(mode=0o700)
        script = """
. "$1"
trap 'kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid"; exit' TERM INT
xvfb_start "$2" -screen 0 640x480x24 -nolisten tcp -noreset || exit 1
printf '%s %s\\n' "$xvfb_display" "$xvfb_pid"
wait "$xvfb_pid"
"""
        display = sp.Popen(
            ["sh", "-c", script, "xvfb", str(ROOT / "tests/e2e/lib/xvfb.sh"), str(directory)],
            stdout=sp.PIPE, text=True,
        )
        stack.callback(display.stdout.close)
        stack.callback(gb.stop, display)
        if not select.select([display.stdout], [], [], 12)[0]:
            raise RuntimeError("private Xvfb did not become ready")
        self.env["DISPLAY"], xid_pid = display.stdout.readline().split()
        self.xvfb = int(xid_pid)
        self.x11_cmd = [str(x11_bin), xid_pid]

        win_bin = ROOT / "providers/window/build/zorn-window"
        log = stack.enter_context((directory / "window.log").open("wb"))
        provider = sp.Popen(
            [str(win_bin), "--trace", str(self.trace_path)],
            env=self.env, stdout=log, stderr=sp.STDOUT,
        )
        stack.callback(gb.stop, provider)
        self.window_pid = provider.pid
        sock_addr = Path(self.env["ZORN_WINDOW_SOCKET"])
        ready = now() + 3000 * MS
        while not sock_addr.is_socket():
            if provider.poll() is not None or now() >= ready:
                raise RuntimeError("window provider did not start")
            time.sleep(0.01)

        cleanup = ROOT / "tests/e2e/lib/runtime_cleanup.py"
        stack.callback(
            sp.run, [sys.executable, "-IB", str(cleanup), str(CLI), str(directory / "rt")],
            env=self.env, stdout=sp.DEVNULL, check=True, timeout=20,
        )
        started = json.loads(gb.checked(
            [str(CLI), "--json", "run", str(bundle), "--detach", "--paused", "--grant", "window",
             "--tick-ms", str(settings["tick_ms"]), "--dt", "nominal"],
            env=self.env,
        ))["result"]
        self.address = Path(started["socket"])
        self.pid = started["pid"]
        self.host = stack.enter_context(gb.Host(self.address))
        self.xid = gb.checked([*self.x11_cmd, "find"], env=self.env).decode().strip()
        # Verify the X11 oracle rejects a foreign window ID.
        foreign = sp.run(
            [*self.x11_cmd, "capture", "1", str(directory / "foreign.rgb")],
            env=self.env, capture_output=True, timeout=3,
        )
        if foreign.returncode == 0:
            raise RuntimeError("X11 oracle accepted a foreign window ID")
        self.session = self.identity()

    def identity(self):
        return {
            "host": gb.incarnation(self.pid),
            "window": self.xid,
            "xvfb": gb.incarnation(self.xvfb),
            "window_worker": gb.worker(self.window_pid),
            "host_socket_inode": gb.inode(self.address),
        }

    def capture_x11(self):
        out = gb.checked([*self.x11_cmd, "capture", self.xid, str(self.cap_path)], env=self.env)
        stamp = int(out.decode().strip())
        return stamp, self.cap_path.read_bytes()

    def probe(self, frame_no, info, want_ids=False, extra_field=None):
        grace = now() + self.settings["frame_grace_ms"] * MS
        seq, present_ns = read_window_trace(self.trace_path)
        while seq < frame_no and now() < grace:
            time.sleep(0.002)
            seq, present_ns = read_window_trace(self.trace_path)
        if seq != frame_no:
            return None
        at, rgb = self.capture_x11()
        state = read_state_summary(self.host, self.variant, extra_field=extra_field)
        ids = read_ids(self.host) if want_ids else None
        seq_after, _ = read_window_trace(self.trace_path)
        final_frame = self.host.call("state", path="frames")["value"]
        final = self.host.call("inspect", brief=True)
        if (seq_after != frame_no or final_frame != frame_no
                or final["generation"] != info["generation"]
                or final["history"]["last_seq"] != info["history"]["last_seq"]):
            return None
        return SandboxReading(frame_no, final["tick"], at, present_ns, final, state, rgb, ids)

    def play(self, target_frames, deliver=None, deliver_frame=None, timed_out=None,
             want_ids=False, extra_field=None):
        self.host.call("resume")
        readings, restarts = [], []
        last_frame = 0
        last_advance = now()
        stalled = False
        stalls = 0
        delivered = False
        deadline = now() + (target_frames + 20) * self.settings["tick_ms"] * MS
        while now() < deadline:
            try:
                ident = self.identity()
                if ident != self.session:
                    restarts.append(ident)
                    break
            except (OSError, RuntimeError) as err:
                restarts.append(str(err))
                break
            info = self.host.call("inspect", brief=True)
            if info["status"] != "running":
                raise RuntimeError(f"expected running sandbox, got {info['status']}")
            frame_no = self.host.call("state", path="frames")["value"]
            if frame_no == 0:
                time.sleep(self.settings["poll_ms"] / 1000)
                continue
            if now() - last_advance > self.settings["stall_ms"] * MS and not stalled:
                stalls += 1
                stalled = True
            if frame_no != last_frame:
                last_advance, stalled = now(), False
                last_frame = frame_no
                # Deliver immediately at the start of `deliver_frame` so the controller
                # gets almost the entire tick slot before the next frame advances.
                if deliver and not delivered and readings and frame_no >= deliver_frame:
                    if deliver_frame > 1 and frame_no > deliver_frame and deliver_frame < 10:
                        raise RuntimeError(f"missed delivery frame {deliver_frame}, already at {frame_no}")
                    deliver(frame_no)
                    delivered = True
            if readings and frame_no == readings[-1].frame:
                time.sleep(self.settings["poll_ms"] / 1000)
                continue
            reading = self.probe(frame_no, info, want_ids=want_ids, extra_field=extra_field)
            if not reading:
                continue
            readings.append(reading)
            if frame_no >= target_frames or (timed_out and timed_out(reading.at)):
                return readings, stalls, restarts
        raise RuntimeError(f"observer lost frame coverage or original session: {restarts}")


class Proxy(socketserver.ThreadingUnixStreamServer):
    """Timestamp and allow-list every host RPC exchange during the request window."""

    def __init__(self, path, host):
        super().__init__(str(path), Relay)
        path.chmod(0o600)
        self.host = host
        self.events = []
        self.lock = threading.Lock()
        self.deadline = 1 << 62
        self.closing = False


class Relay(socketserver.StreamRequestHandler):
    def handle(self):
        try:
            with gb.Host(self.server.host) as target:
                target.socket.settimeout(20)
                for line in self.rfile:
                    request = json.loads(line)
                    method = request["method"]
                    if method not in PROXY_METHODS:
                        return
                    if method != "eval_release" and now() >= self.server.deadline:
                        return
                    began = now()
                    raw = target.exchange(line)
                    ended = now()
                    if not raw:
                        return
                    reply = json.loads(raw)
                    event = dict(
                        method=method, start_ns=began, end_ns=ended, ok=reply["ok"],
                        sent_bytes=len(line), received_bytes=len(raw),
                    )
                    if method == "source" and reply["ok"]:
                        event["bytes"] = len(reply["result"]["text"].encode())
                    if method in ("patch", "exec"):
                        event["base"] = request["params"].get("base_ir_hash")
                        event["reply"] = reply
                    with self.server.lock:
                        self.server.events.append(event)
                    self.wfile.write(raw)
        except (BrokenPipeError, ConnectionResetError, TimeoutError, OSError):
            if not self.server.closing:
                return


class PickSession:
    """Prepared `sandbox-pick` frontend kept warm per trial for sub-ms `pick(frame, x, y)`."""

    def __init__(self, proxy_socket, env):
        self.proc = sp.Popen(
            [str(PICK_FRONTEND), str(proxy_socket)],
            env=env, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE, text=True, bufsize=1,
        )
        if not select.select([self.proc.stdout], [], [], 20)[0]:
            self.close()
            raise RuntimeError("sandbox-pick frontend did not become ready")
        ready = self.proc.stdout.readline()
        if not ready or not json.loads(ready).get("ready"):
            err = self.proc.stderr.read()
            self.close()
            raise RuntimeError(f"sandbox-pick startup failed: {ready!r} {err}")

    def pick(self, frame, x, y, timeout=5.0):
        self.proc.stdin.write(json.dumps({"frame": int(frame), "x": int(x), "y": int(y)}, separators=(",", ":")) + "\n")
        self.proc.stdin.flush()
        if not select.select([self.proc.stdout], [], [], max(0.01, timeout))[0]:
            raise TimeoutError("sandbox-pick timed out")
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError("sandbox-pick exited unexpectedly")
        return json.loads(line)

    def close(self):
        for stream in (self.proc.stdin, self.proc.stdout, self.proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        gb.stop(self.proc)


class SandboxBroker:
    """Serve the blind controller's authorized tool calls through the proxy socket."""

    def __init__(self, folder, target, env, index_dir, windows, picker):
        self.folder, self.target, self.env = folder, str(target), env
        self.index_dir = index_dir
        self.windows = windows
        self.picker = picker
        self.rpc = None
        self.tools = []
        self.stages = dict.fromkeys(score.EDIT_STAGES)
        self.binding = None
        self.delivered = 0
        self.index_bytes = 0
        self.index_build_ns = 0
        self.deadline = None
        self.text = None
        self.scope_kind = None

    def open(self):
        self.rpc = gb.Host(Path(self.target))

    def close(self):
        if self.rpc is not None:
            self.rpc.__exit__(None, None, None)
            self.rpc = None

    def grant(self):
        return {"windows": list(self.windows), "index": self.index_dir is not None}

    def _remaining(self):
        rem = (self.deadline - now()) / 1e9
        if rem <= 0:
            raise TimeoutError
        return rem

    def cli(self, command, *args):
        result = sp.run(
            [str(CLI), "--json", command, self.target, *map(str, args)],
            env=self.env, cwd=self.folder, capture_output=True, timeout=self._remaining(),
        )
        return json.loads(result.stdout)

    def host_rpc(self, method, **params):
        self.rpc.socket.settimeout(self._remaining())
        raw = self.rpc.exchange(encode(dict(v=1, id="broker", method=method, params=params)))
        if not raw:
            raise TimeoutError
        return json.loads(raw)

    @staticmethod
    def refusal(code, message):
        return {"ok": False, "error": {"code": code, "message": message}}

    def handle(self, message):
        at = now()
        tool = message.get("tool")
        journal = dict(tool=tool, start_ns=at)
        self.tools.append(journal)
        reply = self.serve(tool, message, journal, at)
        journal["end_ns"] = now()
        journal["ok"] = reply.get("ok")
        if not reply.get("ok"):
            journal["error"] = reply.get("error")
        return reply

    def serve(self, tool, message, journal, at):
        if tool == "inspect":
            envelope = self.host_rpc("inspect", brief=True)
            if envelope.get("ok"):
                r = envelope["result"]
                envelope["result"] = {
                    k: r[k] for k in ("generation", "ir_hash", "cell_name", "state_type", "state_type_hash")
                }
            return envelope
        if tool == "source":
            if self.index_dir is not None:
                return self.refusal("E_NAVIGATION_DENIED", "indexed rows must use query, not full source")
            envelope = self.host_rpc("source")
            if envelope.get("ok"):
                r = envelope["result"]
                envelope["result"] = {"text": r["text"], "ir_hash": r["ir_hash"]}
            return envelope
        if tool == "query":
            args = message.get("args")
            if self.index_dir is None:
                return self.refusal("E_NAVIGATION_DENIED", "this row has no navigation index")
            if not isinstance(args, list) or not all(isinstance(a, str) for a in args) or any(
                    a in ("--index-dir", "--workspace", "--request") for a in args):
                return self.refusal("E_BAD_REQUEST", "query arguments")
            envelope = self.cli("query", *args, "--index-dir", self.index_dir)
            if envelope.get("ok"):
                result = envelope["result"]
                transfer, index = result["transfer"], result["index"]
                self.index_bytes += transfer["index_bytes_read"] + transfer["source_bytes_read"]
                if index["outcome"] != "loaded":
                    self.index_build_ns += index["elapsed_us"] * 1000
                journal["index"] = index["outcome"]
                envelope["result"] = {"response": result["response"]}
            return envelope
        if tool == "pick":
            frame, x, y = message.get("frame"), message.get("x"), message.get("y")
            if not all(type(v) is int for v in (frame, x, y)):
                return self.refusal("E_BAD_REQUEST", "pick arguments")
            envelope = self.picker.pick(frame, x, y, timeout=self._remaining())
            if envelope.get("ok"):
                v = envelope["result"]["value"]
                journal["pick"] = dict(frame=frame, x=x, y=y, status=v.get("status"),
                                       entity=v.get("object", {}).get("entity"))
            return envelope
        if tool == "state":
            params = {}
            if message.get("path"):
                params["path"] = str(message["path"])
            if message.get("depth") is not None:
                params["depth"] = int(message["depth"])
            if message.get("limit") is not None:
                params["limit"] = int(message["limit"])
            return self.host_rpc("state", **params)
        if tool in ("exec", "patch"):
            if self.text is not None:
                return self.refusal("E_BAD_REQUEST", "one edit per request")
            text = self.text = message["text"]
            scope_kind = self.scope_kind = str(message.get("scope_kind", "unknown"))
            self.stages["patch_ready"] = at
            owner = patch_binding_owner(text, scope_kind) if tool == "patch" else state_scope(text)
            self.binding = dict(at_ns=at, scope=f"{scope_kind}:{owner}")
            file = self.folder / "submitted.zorn"
            file.write_text(text, encoding="utf-8")
            if tool == "exec":
                envelope = self.cli("exec", "-f", file)
            else:
                verified = self.cli("verify", file)
                journal["verification"] = verified
                if not verified.get("ok"):
                    return verified
                self.stages["verified"] = now()
                envelope = self.cli("patch", file, "--probation-ticks", "0", "--snapshot", "full")
            journal["envelope"] = envelope
            return envelope
        return self.refusal("E_BAD_REQUEST", f"unknown tool {tool}")


def sandbox_cmd():
    """Isolated Bubblewrap command mounting only Python and the blind controller."""
    return [
        "bwrap", "--unshare-all", "--die-with-parent", "--clearenv",
        "--ro-bind", "/usr", "/usr", "--ro-bind", "/lib", "/lib", "--ro-bind", "/lib64", "/lib64",
        "--tmpfs", "/tmp", "--ro-bind", str(CLIENT), "/client.py",
        "--", "/usr/bin/python3", "-IB", "/client.py",
    ]


class SandboxClient:
    def __init__(self, proxy, broker, request, timeout_ns):
        self.proxy, self.broker = proxy, broker
        self.request = encode(request)
        self.hello = encode({"request": request, "grant": broker.grant()})
        self.timeout_ns = timeout_ns
        self.outcome, self.reason, self.retries = "error", None, 0
        self.arrival = self.deadline = self.finished = None
        self.thread = threading.Thread(target=self.run)

    def start(self, _frame_no):
        with self.proxy.lock:
            self.proxy.events.clear()
        self.arrival = now()
        self.deadline = self.proxy.deadline = self.broker.deadline = self.arrival + self.timeout_ns
        self.thread.start()

    def run(self):
        try:
            self.broker.open()
            with sp.Popen(sandbox_cmd(), stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as runner:
                try:
                    self.converse(runner)
                finally:
                    gb.stop(runner)
                    self.stderr = runner.stderr.read().decode(errors="replace")
        except (sp.TimeoutExpired, TimeoutError):
            self.outcome = "timeout"
        except (OSError, RuntimeError, ValueError, KeyError) as error:
            self.failure = str(error)
        finally:
            self.broker.close()
        self.finished = min(now(), self.deadline)
        if self.finished == self.deadline:
            self.outcome = "timeout"

    def converse(self, runner):
        runner.stdin.write(self.hello)
        runner.stdin.flush()
        while True:
            if not select.select([runner.stdout], [], [], max(0, (self.deadline - now()) / 1e9))[0]:
                raise TimeoutError
            line = runner.stdout.readline(1024 * 1024)
            if not line:
                raise RuntimeError("client exited without an outcome")
            message = json.loads(line)
            if "outcome" in message:
                self.outcome = message["outcome"]
                self.reason = message["reason"]
                self.retries = message["retries"]
                return
            reply = encode(self.broker.handle(message))
            self.broker.delivered += len(reply)
            runner.stdin.write(reply)
            runner.stdin.flush()


def make_sample(trial, gold, variant, game, client, reads, references, stalls, restarts, before):
    broker = client.broker
    after = game.host.call("source")
    history = game.host.call("history")["entries"]
    publications = [
        entry for entry in history
        if entry["seq"] > reads[0].info["history"]["last_seq"]
        and entry["status"] in ("active", "superseded", "applied")
        and entry["kind"] in ("patch", "exec", "rollback")
    ]
    with client.proxy.lock:
        events = list(client.proxy.events)
    mutations = [event for event in events if event["method"] in ("patch", "exec")]
    writes = [event for event in mutations if event["ok"]]
    edits, commit = [], None
    integrity = len(publications) == len(writes) and len(writes) <= 1
    if mutations:
        wire = mutations[0]
        if wire["method"] == "exec":
            broker.stages["verified"] = wire["start_ns"]
        else:
            broker.stages["built"] = wire["start_ns"]
    if len(writes) == len(publications) == 1:
        wire, entry = writes[0], publications[0]
        integrity &= wire["method"] == entry["kind"] and wire["base"] == before["ir_hash"]
        if entry["kind"] == "exec":
            owner = state_scope(entry.get("source", ""))
            scope = classify_state_scope(owner, variant)
            edit_class = "state"
            integrity &= before == after and entry.get("source", "").strip() == broker.text.strip()
        elif entry["migrated"]:
            scope = schema_scope(before["text"], after["text"], variant)
            edit_class = "schema"
            integrity &= after["ir_hash"] == entry["ir_hash"] and entry["gen"] == wire["reply"]["result"]["new_gen"]
        else:
            owner = gb.code_scope(before["text"], after["text"])
            scope = f"producer:{owner}"
            edit_class = "code"
            integrity &= after["ir_hash"] == entry["ir_hash"] and entry["gen"] == wire["reply"]["result"]["new_gen"]
        commit = wire["end_ns"]
        edits.append({"at_ns": commit, "scope": scope, "class": edit_class})
        if commit <= client.deadline:
            broker.stages["committed"] = commit
        else:
            integrity = False
    if not mutations and before != after:
        integrity = False

    protected_changes = int(not integrity) + stalls
    grader = SandboxGrader(variant, gold)
    normalized = []
    ref_by_frame = {reading.frame: reading for reading in references}
    matched = sum(actual.frame in ref_by_frame for actual in reads)
    if matched * 100 < len(reads) * MATCHED_FRAME_PERCENT:
        raise RuntimeError(f"only {matched}/{len(reads)} matched frame observations")
    session = digest(encode(game.session))
    for actual in reads:
        reference = ref_by_frame.get(actual.frame)
        committed = commit is not None and actual.at >= commit
        effect, protected = grader.observe(actual, reference, committed)
        if reference is None and effect == EDITED:
            effect = PARTIAL
        protected_changes += not protected
        normalized.append(dict(
            observed_ns=actual.at, presented_ns=None, session=session,
            channel=trial["channel"], sha256=effect,
            protected_sha256=PROTECTED if protected else WRONG,
        ))
    rss = re.search(r"^VmHWM:\s+(\d+) kB", Path(f"/proc/{game.pid}/status").read_text(), re.M)
    metrics = dict.fromkeys((*score.METRICS, *score.AGENT_TIMES), 0)
    source_bytes = sum(event.get("bytes", 0) for event in events)
    metrics.update(
        stalls=stalls, dropped_inputs=0, tool_calls=len(broker.tools) + client.retries,
        peak_rss_bytes=int(rss[1]) * 1024 if rss else 0, bytes_returned=broker.delivered,
        bytes_read=source_bytes + broker.index_bytes, index_build_ns=broker.index_build_ns,
    )
    return dict(
        id=trial["id"], request_ns=client.arrival, request_sha256=digest(client.request),
        finished_ns=client.finished, outcome=client.outcome, binding=broker.binding,
        stages=broker.stages, visible_ack_ns=None, metrics=metrics,
        watch=dict(
            started_ns=reads[0].at, ended_ns=reads[-1].at, session_start=session,
            session_end=digest(encode(game.identity())), restarts=len(restarts), edits=edits,
            protected_changes=protected_changes, readings=normalized, triggered_ns=None,
        ),
    ), history


def retain_readings(folder, readings):
    write(folder / "readings.json", [r.evidence() for r in readings])


class SandboxRun:
    """One frozen sandbox benchmark run: variants, prebuilt bundles, references, trials, score."""

    def __init__(self, work, output, seeds, held_out, rows, settings):
        self.work, self.output, self.settings = work, output, settings
        self.seeds, self.held_out = seeds, held_out
        self.rows = [row for row in ROWS if row[0] in rows]

    def prepare(self):
        for command in (
            ["make", "build-compiler"],
            ["make", "-C", "providers/window"],
            ["cargo", "build", "--quiet", "--manifest-path", str(PICK_MANIFEST),
             "--target-dir", str(ROOT / "compiler/target")],
        ):
            sp.run(command, cwd=ROOT, check=True, stdout=sys.stderr)
        self.x11_bin = self.work / "sandbox-x11"
        cc = os.environ.get("CC", "cc").split()
        flags = gb.checked(["pkg-config", "--cflags", "--libs", "x11", "xtst"]).decode().split()
        gb.checked([
            *cc, "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
            str(X11_SRC), "-o", str(self.x11_bin), *flags,
        ])
        gb.checked([*sandbox_cmd()[:-1], "-c", "pass"])

        self.variants, self.gold, self.requests, self.bundles = {}, {}, {}, {}
        for seed in self.seeds:
            variant = scenes.SandboxVariant(seed)
            self.variants[seed] = variant
            self.bundles[seed] = {}
            hashes = {}
            for kind, with_cube in (("base", False), ("cube", True)):
                proj = variant.write_project(self.work / f"scene-{seed}-{kind}", with_cube=with_cube)
                checked = json.loads(gb.checked([str(CLI), "--json", "check", str(proj)]))["result"]
                bundle = self.work / f"scene-{seed}-{kind}.zornbundle"
                sp.run([str(CLI), "--json", "build", str(proj), "-o", str(bundle)],
                       cwd=ROOT, check=True, stdout=sp.DEVNULL)
                self.bundles[seed][kind] = bundle
                hashes[kind] = checked["ir_hash"]
            base = {"generation": 1, "ir_hash": hashes["base"]}
            cube_base = {"generation": 1, "ir_hash": hashes["cube"]}
            self.gold[seed] = dict(scenes.gold(variant), ir_hash=hashes["base"], cube_ir_hash=hashes["cube"])
            self.requests[seed] = scenes.requests(variant, base, cube_base)

        settings = dict(
            self.settings,
            probation_ticks=0,
            snapshot="full",
            dt="nominal",
            capture="Xvfb 320x180x24",
            peak_rss_scope="original host VmHWM",
            matched_frame_percent=MATCHED_FRAME_PERCENT,
            locate_budget_ns=LOCATE_BUDGET_NS,
            seeds=self.seeds,
            held_out=self.held_out,
            vocabulary=["instance_recolor", "shared_material", "producer_brightness", "behaviour_speed", "new_entity"],
            binaries={
                path.name: digest(path.read_bytes()) for path in (
                    CLI, ROOT / "runtime/build/zorn-host", self.x11_bin,
                    ROOT / "providers/window/build/zorn-window", PICK_FRONTEND,
                )
            },
        )
        files = [
            Path(__file__), CLIENT, HERE / "scenes.py", HERE / "grader.py",
            LIVE_EDIT / "score.py", X11_SRC,
            *(scenes.SANDBOX_DIR / rel for rel in scenes.SOURCES),
        ]
        components = {str(path.relative_to(ROOT)): digest(path.read_bytes()) for path in files}
        write(self.output / "inputs.json", {
            "components": components,
            "requests": {str(seed): reqs for seed, reqs in self.requests.items()},
            "scenes": {
                str(seed): {
                    "base": digest(encode(self.variants[seed].base_sources)),
                    "cube": digest(encode(self.variants[seed].cube_sources)),
                }
                for seed in self.seeds
            },
        })
        write(self.output / "gold.json", {str(seed): g for seed, g in self.gold.items()})
        revision = gb.checked(["git", "rev-parse", "HEAD"]).decode().strip()
        workload = digest((self.output / "inputs.json").read_bytes())
        common = [
            "window label 'visible' only",
            "brief inspect",
            "sandbox pick entry via prepared frontend",
            "typed state reads",
            "one verified exec or patch with probation 0",
            "standalone host grants window",
        ]
        discovery = {
            "none": "complete canonical live source",
            "cold": "navigation queries pinned to the observed base, empty index store",
            "warm": "navigation queries pinned to the observed base, index of the exact base published",
        }
        self.plan_rows = [
            dict(
                id=f"sandbox-blind-{name}", mode="structured", index=index, implementation="zorn",
                revision=revision, workload_sha256=workload,
                settings=dict(settings, client=digest(CLIENT.read_bytes())),
                permissions=[*common, discovery[index]],
            )
            for name, index in self.rows
        ]
        ns = os.stat("/proc/self/ns/time").st_ino
        boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        clock = {"source": "CLOCK_MONOTONIC", "domain": f"{digest(boot.encode())}/time:{ns}"}
        self.trials, trials = [], []
        for seed in self.seeds:
            for case in scenes.CASES:
                g = self.gold[seed]["cases"][case]
                for (name, _), row in zip(self.rows, self.plan_rows):
                    trial = dict(
                        id=f"s{seed}-{case}-{name}", row=row["id"], seed=seed,
                        timeout_ns=self.settings["timeout_ms"] * MS, **{"class": g["cls"]},
                        expect=g["expect"], scope=g["scope"], channel=g["channel"],
                        request_sha256=digest(encode(self.requests[seed][case])), scheduled_ns=0,
                        before_sha256=ORIGINAL,
                        after_sha256=EDITED if g["expect"] == "effect" else None,
                        protected_sha256=PROTECTED,
                    )
                    trials.append(trial)
                    self.trials.append((seed, case, name, trial))
        self.plan = dict(
            schema=score.SCHEMA, clock=clock, frozen_ns=now(), hardware=gb.hardware(),
            observer=dict(
                revision=digest(encode(components)),
                method="full 320x180 XGetImage capture, provider window-trace seq alignment and typed state",
            ),
            rows=self.plan_rows, trials=trials,
        )
        path = self.output / "plan.json"
        write(path, self.plan)
        self.plan_bytes = path.read_bytes()

    def target_frames(self, deliver_frame):
        return deliver_frame + self.settings["timeout_ms"] // self.settings["tick_ms"] + 6

    def references(self, seed):
        variant, refs = self.variants[seed], {}
        max_deliver = max(g["deliver_frame"] for g in self.gold[seed]["cases"].values())
        needed = self.target_frames(max_deliver)
        for kind in ("base", "cube"):
            folder = self.output / f"s{seed}-ref-{kind}"
            best = None
            for attempt in range(REFERENCE_ATTEMPTS):
                with ExitStack() as stack:
                    game = SandboxGame(
                        stack, self.work / f"r{seed}-{kind}-{attempt}", self.x11_bin,
                        self.settings, self.bundles[seed][kind], variant,
                    )
                    readings, stalls, restarts = game.play(needed, want_ids=True)
                    if stalls or restarts:
                        continue
                    covered = {r.frame for r in readings}
                    missing = sorted(set(range(1, needed + 1)) - covered)
                    if best is None or len(missing) < len(best[1]):
                        best = (readings, missing, attempt + 1, game.session)
                if best is not None and not best[1]:
                    break
            if best is None:
                raise RuntimeError(f"seed {seed}: reference {kind} stalled or restarted")
            readings, missing, attempts, session = best
            folder.mkdir()
            retain_readings(folder, readings)
            write(folder / "session.json", dict(session=session, attempts=attempts, missing_frames=missing))
            refs[kind] = readings
        return refs

    def trial(self, index, seed, case, row, trial, references, attempt=0):
        variant = self.variants[seed]
        g = self.gold[seed]["cases"][case]
        folder = self.output / trial["id"]
        folder.mkdir()
        extra_field = g["effect"]["field"] if (g["effect"] and g["effect"].get("kind") == "new_entity") else None
        with ExitStack() as stack:
            game = SandboxGame(
                stack, self.work / f"t{index}-{attempt}", self.x11_bin,
                self.settings, self.bundles[seed][g["scene"]], variant,
            )
            target = game.address
            index_dir, prime_ns = None, 0
            if row != "baseline":
                index_dir = self.work / f"t{index}-{attempt}-index"
                index_dir.mkdir(mode=0o700)
            if row == "warm":
                began = now()
                primed = json.loads(gb.checked(
                    [str(CLI), "--json", "query", str(target), "symbols", "pick", "--index-dir", str(index_dir)],
                    env=game.env,
                ))
                prime_ns = now() - began
                if not primed.get("ok") or not primed["result"]["index"]["published"]:
                    raise RuntimeError(f"index priming failed: {primed}")
            before = game.host.call("source")
            proxy = stack.enter_context(Proxy(self.work / f"t{index}-{attempt}.sock", target))
            server = threading.Thread(target=proxy.serve_forever, daemon=True)
            server.start()
            stack.callback(server.join)
            stack.callback(proxy.shutdown)
            picker = PickSession(proxy.server_address, game.env)
            stack.callback(picker.close)
            broker = SandboxBroker(
                folder, proxy.server_address, game.env,
                str(index_dir) if index_dir else None, [scenes.WINDOW], picker,
            )
            client = SandboxClient(proxy, broker, self.requests[seed][case], trial["timeout_ns"])
            try:
                reads, stalls, restarts = game.play(
                    self.target_frames(g["deliver_frame"]),
                    deliver=client.start,
                    deliver_frame=g["deliver_frame"],
                    timed_out=lambda at: client.deadline is not None and at >= client.deadline,
                    extra_field=extra_field,
                )
            finally:
                if client.thread.ident is not None:
                    client.thread.join()
            if client.arrival is None:
                raise RuntimeError("request was never delivered")
            retain_readings(folder, reads)
            sample, history = make_sample(
                trial, g, variant, game, client, reads, references[g["scene"]],
                stalls, restarts, before,
            )
            sample["metrics"]["index_build_ns"] += prime_ns
            write(folder / "runner.json", dict(
                session=game.session, tools=broker.tools, wire=proxy.events, history=history,
                outcome=client.outcome, reason=client.reason, retries=client.retries,
                index_prime_ns=prime_ns, failure=getattr(client, "failure", None),
                stderr=getattr(client, "stderr", ""),
            ))
            return sample, dict(reason=client.reason, retries=client.retries)

    def execute(self):
        self.prepare()
        trace = dict(schema=score.SCHEMA, plan_sha256=digest(self.plan_bytes), clock=self.plan["clock"], samples=[])
        write(self.output / "freeze.json", {"sha256": trace["plan_sha256"], "frozen_ns": self.plan["frozen_ns"]})
        write(self.output / "trace.json", trace)
        failures, notes, references = {}, {}, {}
        for index, (seed, case, row, trial) in enumerate(self.trials):
            if seed not in references:
                references[seed] = self.references(seed)
            print(f"blind sandbox: {trial['id']}", file=sys.stderr)
            rejected = []
            for attempt in range(TRIAL_ATTEMPTS):
                try:
                    sample, note = self.trial(index, seed, case, row, trial, references[seed], attempt)
                except (OSError, RuntimeError, ValueError, KeyError, sp.SubprocessError) as error:
                    write(self.output / trial["id"] / "rejected.json", {"error": str(error)})
                    rejected.append(str(error))
                    if attempt + 1 < TRIAL_ATTEMPTS and HARNESS_GAP.search(str(error)):
                        (self.output / trial["id"]).rename(self.output / f"{trial['id']}.attempt{attempt + 1}")
                        print(f"blind sandbox: {trial['id']} rerun after harness gap: {error}", file=sys.stderr)
                        continue
                    failures[trial["id"]] = str(error)
                else:
                    notes[trial["id"]] = dict(note, harness_reruns=rejected)
                    trace["samples"].append(sample)
                    write(self.output / "trace.json", trace)
                break
        if failures:
            raise RuntimeError(f"incomplete trial evidence: {json.dumps(failures, sort_keys=True)}")
        report = score.score(self.plan_bytes, trace)
        write(self.output / "score.json", report)
        return self.summarize(report, notes)

    def summarize(self, report, notes):
        verdicts = {
            item["id"]: item
            for row in report["rows"]
            for group in row["groups"].values()
            for item in group["samples"]
        }
        paired, expected = {}, True
        locate_by_row = {}
        for seed, case, row, trial in self.trials:
            g = self.gold[seed]["cases"][case]
            verdict = verdicts[trial["id"]]
            if "smoke_outcome" in g:
                good = verdict["outcome"] == g["smoke_outcome"] and not verdict["success"]
            else:
                good = verdict["success"]
            expected &= good
            if verdict["binding_ns"] is not None:
                locate_by_row.setdefault(row, []).append(verdict["binding_ns"])
            metrics = verdict["metrics"]
            paired.setdefault(f"s{seed}/{case}", {})[row] = dict(
                outcome=verdict["outcome"], success=verdict["success"], expected=good,
                reasons=verdict["reasons"], latency_ns=verdict["latency_ns"], binding_ns=verdict["binding_ns"],
                runner_elapsed_ns=verdict["runner_elapsed_ns"], bytes_read=metrics["bytes_read"],
                bytes_returned=metrics["bytes_returned"], tool_calls=metrics["tool_calls"],
                index_build_ns=metrics["index_build_ns"], **notes.get(trial["id"], {}),
            )
        classes = {}
        for row in report["rows"]:
            for group, data in row["groups"].items():
                summary = data["summary"]
                classes.setdefault(row["id"], {})[group] = {
                    key: summary[key] for key in (
                        "trials", "outcomes", "eligible", "successful", "success_rate", "within_1000ms", "score",
                        "controls", "controls_passed", "ambiguity_rate", "latency_ns", "binding_ns",
                        "warm_binding_budget_met",
                    )
                }
                classes[row["id"]][group]["bytes_read"] = summary["metrics"]["bytes_read"]
                classes[row["id"]][group]["tool_calls"] = summary["metrics"]["tool_calls"]
        locate_ns = {row: score.distribution(vals) for row, vals in sorted(locate_by_row.items())}
        locate_budget_met = all(
            dist["p95"] is not None and dist["p95"] <= LOCATE_BUDGET_NS
            for dist in locate_ns.values()
        ) and bool(locate_ns)
        retries, reruns = {}, {}
        for seed, case, row, trial in self.trials:
            retries[row] = retries.get(row, 0) + notes.get(trial["id"], {}).get("retries", 0)
            reruns[row] = reruns.get(row, 0) + len(notes.get(trial["id"], {}).get("harness_reruns", ()))
        summary = dict(
            accepted=report["accepted"], expected=expected, locate_budget_met=locate_budget_met,
            locate_ns=locate_ns, seeds=self.seeds, held_out=self.held_out, classes=classes,
            retries=retries, harness_reruns=reruns, paired=paired,
            track="structured: deterministic sandbox intent resolver without a model; "
                  "plain natural-language nouns/colours mapped via pick entries, live entity names and navigation queries",
        )
        write(self.output / "paired.json", summary)
        return report["accepted"] and expected and locate_budget_met, summary


def run_cli(args):
    """Entry point delegated from `bench/live-edit/driver.py --game sandbox`."""
    if args.self_test:
        suite = unittest.defaultTestLoader.discover(str(LIVE_EDIT), pattern="test_sandbox_cases.py")
        return 0 if unittest.TextTestRunner().run(suite).wasSuccessful() else 1
    profile = PROFILES[args.profile]
    dev = [int(s) for s in args.seeds.split(",")] if args.seeds else profile["dev"]
    count = profile["held_out"] if args.held_out is None else args.held_out
    held_out = sorted({secrets.randbelow(2**31) + 1000 for _ in range(count)} - set(dev))
    rows = set(args.rows.split(","))
    if not rows <= {name for name, _ in ROWS}:
        raise ValueError(f"--rows takes a subset of {[name for name, _ in ROWS]}")
    output = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="zorn-blind-sandbox-"))
    if args.output:
        output.mkdir(mode=0o700)
    try:
        with tempfile.TemporaryDirectory(prefix="zorn-sandbox-work-", dir="/tmp") as work:
            ok, summary = SandboxRun(Path(work), output, dev + held_out, held_out, rows, SETTINGS).execute()
        print(json.dumps(dict(
            ok=ok, evidence=str(output), accepted=summary["accepted"],
            expected=summary["expected"], locate_budget_met=summary["locate_budget_met"],
            locate_ns=summary["locate_ns"], seeds=summary["seeds"], held_out=held_out,
            retries=summary["retries"], harness_reruns=summary["harness_reruns"],
            classes=summary["classes"],
            trials={
                key: {
                    row: {k: v[k] for k in ("outcome", "success", "binding_ns", "latency_ns", "reasons")}
                    for row, v in rows_.items()
                }
                for key, rows_ in summary["paired"].items()
            },
        ), sort_keys=True))
        return 0 if ok else 1
    except (OSError, ValueError, RuntimeError, sp.SubprocessError) as error:
        write(output / "rejected.json", {"error": str(error)})
        print(json.dumps(dict(ok=False, evidence=str(output), error=str(error))))
        return 1
