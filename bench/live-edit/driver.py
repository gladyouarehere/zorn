#!/usr/bin/env python3
"""Blind no-model controller benchmark on held-out Grid Runner scene variants.

The harness freezes a plan of seeded scene variants (renamed program, other
map and colours, wall/pickup lookalikes), the blind requests and the private
gold before any trial. Each trial starts a fresh variant on a private Xvfb with
the native window provider and PCM capture, replays real keys at the normal
tick period and runs `blind_client.py` alone in an empty filesystem namespace.
The client receives one typed request (an observed frame, point, region or
output, a typed operation and a scope) and reaches the game only through the
broker below: brief `inspect`, the `pick`/`tiles` entries, typed state, the
published navigation index (indexed rows) or the complete canonical source
(baseline row), and one verified `exec` or `patch`.

The grader (`grade_grid.py`) alone reads the gold. It checks every tile, the
siblings and lookalikes, typed state, PCM and later ticks against the variant's
rules and the unedited replay, and reads the publication from the original
host's history. `score.py` scores the frozen plan and the independent trace.

Rows pair the same requests and edit permissions: `baseline` (index none,
full-source search), `cold` (the first query builds the index inside the
request window) and `warm` (an index of the exact base is published before the
request). The deterministic transform vocabulary is set_color, alternate_color,
scale_volume and step_multiplier; new hand-authored behaviour belongs to the
protocol's agent row and is not exercised here.
"""

import argparse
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
sys.path.insert(0, str(HERE / "tasks"))

import grid_baseline as gb  # noqa: E402
import grid_scenes as scenes  # noqa: E402
import score  # noqa: E402
from grade_grid import EDITED, ORIGINAL, PARTIAL, PROTECTED, WRONG, Grader, check_counterfactual  # noqa: E402

ROOT, CLI, MS = gb.ROOT, gb.CLI, gb.MS
CLIENT = HERE / "blind_client.py"
ROWS = (("baseline", "none"), ("cold", "cold"), ("warm", "warm"))
# Harness evidence gaps on a loaded host: missed observer ticks or a slow start.
HARNESS_GAP = re.compile(r"matched tick observations|timed out after")
REFERENCE_ATTEMPTS = 3
TRIAL_ATTEMPTS = 2
SETTINGS = dict(tick_ms=scenes.TICK_MS, frame_grace_ms=90, poll_ms=8, stall_ms=250, timeout_ms=6000)
PROFILES = {"smoke": dict(dev=[1], held_out=1), "full": dict(dev=[1, 2], held_out=3)}
PROXY_METHODS = {
    "inspect", "source", "history", "state", "eval", "exec", "patch",
    "eval_prepare", "eval_run", "eval_release",
}
now, encode, digest, write = gb.now, gb.encode, gb.digest, gb.write


def common_place(places, channels):
    """The whole place an edit wrote: the common prefix, without a colour channel."""
    if not places:
        return "<unknown>"
    parts = [place.split(".") for place in places]
    prefix = []
    for column in zip(*parts):
        if len(set(column)) != 1:
            break
        prefix.append(column[0])
    if len(prefix) > 2 and prefix[-1] in channels and all(len(p) == len(prefix) for p in parts):
        prefix.pop()
    return ".".join(prefix) or "<unknown>"


def state_scope(text, channels=()):
    places = re.findall(r"(?<![\w.])(state(?:\.\w+)+) = ", text)
    places += re.findall(r"bytes_set\(inout (state(?:\.\w+)+),", text)
    return common_place(sorted(set(places)), channels)


class GridGame(gb.Game):
    """The original session of one variant, read through the variant's field names.

    The session starts directly at the tick period, as grid_baseline.Game does.
    """

    def __init__(self, stack, directory, helper, settings, game_file, variant):
        self.variant, self.names = variant, variant.names
        directory.mkdir(mode=0o700)
        self.env = dict(os.environ, SDL_VIDEODRIVER="x11", SDL_RENDER_DRIVER="software",
                        ZORN_RUNTIME_DIR=str(directory / "rt"), XAUTHORITY=str(directory / "auth"),
                        ZORN_HOST=str(ROOT / "runtime/build/zorn-host"),
                        ZORN_WINDOW_SOCKET=str(directory / "w.sock"),
                        ZORN_SOUND_SOCKET=str(directory / "s.sock"))
        (directory / "rt").mkdir(mode=0o700)
        self.pcm = directory / "capture.pcm"
        self.pcm.touch(mode=0o600)
        script = """
. "$1"
trap 'kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid"; exit' TERM INT
xvfb_start "$2" -screen 0 640x480x24 -nolisten tcp -noreset || exit 1
printf '%s %s\\n' "$xvfb_display" "$xvfb_pid"
wait "$xvfb_pid"
"""
        display = sp.Popen(["sh", "-c", script, "xvfb", str(ROOT / "tests/e2e/lib/xvfb.sh"),
                            str(directory)], stdout=sp.PIPE, text=True)
        stack.callback(display.stdout.close)
        stack.callback(gb.stop, display)
        if not select.select([display.stdout], [], [], 12)[0]:
            raise RuntimeError("private Xvfb did not become ready")
        self.env["DISPLAY"], xid_pid = display.stdout.readline().split()
        self.xvfb = int(xid_pid)
        self.helper = [str(helper), self.env["DISPLAY"], xid_pid]
        self.providers = []
        for name, args in (("window", []), ("sound", ["--capture", str(self.pcm)])):
            binary = ROOT / f"providers/{name}/build/zorn-{name}"
            log = stack.enter_context((directory / f"{name}.log").open("wb"))
            service = sp.Popen([binary, *args], env=self.env, stdout=log, stderr=sp.STDOUT)
            stack.callback(gb.stop, service)
            self.providers.append(service.pid)
            address = Path(self.env[f"ZORN_{name.upper()}_SOCKET"])
            ready = now() + 3000 * MS
            while not address.is_socket():
                if service.poll() is not None or now() >= ready:
                    raise RuntimeError(f"{name} provider did not start")
                time.sleep(.01)
        cleanup = ROOT / "tests/e2e/lib/runtime_cleanup.py"
        stack.callback(sp.run, [sys.executable, "-IB", cleanup, CLI, directory / "rt"],
                       env=self.env, stdout=sp.DEVNULL, check=True, timeout=20)
        started = json.loads(gb.checked([CLI, "--json", "run", game_file, "--detach",
                                         "--grant", "window,sound", "--tick-ms", str(settings["tick_ms"])],
                                        env=self.env))["result"]
        self.address = Path(started["socket"])
        self.pid = started["pid"]
        self.host = stack.enter_context(gb.Host(self.address))
        self.xid = gb.checked([*self.helper, "find"], env=self.env).decode().strip()
        self.session = self.identity()
        if sp.run([*self.helper, "sample", "1"], env=self.env, capture_output=True, timeout=3).returncode == 0:
            raise RuntimeError("X11 oracle accepted a foreign window ID")
        self.x11 = sp.Popen([*self.helper, "watch", self.xid], env=self.env, stdin=sp.PIPE, stdout=sp.PIPE)
        stack.callback(self.x11.stdout.close)
        stack.callback(self.x11.stdin.close)
        stack.callback(gb.stop, self.x11)
        self.settings = settings
        self.input_events = []

    def probe(self, tick, info, relative, inputs):
        n = self.names
        state = self.host.call("state", limit=768)["value"]
        state[n["tone"]] = self.host.call("state", path=n["tone"], limit=4096)["value"]
        pixels = state[n["pixels"]]["hex"]
        submitted = "".join(pixels[i:i + 6] for i in range(0, len(pixels), 8))
        grace = now() + self.settings["frame_grace_ms"] * MS
        frame = self.x11_call("sample")
        while frame != submitted and now() < grace:
            time.sleep(.002)
            frame = self.x11_call("sample")
        pcm = self.pcm.read_bytes()
        at = now()
        final = self.host.call("inspect", brief=True)
        if final["tick"] != tick or final["generation"] != info["generation"] or (
                final["history"]["last_seq"] != info["history"]["last_seq"]):
            return None
        return gb.Reading(relative, tick, at, final, state, frame, pcm, inputs)

    def play(self, replay, count, deliver=None, deliver_tick=0, timed_out=None):
        keys = dict(replay)
        previous_tick = anchor = None
        last_tick = now()
        stalled = delivered = False
        stalls = dropped = 0
        readings, restarts = [], []
        deadline = now() + (count + 15) * self.settings["tick_ms"] * MS
        while now() < deadline:
            try:
                identity = self.identity()
                if identity != self.session:
                    restarts.append(identity)
                    break
            except (OSError, RuntimeError) as error:
                restarts.append(str(error))
                break
            info = self.host.call("inspect", brief=True)
            if info["status"] != "running":
                raise RuntimeError(f"expected advancing ticks, got {info['status']}")
            tick = info["tick"]
            relative = tick - anchor if anchor is not None else 0
            if now() - last_tick > self.settings["stall_ms"] * MS and not stalled:
                stalls += 1
                stalled = True
            if tick != previous_tick:
                last_tick, stalled = now(), False
                previous_tick = tick
                if relative in keys:
                    if self.x11_call(f"key {keys[relative]}") != "ok":
                        raise RuntimeError("X11 keyboard delivery failed")
                    self.input_events.append(dict(tick=tick, relative=relative, key=keys[relative], at_ns=now()))
            if readings and tick == readings[-1].tick:
                time.sleep(self.settings["poll_ms"] / 1000)
                continue
            previous = readings[-1].relative if readings else 0
            inputs = tuple((index + 1, keys[index]) for index in range(previous, relative) if index in keys)
            reading = self.probe(tick, info, relative, inputs)
            if not reading:
                continue
            if readings:
                delivered_inputs = (reading.state[self.names["input_count"]]
                                    - readings[-1].state[self.names["input_count"]])
                dropped += abs(len(inputs) - delivered_inputs)
            else:
                anchor = tick
            readings.append(reading)
            if deliver and not delivered and reading.relative >= deliver_tick:
                deliver(reading)
                delivered = True
            if relative >= count or (timed_out and timed_out(reading.at)):
                return readings, stalls, dropped, restarts
        raise RuntimeError(f"observer lost tick coverage or original session: {restarts}")


class Proxy(socketserver.UnixStreamServer):
    """Timestamp every host exchange the client causes, and allow only its tools' methods."""

    def __init__(self, path, host):
        super().__init__(str(path), Relay)
        path.chmod(0o600)
        self.host = host
        self.events = []
        self.deadline = 0


class Relay(socketserver.StreamRequestHandler):
    def handle(self):
        with gb.Host(self.server.host) as target:
            for line in self.rfile:
                request = json.loads(line)
                method = request["method"]
                if method not in PROXY_METHODS or (method != "eval_release" and now() >= self.server.deadline):
                    return
                began = now()
                raw = target.exchange(line)
                ended = now()
                reply = json.loads(raw)
                event = dict(method=method, start_ns=began, end_ns=ended, ok=reply["ok"],
                             sent_bytes=len(line), received_bytes=len(raw))
                if method == "source" and reply["ok"]:
                    event["bytes"] = len(reply["result"]["text"].encode())
                if method in ("patch", "exec"):
                    event["base"] = request["params"].get("base_ir_hash")
                    event["reply"] = reply
                self.server.events.append(event)
                self.wfile.write(raw)


class Broker:
    """Serve the client's tool requests with the ordinary CLI against the proxy socket."""

    def __init__(self, folder, target, env, index_dir, windows, channels):
        self.folder, self.target, self.env = folder, str(target), env
        self.index_dir = index_dir
        self.windows, self.channels = windows, channels
        self.tools = []
        self.stages = dict.fromkeys(score.EDIT_STAGES)
        self.binding = None
        self.delivered = 0
        self.index_bytes = 0
        self.index_build_ns = 0
        self.deadline = None
        self.text = None
        self.base = None
        self.committed = False
        self.edit_tool = None

    def grant(self):
        return {"windows": list(self.windows), "index": self.index_dir is not None}

    def cli(self, command, *args):
        remaining = max(.001, (self.deadline - now()) / 1e9)
        result = sp.run([CLI, "--json", command, self.target, *map(str, args)], env=self.env, cwd=self.folder,
                        capture_output=True, timeout=remaining)
        return json.loads(result.stdout)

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
            envelope = self.cli("inspect", "--brief")
            if envelope["ok"]:
                envelope["result"] = {key: envelope["result"][key] for key in ("generation", "ir_hash")}
            return envelope
        if tool == "source":
            envelope = self.cli("source")
            if envelope["ok"]:
                envelope["result"] = {key: envelope["result"][key] for key in ("text", "ir_hash")}
            return envelope
        if tool == "query":
            args = message.get("args")
            if self.index_dir is None:
                return self.refusal("E_NAVIGATION_DENIED", "this row has no navigation index")
            if not isinstance(args, list) or not all(isinstance(a, str) for a in args) or any(
                    a in ("--index-dir", "--workspace", "--request") for a in args):
                return self.refusal("E_BAD_REQUEST", "query arguments")
            envelope = self.cli("query", *args, "--index-dir", self.index_dir)
            if envelope["ok"]:
                result = envelope["result"]
                transfer, index = result["transfer"], result["index"]
                self.index_bytes += transfer["index_bytes_read"] + transfer["source_bytes_read"]
                if index["outcome"] != "loaded":
                    self.index_build_ns += index["elapsed_us"] * 1000
                journal["index"] = index["outcome"]
                envelope["result"] = {"response": result["response"]}
            return envelope
        if tool == "call":
            fn, args = message.get("fn"), message.get("args")
            if not isinstance(fn, str) or not isinstance(args, list):
                return self.refusal("E_BAD_REQUEST", "call arguments")
            envelope = self.cli("call", fn, *(json.dumps(a) for a in args))
            journal["call"] = dict(fn=fn, args=args, value=envelope.get("result", {}).get("value"))
            return envelope
        if tool == "state":
            path = message.get("path")
            limit = message.get("limit")
            return self.cli("state", "--path", path, *(("--limit", int(limit)) if limit is not None else ()))
        if tool in ("exec", "patch"):
            # One committed edit per request. A rejected submission changes
            # nothing, so the editor may correct it from the diagnostics.
            if self.committed:
                return self.refusal("E_BAD_REQUEST", "one edit per request")
            text = self.text = message["text"]
            self.stages = dict.fromkeys(score.EDIT_STAGES, None)
            self.stages["patch_ready"] = at
            scope = gb.patch_scope(text) if tool == "patch" else state_scope(text, self.channels)
            self.binding = dict(at_ns=at, scope=scope)
            self.edit_tool = tool
            file = self.folder / "submitted.zorn"
            file.write_text(text)
            if tool == "exec":
                envelope = self.cli("exec", "-f", file)
            else:
                verified = self.cli("verify", file)
                journal["verification"] = verified
                if not verified["ok"]:
                    return verified
                self.stages["verified"] = now()
                envelope = self.cli("patch", file, "--probation-ticks", "0", "--snapshot", "full")
            journal["envelope"] = envelope
            self.committed = bool(envelope.get("ok"))
            return envelope
        return self.refusal("E_BAD_REQUEST", f"unknown tool {tool}")


def sandbox():
    # Only the interpreter and the client are visible. No checkout, display
    # sockets, gold, evidence, account configuration or host process namespace.
    return ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/usr", "/usr",
            "--ro-bind", "/lib", "/lib", "--ro-bind", "/lib64", "/lib64", "--tmpfs", "/tmp",
            "--ro-bind", str(CLIENT), "/client.py", "--", "/usr/bin/python3", "-IB", "/client.py"]


class Client:
    def __init__(self, proxy, broker, request, timeout_ns):
        self.proxy, self.broker = proxy, broker
        self.request = encode(request)
        self.hello = encode({"request": request, "grant": broker.grant()})
        self.timeout_ns = timeout_ns
        self.outcome, self.reason, self.retries = "error", None, 0
        self.arrival = self.deadline = None
        self.thread = threading.Thread(target=self.run)

    def start(self, _reading):
        self.arrival = now()
        self.deadline = self.proxy.deadline = self.broker.deadline = self.arrival + self.timeout_ns
        self.thread.start()

    def run(self):
        try:
            with sp.Popen(sandbox(), stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as runner:
                try:
                    self.converse(runner)
                finally:
                    gb.stop(runner)
                    self.stderr = runner.stderr.read().decode(errors="replace")
        except (sp.TimeoutExpired, TimeoutError):
            self.outcome = "timeout"
        except (OSError, RuntimeError, ValueError, KeyError) as error:
            self.failure = str(error)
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
                self.outcome, self.reason, self.retries = message["outcome"], message["reason"], message["retries"]
                return
            reply = encode(self.broker.handle(message))
            self.broker.delivered += len(reply)
            runner.stdin.write(reply)
            runner.stdin.flush()


COMMENT_LINE = re.compile(r"(?m)^[ \t]*//.*\n")
DEFINED = re.compile(r"(?m)^fn ([\w.:]+)\(")


def helper_scope(scope, before):
    """Drop functions the base lacks: a producer patch may add helpers (DESIGN.md §8.8.2)."""
    defined = set(DEFINED.findall(before))
    return ",".join(name for name in scope.split(",") if name in defined or name.startswith("<"))


DEFINITION = re.compile(r"(?m)^fn ([\w.:]+)\([^\n]*\{\n[\s\S]*?^\}\n")


def code_edit_scope(before, after):
    """Changed existing functions and top-level declarations; added helpers, comments and blank lines are not scope."""
    before, after = COMMENT_LINE.sub("", before), COMMENT_LINE.sub("", after)
    left = {match[1]: match[0] for match in DEFINITION.finditer(before)}
    right = {match[1]: match[0] for match in DEFINITION.finditer(after)}
    changed = [name for name in sorted(left) if left[name] != right.get(name)]
    def top(text):
        return re.sub(r"\n[ \t]*(?=\n)", "", DEFINITION.sub("", text)).strip()
    if top(before) != top(after):
        changed.append("<top-level>")
    return ",".join(changed) or "<unchanged>"


def make_sample(trial, gold, variant, game, client, reads, references, stalls, dropped, restarts, before):
    broker = client.broker
    after = game.host.call("source")
    history = game.host.call("history")["entries"]
    publications = [entry for entry in history if entry["seq"] > reads[0].info["history"]["last_seq"]
                    and entry["status"] in ("active", "superseded", "applied")
                    and entry["kind"] in ("patch", "exec", "rollback")]
    mutations = [event for event in client.proxy.events if event["method"] in ("patch", "exec")]
    writes = [event for event in mutations if event["ok"]]
    edits, commit = [], None
    integrity = len(publications) == len(writes) and len(writes) <= 1
    if broker.binding is not None and broker.edit_tool == "patch":
        broker.binding["scope"] = helper_scope(broker.binding["scope"], before["text"]) or "<unknown>"
    # Stages belong to the last submission; earlier rejected attempts precede it.
    ready = broker.stages["patch_ready"]
    if mutations and ready is not None and mutations[-1]["start_ns"] >= ready:
        wire = mutations[-1]
        if wire["method"] == "exec":
            broker.stages["verified"] = wire["start_ns"]
        else:
            broker.stages["built"] = wire["start_ns"]
    if len(writes) == len(publications) == 1:
        wire, entry = writes[0], publications[0]
        integrity &= wire["method"] == entry["kind"] and wire["base"] == before["ir_hash"]
        if entry["kind"] == "exec":
            scope = state_scope(entry.get("source", ""), variant.channels)
            edit_class = "state"
            integrity &= before == after and entry.get("source", "").strip() == broker.text.strip()
        else:
            scope = code_edit_scope(before["text"], after["text"])
            edit_class = "schema" if entry["migrated"] else "code"
            integrity &= after["ir_hash"] == entry["ir_hash"] and entry["gen"] == wire["reply"]["result"]["new_gen"]
        commit = wire["end_ns"]
        edits.append({"at_ns": commit, "scope": scope, "class": edit_class})
        if commit <= client.deadline:
            broker.stages["committed"] = commit
        else:
            integrity = False
    if not mutations and before != after:
        integrity = False

    protected_changes = int(not integrity) + dropped + stalls
    grader = Grader(variant, gold)
    normalized = []
    reference_ticks = {reading.relative: reading for reading in references}
    matched = sum(actual.relative in reference_ticks for actual in reads)
    if matched * 100 < (reads[-1].relative + 1) * gb.MATCHED_TICK_PERCENT:
        raise RuntimeError(f"only {matched} matched tick observations through tick {reads[-1].relative}")
    previously_committed = False
    session = digest(encode(game.session))
    # Reading inputs are labelled with the relative tick after their delivery.
    early = frozenset(event["relative"] + 1 for event in game.input_events
                      if commit is not None and event["at_ns"] < commit)
    for actual in reads:
        reference = reference_ticks.get(actual.relative)
        committed = commit is not None and actual.at >= commit
        effect, protected = grader.observe(actual, reference, committed, early)
        if committed and not previously_committed and gold["channel"] in ("audio", "gameplay"):
            protected &= all(tick == actual.relative for tick, _ in actual.inputs)
        previously_committed = committed
        if reference is None and effect == EDITED:
            effect = PARTIAL
        for key in ("sound", "window"):
            protected &= actual.state[key] == reads[0].state[key]
        protected_changes += not protected
        normalized.append(dict(observed_ns=actual.at, presented_ns=None, session=session,
                               channel=trial["channel"], sha256=effect,
                               protected_sha256=PROTECTED if protected else WRONG))
    protected_changes += not grader.pcm.complete(reads[-1].pcm)
    rss = re.search(r"^VmHWM:\s+(\d+) kB", Path(f"/proc/{game.pid}/status").read_text(), re.M)
    metrics = dict.fromkeys((*score.METRICS, *score.AGENT_TIMES), 0)
    source_bytes = sum(event.get("bytes", 0) for event in client.proxy.events)
    metrics.update(stalls=stalls, dropped_inputs=dropped, tool_calls=len(broker.tools) + client.retries,
                   peak_rss_bytes=int(rss[1]) * 1024, bytes_returned=broker.delivered,
                   bytes_read=source_bytes + broker.index_bytes, index_build_ns=broker.index_build_ns)
    return dict(id=trial["id"], request_ns=client.arrival, request_sha256=digest(client.request),
                finished_ns=client.finished, outcome=client.outcome, binding=broker.binding,
                stages=broker.stages, visible_ack_ns=None, metrics=metrics,
                watch=dict(started_ns=reads[0].at, ended_ns=reads[-1].at, session_start=session,
                           session_end=digest(encode(game.identity())), restarts=len(restarts), edits=edits,
                           protected_changes=protected_changes, readings=normalized,
                           triggered_ns=None)), history


class Run:
    """One frozen plan: variants, requests, gold, trials and their evidence."""

    def __init__(self, work, output, seeds, held_out, rows, settings):
        self.work, self.output, self.settings = work, output, settings
        self.seeds, self.held_out = seeds, held_out
        self.rows = [row for row in ROWS if row[0] in rows]

    def prepare(self):
        for command in (["make", "build-compiler"], ["make", "-C", "providers/window"],
                        ["make", "-C", "providers/sound"]):
            sp.run(command, cwd=ROOT, check=True, stdout=sys.stderr)
        self.helper = real = self.work / "game-x11"
        cc = os.environ.get("CC", "cc").split()
        flags = gb.checked(["pkg-config", "--cflags", "--libs", "x11", "xtst"]).decode().split()
        gb.checked([*cc, "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                    str(gb.X11), "-o", str(real), *flags])
        gb.checked([*sandbox()[:-1], "-c", "pass"])
        self.variants, self.gold, self.requests, self.files = {}, {}, {}, {}
        for seed in self.seeds:
            variant = scenes.Variant(seed)
            file = self.work / f"scene-{seed}.zorn"
            file.write_text(variant.source)
            checked = json.loads(gb.checked([CLI, "--json", "check", file]))["result"]
            base = {"generation": 1, "ir_hash": checked["ir_hash"]}
            self.variants[seed], self.files[seed] = variant, file
            self.gold[seed] = dict(scenes.gold(variant), ir_hash=checked["ir_hash"])
            self.requests[seed] = scenes.requests(variant, base)
        settings = dict(self.settings, probation_ticks=0, snapshot="full", dt="nominal",
                        capture="Xvfb 640x480x24; S16LE stereo", peak_rss_scope="original host VmHWM",
                        matched_tick_percent=gb.MATCHED_TICK_PERCENT, seeds=self.seeds, held_out=self.held_out,
                        vocabulary=["set_color", "alternate_color", "scale_volume", "step_multiplier"],
                        base_game_sha256=digest(scenes.BASE_GAME.read_bytes()),
                        binaries={path.name: digest(path.read_bytes()) for path in
                                  (CLI, ROOT / "runtime/build/zorn-host", real,
                                   ROOT / "providers/window/build/zorn-window",
                                   ROOT / "providers/sound/build/zorn-sound")})
        files = [Path(__file__), CLIENT, HERE / "grade_grid.py", HERE / "grid_baseline.py", HERE / "score.py",
                 HERE / "grid_cases/grader.py", HERE / "tasks/grid_scenes.py", gb.X11, scenes.BASE_GAME]
        components = {str(path.relative_to(ROOT)): digest(path.read_bytes()) for path in files}
        write(self.output / "inputs.json", {"components": components, "requests": {
            str(seed): requests for seed, requests in self.requests.items()},
            "scenes": {str(seed): digest(self.files[seed].read_bytes()) for seed in self.seeds}})
        write(self.output / "gold.json", {str(seed): gold for seed, gold in self.gold.items()})
        revision = gb.checked(["git", "rev-parse", "HEAD"]).decode().strip()
        workload = digest((self.output / "inputs.json").read_bytes())
        common = ["window label 'visible' only", "brief inspect", "pick and tiles entries via call",
                  "typed state reads", "one verified exec or patch with probation 0",
                  "standalone host grants window,sound"]
        discovery = {"none": "complete canonical live source",
                     "cold": "navigation queries pinned to the observed base, empty index store",
                     "warm": "navigation queries pinned to the observed base, index of the exact base published"}
        self.plan_rows = [dict(id=f"grid-blind-{name}", mode="structured", index=index, implementation="zorn",
                               revision=revision, workload_sha256=workload,
                               settings=dict(settings, client=digest(CLIENT.read_bytes())),
                               permissions=[*common, discovery[index]]) for name, index in self.rows]
        ns = os.stat("/proc/self/ns/time").st_ino
        boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        clock = {"source": "CLOCK_MONOTONIC", "domain": f"{digest(boot.encode())}/time:{ns}"}
        self.trials, trials = [], []
        for seed in self.seeds:
            for case in scenes.CASES:
                gold = self.gold[seed]["cases"][case]
                for (name, _), row in zip(self.rows, self.plan_rows):
                    trial = dict(id=f"s{seed}-{case}-{name}", row=row["id"], seed=seed,
                                 timeout_ns=self.settings["timeout_ms"] * MS, **{"class": gold["cls"]},
                                 expect=gold["expect"], scope=gold["scope"], channel=gold["channel"],
                                 request_sha256=digest(encode(self.requests[seed][case])), scheduled_ns=0,
                                 before_sha256=ORIGINAL,
                                 after_sha256=EDITED if gold["expect"] == "effect" else None,
                                 protected_sha256=PROTECTED)
                    trials.append(trial)
                    self.trials.append((seed, case, name, trial))
        self.plan = dict(schema=score.SCHEMA, clock=clock, frozen_ns=now(), hardware=gb.hardware(),
                         observer=dict(revision=digest(encode(components)),
                                       method="full XGetImage tiles, PCM and typed state at matching ticks"),
                         rows=self.plan_rows, trials=trials)
        path = self.output / "plan.json"
        write(path, self.plan)
        self.plan_bytes = path.read_bytes()

    def ticks(self, deliver):
        return deliver + self.settings["timeout_ms"] // self.settings["tick_ms"] + 2

    def replays(self, variant):
        longest = max(gold["deliver_tick"] for gold in scenes.gold(variant)["cases"].values())
        return {"score": variant.score_replay(self.ticks(longest)), "vertical": scenes.VERTICAL,
                "late": scenes.LATE, "collect": variant.collect_replay()}

    def references(self, seed):
        variant, refs = self.variants[seed], {}
        longest = max(gold["deliver_tick"] for gold in self.gold[seed]["cases"].values())
        for name, replay in self.replays(variant).items():
            folder = self.output / f"s{seed}-replay-{name}"
            best = None
            # A loaded host can make the observer miss ticks. A reference is
            # recorded again until it covers every tick; the most complete
            # recording is kept, and its missing ticks stay recorded.
            for attempt in range(REFERENCE_ATTEMPTS):
                with ExitStack() as stack:
                    game = GridGame(stack, self.work / f"r{seed}-{name}-{attempt}", self.helper, self.settings,
                                    self.files[seed], variant)
                    readings, stalls, dropped, _ = game.play(replay, self.ticks(longest))
                    if stalls or dropped:
                        # A reference must deliver every key on its own tick.
                        continue
                    check_counterfactual(variant, readings)
                    if name == "score" and readings[-1].state[variant.names["score"]] < 4:
                        raise RuntimeError("score replay must show both parities after an early edit")
                    missing = sorted(set(range(readings[-1].relative + 1)) - {r.relative for r in readings})
                    if best is None or len(missing) < len(best[1]):
                        best = (readings, missing, attempt + 1, dict(session=game.session,
                                                                     input_events=game.input_events))
                if best is not None and not best[1]:
                    break
            if best is None:
                raise RuntimeError(f"seed {seed}: reference replay {name} lost input or stalled "
                                   f"in {REFERENCE_ATTEMPTS} recordings")
            readings, missing, attempts, session = best
            folder.mkdir()
            gb.retain(folder, readings)
            write(folder / "session.json", dict(session, attempts=attempts, missing_ticks=missing))
            refs[name] = readings
        return refs

    def trial(self, index, seed, case, row, trial, references, attempt=0):
        variant, gold = self.variants[seed], self.gold[seed]["cases"][case]
        folder = self.output / trial["id"]
        folder.mkdir()
        with ExitStack() as stack:
            game = GridGame(stack, self.work / f"t{index}-{attempt}", self.helper, self.settings,
                            self.files[seed], variant)
            target = game.address
            if gold.get("prepatch"):
                patch = folder / "prepatch.zorn"
                patch.write_text(scenes.prepatch(variant, self.gold[seed]["ir_hash"]))
                applied = json.loads(gb.checked([CLI, "--json", "patch", target, patch, "--probation-ticks", "0"],
                                                env=game.env))
                if not applied["ok"]:
                    raise RuntimeError(f"stale-base preparation failed: {applied}")
            index_dir, prime_ns = None, 0
            if row != "baseline":
                index_dir = self.work / f"t{index}-{attempt}-index"
                index_dir.mkdir(mode=0o700)
            if row == "warm":
                began = now()
                primed = json.loads(gb.checked([CLI, "--json", "query", target, "symbols", "pick",
                                                "--index-dir", index_dir], env=game.env))
                prime_ns = now() - began
                if not primed["ok"] or not primed["result"]["index"]["published"]:
                    raise RuntimeError(f"index priming failed: {primed}")
            before = game.host.call("source")
            proxy = stack.enter_context(Proxy(self.work / f"t{index}-{attempt}.sock", target))
            server = threading.Thread(target=proxy.serve_forever)
            server.start()
            stack.callback(server.join)
            stack.callback(proxy.shutdown)
            broker = Broker(folder, proxy.server_address, game.env, str(index_dir) if index_dir else None,
                            [scenes.WINDOW], variant.channels)
            client = Client(proxy, broker, self.requests[seed][case], trial["timeout_ns"])
            replay = self.replays(variant)[gold["replay"]]
            try:
                reads, stalls, dropped, restarts = game.play(
                    replay, self.ticks(gold["deliver_tick"]), client.start, gold["deliver_tick"],
                    lambda at: client.deadline is not None and at >= client.deadline)
            finally:
                if client.thread.ident is not None:
                    client.thread.join()
            if client.arrival is None:
                raise RuntimeError("request was never delivered")
            gb.retain(folder, reads)
            sample, history = make_sample(trial, gold, variant, game, client, reads, references[gold["replay"]],
                                          stalls, dropped, restarts, before)
            sample["metrics"]["index_build_ns"] += prime_ns
            write(folder / "runner.json", dict(
                session=game.session, tools=broker.tools, wire=proxy.events, history=history,
                outcome=client.outcome, reason=client.reason, retries=client.retries, index_prime_ns=prime_ns,
                input_events=game.input_events, failure=getattr(client, "failure", None),
                stderr=getattr(client, "stderr", "")))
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
            print(f"blind grid: {trial['id']}", file=sys.stderr)
            rejected = []
            for attempt in range(TRIAL_ATTEMPTS):
                try:
                    sample, note = self.trial(index, seed, case, row, trial, references[seed], attempt)
                except (OSError, RuntimeError, ValueError, KeyError, sp.SubprocessError) as error:
                    write(self.output / trial["id"] / "rejected.json", {"error": str(error)})
                    rejected.append(str(error))
                    # Only missing harness evidence is retried, never an outcome:
                    # the same request bytes run again on a fresh game.
                    if attempt + 1 < TRIAL_ATTEMPTS and HARNESS_GAP.search(str(error)):
                        (self.output / trial["id"]).rename(self.output / f"{trial['id']}.attempt{attempt + 1}")
                        print(f"blind grid: {trial['id']} rerun after harness gap: {error}", file=sys.stderr)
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
        verdicts = {item["id"]: item for row in report["rows"] for group in row["groups"].values()
                    for item in group["samples"]}
        paired, expected = {}, True
        for seed, case, row, trial in self.trials:
            gold = self.gold[seed]["cases"][case]
            verdict = verdicts[trial["id"]]
            if "smoke_outcome" in gold:
                good = verdict["outcome"] == gold["smoke_outcome"] and not verdict["success"]
            else:
                good = verdict["success"]
            expected &= good
            metrics = verdict["metrics"]
            paired.setdefault(f"s{seed}/{case}", {})[row] = dict(
                outcome=verdict["outcome"], success=verdict["success"], expected=good,
                reasons=verdict["reasons"], latency_ns=verdict["latency_ns"], binding_ns=verdict["binding_ns"],
                runner_elapsed_ns=verdict["runner_elapsed_ns"], bytes_read=metrics["bytes_read"],
                bytes_returned=metrics["bytes_returned"], tool_calls=metrics["tool_calls"],
                index_build_ns=metrics["index_build_ns"], **notes.get(trial["id"], {}))
        classes = {}
        for row in report["rows"]:
            for group, data in row["groups"].items():
                summary = data["summary"]
                classes.setdefault(row["id"], {})[group] = {
                    key: summary[key] for key in (
                        "trials", "outcomes", "eligible", "successful", "success_rate", "within_1000ms", "score",
                        "controls", "controls_passed", "ambiguity_rate", "latency_ns", "binding_ns",
                        "warm_binding_budget_met")}
                classes[row["id"]][group]["bytes_read"] = summary["metrics"]["bytes_read"]
                classes[row["id"]][group]["tool_calls"] = summary["metrics"]["tool_calls"]
        retries, reruns = {}, {}
        for seed, case, row, trial in self.trials:
            retries[row] = retries.get(row, 0) + notes.get(trial["id"], {}).get("retries", 0)
            reruns[row] = reruns.get(row, 0) + len(notes.get(trial["id"], {}).get("harness_reruns", ()))
        summary = dict(accepted=report["accepted"], expected=expected, seeds=self.seeds, held_out=self.held_out,
                       classes=classes, retries=retries, harness_reruns=reruns, paired=paired,
                       track="structured: deterministic transform vocabulary only; no natural-language "
                             "interpretation and no hand-authored behaviour (agent row)")
        write(self.output / "paired.json", summary)
        return report["accepted"] and expected, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--game", choices=["grid", "sandbox"], default="grid")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--profile", choices=sorted(PROFILES))
    mode.add_argument("--self-test", action="store_true")
    parser.add_argument("--seeds", help="comma-separated dev seeds, replacing the profile's")
    parser.add_argument("--held-out", type=int, help="number of fresh random seeds drawn at freeze time")
    parser.add_argument("--rows", default=",".join(name for name, _ in ROWS))
    parser.add_argument("--output", type=Path, help="new directory for the frozen plan and observations")
    args = parser.parse_args()
    if args.game == "sandbox":
        from sandbox_cases.runner import run_cli
        return run_cli(args)
    if args.self_test:
        suite = unittest.defaultTestLoader.discover(str(HERE), pattern="test_blind_driver.py")
        return 0 if unittest.TextTestRunner().run(suite).wasSuccessful() else 1
    profile = PROFILES[args.profile]
    dev = [int(s) for s in args.seeds.split(",")] if args.seeds else profile["dev"]
    count = profile["held_out"] if args.held_out is None else args.held_out
    # Held-out seeds come from the kernel at freeze time, after the client and
    # vocabulary are fixed, so no part of the client can be tuned to them.
    held_out = sorted({secrets.randbelow(2**31) + 1000 for _ in range(count)} - set(dev))
    rows = set(args.rows.split(","))
    if not rows <= {name for name, _ in ROWS}:
        parser.error(f"--rows takes a subset of {[name for name, _ in ROWS]}")
    output = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="zorn-blind-grid-"))
    if args.output:
        output.mkdir(mode=0o700)
    try:
        with tempfile.TemporaryDirectory(prefix="zorn-blind-", dir="/tmp") as work:
            ok, summary = Run(Path(work), output, dev + held_out, held_out, rows, SETTINGS).execute()
        print(json.dumps(dict(ok=ok, evidence=str(output), accepted=summary["accepted"],
                              expected=summary["expected"], seeds=summary["seeds"], held_out=held_out,
                              retries=summary["retries"], harness_reruns=summary["harness_reruns"],
                              classes=summary["classes"],
                              trials={key: {row: {k: v[k] for k in ("outcome", "success", "latency_ns", "reasons")}
                                            for row, v in rows_.items()}
                                      for key, rows_ in summary["paired"].items()}), sort_keys=True))
        return 0 if ok else 1
    except (OSError, ValueError, RuntimeError, sp.SubprocessError) as error:
        write(output / "rejected.json", {"error": str(error)})
        print(json.dumps(dict(ok=False, evidence=str(output), error=str(error))))
        return 1


if __name__ == "__main__":
    sys.exit(main())
