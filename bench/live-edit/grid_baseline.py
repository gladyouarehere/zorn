#!/usr/bin/env python3
"""Run the blind, unindexed Grid Runner benchmark against real X11 and PCM."""

import argparse
from contextlib import ExitStack
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import select
import shlex
import socket
import socketserver
import subprocess as sp
import sys
import tempfile
import threading
import time
import unittest

import score
from grid_cases.grader import EDITED, ORIGINAL, PARTIAL, PROTECTED, WRONG, Grader, check_counterfactual

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CASES = HERE / "grid_cases"
CLI = ROOT / "compiler/target/debug/agentlang"
GAME = "examples/grid-runner/game.al"
BASE_REVISION = "db3556ce9523feb2d5a1c68c4c148b4f996e7134"
X11 = ROOT / "tests/e2e/linux-language/game-x11.c"
MS = 1_000_000
MATCHED_TICK_PERCENT = 90


def now():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC)


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode() + b"\n"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write(path, value):
    path.write_bytes(encode(value))


def checked(command, **kwargs):
    result = sp.run(command, cwd=ROOT, capture_output=True, timeout=20, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{command[0]} failed: {(result.stdout + result.stderr).decode(errors='replace')}")
    return result.stdout


def incarnation(pid):
    tail = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    if tail[0] == "Z":
        raise RuntimeError(f"process {pid} exited")
    return [pid, int(tail[19])]


def worker(parent):
    children = Path(f"/proc/{parent}/task/{parent}/children").read_text().split()
    if len(children) != 1:
        raise RuntimeError(f"expected one provider connection, found {len(children)}")
    return incarnation(int(children[0]))


def inode(path):
    stat = path.stat()
    return [stat.st_dev, stat.st_ino]


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except sp.TimeoutExpired:
            process.kill()
            process.wait()


class Host:
    def __init__(self, path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(3)
        self.socket.connect(str(path))
        self.reader = self.socket.makefile("rb")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.reader.close()
        self.socket.close()

    def exchange(self, line):
        self.socket.sendall(line)
        return self.reader.readline()

    def call(self, method, **params):
        reply = json.loads(self.exchange(encode(dict(v=1, id="oracle", method=method, params=params))))
        if not reply["ok"]:
            raise RuntimeError(f"{method}: {reply['error']}")
        return reply["result"]


class Game:
    def __init__(self, stack, directory, helper, settings, game_file):
        directory.mkdir(mode=0o700)
        self.env = dict(os.environ, SDL_VIDEODRIVER="x11", SDL_RENDER_DRIVER="software",
                        AGENTLANG_RUNTIME_DIR=str(directory / "rt"), XAUTHORITY=str(directory / "auth"),
                        AGENTLANG_HOST=str(ROOT / "runtime/build/agentlang-host"),
                        AGENTLANG_WINDOW_SOCKET=str(directory / "w.sock"),
                        AGENTLANG_SOUND_SOCKET=str(directory / "s.sock"))
        (directory / "rt").mkdir(mode=0o700)
        self.pcm = directory / "capture.pcm"
        self.pcm.touch(mode=0o600)
        script = """
. "$1"
trap 'kill "$xvfb_pid" 2>/dev/null; wait "$xvfb_pid"; exit' TERM INT
xvfb_start "$2" -screen 0 640x480x24 -nolisten tcp -noreset || exit 1
printf '%s %s\n' "$xvfb_display" "$xvfb_pid"
wait "$xvfb_pid"
"""
        display = sp.Popen(["sh", "-c", script, "xvfb", str(ROOT / "tests/e2e/lib/xvfb.sh"),
                            str(directory)], stdout=sp.PIPE, text=True)
        stack.callback(display.stdout.close)
        stack.callback(stop, display)
        if not select.select([display.stdout], [], [], 12)[0]:
            raise RuntimeError("private Xvfb did not become ready")
        self.env["DISPLAY"], xid_pid = display.stdout.readline().split()
        self.xvfb = int(xid_pid)
        self.helper = [str(helper), self.env["DISPLAY"], xid_pid]
        self.providers = []
        for name, args in (("window", []), ("sound", ["--capture", str(self.pcm)])):
            binary = ROOT / f"providers/{name}/build/agentlang-{name}"
            log = stack.enter_context((directory / f"{name}.log").open("wb"))
            service = sp.Popen([binary, *args], env=self.env, stdout=log, stderr=sp.STDOUT)
            stack.callback(stop, service)
            self.providers.append(service.pid)
            address = Path(self.env[f"AGENTLANG_{name.upper()}_SOCKET"])
            ready = now() + 3000 * MS
            while not address.is_socket():
                if service.poll() is not None or now() >= ready:
                    raise RuntimeError(f"{name} provider did not start")
                time.sleep(.01)
        cleanup = ROOT / "tests/e2e/lib/runtime_cleanup.py"
        stack.callback(sp.run, [sys.executable, "-IB", cleanup, CLI, directory / "rt"],
                       env=self.env, stdout=sp.DEVNULL, check=True, timeout=20)
        started = json.loads(checked([CLI, "--json", "run", game_file, "--detach", "--grant", "window,sound",
                                      "--tick-ms", str(settings["tick_ms"])], env=self.env))["result"]
        self.address = Path(started["socket"])
        self.pid = started["pid"]
        self.host = stack.enter_context(Host(self.address))
        self.xid = checked([*self.helper, "find"], env=self.env).decode().strip()
        self.session = self.identity()
        if sp.run([*self.helper, "sample", "1"], env=self.env, capture_output=True, timeout=3).returncode == 0:
            raise RuntimeError("X11 oracle accepted a foreign window ID")
        self.x11 = sp.Popen([*self.helper, "watch", self.xid], env=self.env,
                            stdin=sp.PIPE, stdout=sp.PIPE)
        stack.callback(self.x11.stdout.close)
        stack.callback(self.x11.stdin.close)
        stack.callback(stop, self.x11)
        self.settings = settings
        self.input_events = []

    def identity(self):
        return {
            "host": incarnation(self.pid), "window": self.xid, "xvfb": incarnation(self.xvfb),
            "window_worker": worker(self.providers[0]), "audio_worker": worker(self.providers[1]),
            "pcm_inode": inode(self.pcm), "host_socket_inode": inode(self.address),
        }

    def x11_call(self, action):
        self.x11.stdin.write(action.encode() + b"\n")
        self.x11.stdin.flush()
        if not select.select([self.x11.stdout], [], [], 1)[0]:
            raise RuntimeError("X11 observer stopped responding")
        result = self.x11.stdout.readline().decode().strip()
        if not result or result == "error":
            raise RuntimeError("original X11 window did not yield a uniform frame or accept input")
        return result

    def probe(self, tick, info, relative, inputs):
        state = self.host.call("state", limit=768)["value"]
        state["tone"] = self.host.call("state", path="tone", limit=4096)["value"]
        # The provider consumes a queued presentation asynchronously. A short
        # bounded retry joins the snapshot to this tick's submitted frame. The
        # final X11 reading is graded even if the display never catches up.
        pixels = state["pixels"]["hex"]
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
            # The host advanced during the read. Keep only coherent samples.
            return None
        return Reading(relative, tick, at, final, state, frame, pcm, inputs)

    def play(self, replay, count, on_start=None, timed_out=None):
        keys = dict(replay)
        previous_tick = anchor = None
        last_tick = now()
        stalled = False
        stalls = dropped = 0
        readings = []
        restarts = []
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
                # Deliver input when this tick first advances, before a slow
                # X11 read can take the observation across another tick.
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
                delivered = reading.state["input_count"] - readings[-1].state["input_count"]
                dropped += abs(len(inputs) - delivered)
            else:
                anchor = tick
                if on_start:
                    on_start(reading)
            readings.append(reading)
            if relative >= count or (timed_out and timed_out(reading.at)):
                return readings, stalls, dropped, restarts
        raise RuntimeError(f"observer lost tick coverage or original session: {restarts}")


@dataclass
class Reading:
    relative: int
    tick: int
    at: int
    info: dict
    state: dict
    frame: str
    pcm: bytes
    inputs: tuple[tuple[int, str], ...]

    def evidence(self):
        # The full PCM stream is retained once in the corresponding .pcm file.
        return dict(relative=self.relative, tick=self.tick, observed_ns=self.at,
                    generation=self.info["generation"], ir_hash=self.info["ir_hash"],
                    history_seq=self.info["history"]["last_seq"], inputs=self.inputs, frame=self.frame,
                    state=self.state, pcm_bytes=len(self.pcm), pcm_sha256=digest(self.pcm))


class Proxy(socketserver.UnixStreamServer):
    """Timestamp live-source reads, native submissions and host receipts at the wire."""

    def __init__(self, path, host):
        super().__init__(str(path), Relay)
        path.chmod(0o600)
        self.host = host
        self.events = []
        self.deadline = 0


class Relay(socketserver.StreamRequestHandler):
    def handle(self):
        with Host(self.server.host) as target:
            for line in self.rfile:
                request = json.loads(line)
                method = request["method"]
                if method not in ("inspect", "source", "patch", "exec") or now() >= self.server.deadline:
                    return
                began = now()
                raw = target.exchange(line)
                ended = now()
                reply = json.loads(raw)
                event = dict(method=method, start_ns=began, end_ns=ended, ok=reply["ok"])
                if method == "source" and reply["ok"]:
                    event["bytes"] = len(reply["result"]["text"].encode())
                    event["format"] = reply["result"]["format"]
                if method in ("patch", "exec"):
                    event["base"] = request["params"]["base_ir_hash"]
                    event["reply"] = reply
                self.server.events.append(event)
                self.wfile.write(raw)


def sandbox():
    # Mount only the interpreter and the editor. No repository, display sockets,
    # account configuration, private evidence or host process namespace.
    return ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/usr", "/usr",
            "--ro-bind", "/lib", "/lib", "--ro-bind", "/lib64", "/lib64", "--tmpfs", "/tmp",
            "--ro-bind", str(CASES / "editor.py"), "/editor.py", "--", "/usr/bin/python3", "-IB",
            "/editor.py"]


class Editor:
    def __init__(self, directory, proxy, request, timeout_ns, env):
        self.directory, self.proxy, self.request, self.env = directory, proxy, request, env
        self.timeout_ns = timeout_ns
        self.tools = []
        self.stages = dict.fromkeys(score.EDIT_STAGES)
        self.binding = None
        self.delivered_bytes = 0
        self.outcome = "error"
        self.thread = threading.Thread(target=self.run)

    def start(self, _):
        self.arrival = now()
        self.deadline = self.proxy.deadline = self.arrival + self.timeout_ns
        self.thread.start()

    def cli(self, command, *args):
        remaining = max(.001, (self.deadline - now()) / 1e9)
        result = sp.run([CLI, "--json", command, self.proxy.server_address, *args], env=self.env,
                        cwd=self.directory, capture_output=True, timeout=remaining)
        return json.loads(result.stdout)

    def run(self):
        try:
            with sp.Popen(sandbox(), cwd=self.directory, stdin=sp.PIPE, stdout=sp.PIPE,
                          stderr=sp.PIPE) as runner:
                try:
                    self.converse(runner)
                finally:
                    stop(runner)
                    self.stderr = runner.stderr.read().decode(errors="replace")
        except (sp.TimeoutExpired, TimeoutError):
            self.outcome = "timeout"
        except (OSError, RuntimeError, ValueError, KeyError) as error:
            self.failure = str(error)
        self.finished = min(now(), self.deadline)
        if self.finished == self.deadline:
            self.outcome = "timeout"

    def converse(self, runner):
        runner.stdin.write(self.request)
        runner.stdin.flush()
        self.patch_text = None
        while True:
            if not select.select([runner.stdout], [], [], max(0, (self.deadline - now()) / 1e9))[0]:
                raise TimeoutError
            line = runner.stdout.readline(1024 * 1024)
            if not line:
                raise RuntimeError("editor exited without an outcome")
            message = json.loads(line)
            if "outcome" in message:
                self.outcome = message["outcome"]
                return
            at = now()
            tool = message["tool"]
            journal = dict(tool=tool, start_ns=at)
            self.tools.append(journal)
            if tool == "source":
                result = self.cli("source")
                if not result["ok"]:
                    raise RuntimeError(f"live source unavailable: {result}")
                self.delivered_bytes += len(result["result"]["text"].encode())
                self.base = result["result"]["ir_hash"]
            elif tool == "unsupported":
                result = {}
                journal["reason"] = message["reason"]
            elif tool in ("patch", "exec") and self.patch_text is None:
                text = self.patch_text = message["text"]
                self.stages["patch_ready"] = at
                scope = patch_scope(text) if tool == "patch" else state_scope(text)
                self.binding = dict(at_ns=at, scope=scope)
                file = self.directory / "submitted.al"
                file.write_text(text)
                if tool == "patch":
                    verified = self.cli("verify", file)
                    journal["verification"] = verified
                    if verified["ok"]:
                        self.stages["verified"] = now()
                        envelope = self.cli("patch", file, "--probation-ticks", "0")
                    else:
                        envelope = verified
                else:
                    envelope = self.cli("exec", "-f", file)
                journal["envelope"] = envelope
                result = {"outcome": "ok" if envelope["ok"] else "error"}
            else:
                raise RuntimeError(f"unexpected editor tool: {tool}")
            journal["end_ns"] = now()
            runner.stdin.write(encode(result))
            runner.stdin.flush()


def patch_scope(text):
    return ",".join(re.findall(r"(?m)^\s*fn ([\w.:]+)\(", text)) or "<unknown>"


def state_scope(text):
    return ",".join(sorted(set(re.findall(r"bytes_set\(inout (state\.\w+),", text)))) or "<unknown>"


def code_scope(before, after):
    # Compare every canonical declaration and all remaining top-level text.
    definition = re.compile(r"(?m)^fn ([\w.:]+)\([^\n]*\{\n[\s\S]*?^\}\n")
    left = {match[1]: match[0] for match in definition.finditer(before)}
    right = {match[1]: match[0] for match in definition.finditer(after)}
    changed = [name for name in sorted(left.keys() | right.keys()) if left.get(name) != right.get(name)]
    if definition.sub("", before) != definition.sub("", after):
        changed.append("<top-level>")
    return ",".join(changed) or "<unchanged>"


def hardware():
    cpu = next(line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
               if line.startswith("model name"))
    return dict(cpu=cpu, os=" ".join(os.uname()[0:3]), cpu_affinity=sorted(os.sched_getaffinity(0)),
                memory_bytes=os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE"),
                environment="Linux native standalone host")


def prepare(work, output, cases, requests):
    for command in (["make", "build-compiler"], ["make", "-C", "providers/window"],
                    ["make", "-C", "providers/sound"]):
        sp.run(command, cwd=ROOT, check=True, stdout=sys.stderr)
    game_file = work / "game.al"
    game_file.write_bytes(checked(["git", "show", f"{BASE_REVISION}:{GAME}"]))
    helper = work / "game-x11"
    cc = shlex.split(os.environ.get("CC", "cc"))
    flags = shlex.split(checked(["pkg-config", "--cflags", "--libs", "x11", "xtst"]).decode())
    checked([*cc, "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
             str(X11), "-o", str(helper), *flags])
    checked([*sandbox()[:-1], "-c", "pass"])
    settings = {key: value for key, value in cases.items() if key.endswith("_ms")}
    settings.update(probation_ticks=0, snapshot="full", dt="nominal", capture="Xvfb 640x480x24; S16LE stereo",
                    peak_rss_scope="original host VmHWM", base_revision=BASE_REVISION,
                    matched_tick_percent=MATCHED_TICK_PERCENT,
                    base_sha256=digest(game_file.read_bytes()),
                    compiler_version=checked([*cc, "--version"]).decode().splitlines()[0],
                    binaries={path.name: digest(path.read_bytes()) for path in
                              (CLI, ROOT / "runtime/build/agentlang-host", helper,
                               ROOT / "providers/window/build/agentlang-window",
                               ROOT / "providers/sound/build/agentlang-sound")})
    files = [Path(__file__), X11, X11.with_name("xvfb-window.h"), ROOT / "tests/e2e/lib/xvfb.sh",
             ROOT / "tests/e2e/lib/runtime_cleanup.py",
             HERE / "score.py", CASES / "editor.py", CASES / "grader.py",
             CASES / "oracle.json", CASES / "requests.json"]
    components = {str(path.relative_to(ROOT)): digest(path.read_bytes()) for path in files}
    write(output / "inputs.json", {"components": components, "oracle": cases, "requests": requests,
                                     "game_revision": BASE_REVISION, "game_sha256": settings["base_sha256"]})
    row = dict(id="grid-smoke", mode="structured", index="none", implementation="agentlang",
               revision=checked(["git", "rev-parse", "HEAD"]).decode().strip(),
               workload_sha256=digest((output / "inputs.json").read_bytes()),
               settings=settings, permissions=["canonical live source", "one verified patch or exec",
                                                "standalone host grants window,sound"])
    ns = os.stat("/proc/self/ns/time").st_ino
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    clock = {"source": "CLOCK_MONOTONIC", "domain": f"{digest(boot.encode())}/time:{ns}"}
    trials = [dict(id=case["id"], row=row["id"], seed=0, timeout_ns=settings["timeout_ms"] * MS,
                   **{key: case[key] for key in ("class", "expect", "scope", "channel")},
                   request_sha256=digest(encode(requests[case["id"]])), scheduled_ns=0,
                   before_sha256=ORIGINAL, after_sha256=EDITED if case["expect"] == "effect" else None,
                   protected_sha256=PROTECTED) for case in cases["trials"]]
    plan = dict(schema=score.SCHEMA, clock=clock, frozen_ns=now(), hardware=hardware(),
                observer=dict(revision=digest(encode(components)),
                              method="full XGetImage tiles and PCM at matching continuously advancing ticks"),
                rows=[row], trials=trials)
    path = output / "plan.json"
    write(path, plan)
    return game_file, helper, path.read_bytes(), plan, settings


def retain(folder, readings):
    write(folder / "readings.json", [reading.evidence() for reading in readings])
    (folder / "capture.pcm").write_bytes(readings[-1].pcm)


def make_sample(trial, case, game, editor, reads, references, stalls, dropped, restarts, before):
    # The observer reads publication evidence directly from the original host.
    after = game.host.call("source")
    history = game.host.call("history")["entries"]
    publications = [entry for entry in history if entry["seq"] > reads[0].info["history"]["last_seq"]
                    and entry["status"] in ("active", "superseded", "applied")
                    and entry["kind"] in ("patch", "exec", "rollback")]
    mutations = [event for event in editor.proxy.events if event["method"] in ("patch", "exec")]
    writes = [event for event in mutations if event["ok"]]
    edits = []
    integrity = len(publications) == len(writes) and len(writes) <= 1
    commit = None
    if mutations:
        wire = mutations[0]
        if wire["method"] == "exec":
            editor.stages["verified"] = wire["start_ns"]
        else:
            editor.stages["built"] = wire["start_ns"]
    if len(writes) == len(publications) == 1:
        wire, entry = writes[0], publications[0]
        integrity &= wire["method"] == entry["kind"] and wire["base"] == editor.base == before["ir_hash"]
        if entry["kind"] == "exec":
            scope = state_scope(entry.get("source", ""))
            edit_class = "state"
            integrity &= before == after and entry.get("source", "").strip() == editor.patch_text.strip()
        else:
            scope = code_scope(before["text"], after["text"])
            edit_class = "schema" if entry["migrated"] else "code"
            integrity &= after["ir_hash"] == entry["ir_hash"] and entry["gen"] == wire["reply"]["result"]["new_gen"]
        commit = wire["end_ns"]
        edits.append({"at_ns": commit, "scope": scope, "class": edit_class})
        if commit <= editor.deadline:
            editor.stages["committed"] = commit
        else:
            integrity = False
    if not mutations and before != after:
        integrity = False

    protected_changes = int(not integrity) + dropped + stalls
    grader = Grader(case)
    normalized = []
    reference_ticks = {reading.relative: reading for reading in references}
    matched = sum(actual.relative in reference_ticks for actual in reads)
    if matched * 100 < (reads[-1].relative + 1) * MATCHED_TICK_PERCENT:
        raise RuntimeError(f"only {matched} matched tick observations through tick {reads[-1].relative}")
    previously_committed = False
    for actual in reads:
        reference = reference_ticks.get(actual.relative)
        committed = commit is not None and actual.at >= commit
        effect, protected = grader.observe(actual, reference, committed)
        if committed and not previously_committed and case["channel"] in ("audio", "gameplay"):
            protected &= all(tick == actual.relative for tick, _ in actual.inputs)
        previously_committed = committed
        if reference is None and effect == EDITED:
            effect = PARTIAL
        for key in ("sound", "window"):
            protected &= actual.state[key] == reads[0].state[key]
        protected_changes += not protected
        normalized.append(dict(observed_ns=actual.at, presented_ns=None, session=digest(encode(game.session)),
                               channel=trial["channel"], sha256=effect,
                               protected_sha256=PROTECTED if protected else WRONG))
    protected_changes += reads[-1].pcm != grader.pcm.expected

    events = editor.proxy.events
    rss = re.search(r"^VmHWM:\s+(\d+) kB", Path(f"/proc/{game.pid}/status").read_text(), re.M)
    metrics = dict.fromkeys((*score.METRICS, *score.AGENT_TIMES), 0)
    metrics.update(stalls=stalls, dropped_inputs=dropped, tool_calls=len(editor.tools),
                   peak_rss_bytes=int(rss[1]) * 1024, bytes_returned=editor.delivered_bytes,
                   bytes_read=sum(event.get("bytes", 0) for event in events))
    return dict(id=case["id"], request_ns=editor.arrival, request_sha256=digest(editor.request),
                finished_ns=editor.finished, outcome=editor.outcome, binding=editor.binding,
                stages=editor.stages, visible_ack_ns=None, metrics=metrics,
                watch=dict(started_ns=reads[0].at, ended_ns=reads[-1].at,
                           session_start=digest(encode(game.session)), session_end=digest(encode(game.identity())),
                           restarts=len(restarts), edits=edits, protected_changes=protected_changes,
                           readings=normalized, triggered_ns=None)), history


def capture_trial(work, folder, helper, settings, game_file, case, trial, request, reference, replay, count):
    with ExitStack() as stack:
        game = Game(stack, work, helper, settings, game_file)
        before = game.host.call("source")
        proxy = stack.enter_context(Proxy(work / "proxy.sock", game.address))
        server = threading.Thread(target=proxy.serve_forever)
        server.start()
        stack.callback(server.join)
        stack.callback(proxy.shutdown)
        editor = Editor(folder, proxy, encode(request), trial["timeout_ns"], game.env)
        try:
            reads, stalls, dropped, restarts = game.play(
                replay, count, editor.start,
                lambda at: at >= editor.deadline)
        finally:
            if editor.thread.ident is not None:
                editor.thread.join()
        retain(folder, reads)
        sample, history = make_sample(trial, case, game, editor, reads, reference,
                                      stalls, dropped, restarts, before)
        first = next((tool for tool in editor.tools if tool["tool"] == "source"), None)
        discovery = editor.tools[1]["start_ns"] - first["end_ns"] if first and "end_ns" in first and len(editor.tools) > 1 else None
        write(folder / "runner.json", dict(session=game.session, tools=editor.tools, wire=proxy.events,
                                            history=history, source_search_ns=discovery, input_events=game.input_events,
                                            failure=getattr(editor, "failure", None),
                                            stderr=getattr(editor, "stderr", "")))
        return sample


def smoke(work, output):
    requests = score.decode((CASES / "requests.json").read_bytes())
    cases = score.decode((CASES / "oracle.json").read_bytes())
    game_file, helper, plan_bytes, plan, settings = prepare(work, output, cases, requests)
    trace = dict(schema=score.SCHEMA, plan_sha256=digest(plan_bytes), clock=plan["clock"], samples=[])
    write(output / "freeze.json", {"sha256": trace["plan_sha256"], "frozen_ns": plan["frozen_ns"]})
    write(output / "trace.json", trace)
    count = settings["timeout_ms"] // settings["tick_ms"] + 2
    reference = {}
    for name, replay in cases["replays"].items():
        folder = output / f"replay-{name}"
        folder.mkdir()
        with ExitStack() as stack:
            game = Game(stack, work / f"r-{name}", helper, settings, game_file)
            readings, stalls, dropped, _ = game.play(replay, count)
            if stalls or dropped:
                raise RuntimeError(f"reference replay {name} lost input or stalled")
            retain(folder, readings)
            check_counterfactual(readings)
            if name == "score" and readings[-1].state["score"] < 4:
                raise RuntimeError("score replay must expose both parities again after the early pickups")
            write(folder / "session.json", dict(session=game.session, input_events=game.input_events))
            reference[name] = readings
    failures = {}
    for index, (case, trial) in enumerate(zip(cases["trials"], plan["trials"])):
        name, replay = case["id"], case["replay"]
        folder = output / name
        folder.mkdir()
        print(f"Grid Runner smoke: {name}", file=sys.stderr)
        try:
            sample = capture_trial(work / str(index), folder, helper, settings, game_file, case, trial,
                                   requests[name], reference[replay], cases["replays"][replay], count)
        except (OSError, RuntimeError, ValueError, sp.SubprocessError) as error:
            failures[name] = str(error)
            write(folder / "rejected.json", {"error": str(error)})
        else:
            trace["samples"].append(sample)
            write(output / "trace.json", trace)
    if failures:
        raise RuntimeError(f"incomplete native trial evidence: {json.dumps(failures, sort_keys=True)}")
    report = score.score(plan_bytes, trace)
    write(output / "score.json", report)
    results = {item["id"]: item for group in report["rows"][0]["groups"].values() for item in group["samples"]}
    expected = all((results[case["id"]]["outcome"] == case["smoke_outcome"]
                    and not results[case["id"]]["success"]) if "smoke_outcome" in case
                   else results[case["id"]]["success"] for case in cases["trials"])
    return report["accepted"] and expected, results



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--self-test", action="store_true")
    mode.add_argument("--profile", choices=["smoke"])
    parser.add_argument("--output", type=Path, help="new directory for the frozen plan and observations")
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.defaultTestLoader.discover(str(CASES), pattern="test_grid.py")
        return 0 if unittest.TextTestRunner().run(suite).wasSuccessful() else 1
    output = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="al-grid-evidence-"))
    if args.output:
        output.mkdir(mode=0o700)
    try:
        with tempfile.TemporaryDirectory(prefix="al-grid-", dir="/tmp") as work:
            ok, results = smoke(Path(work), output)
        print(json.dumps(dict(ok=ok, evidence=str(output), trials={
            key: {field: value[field] for field in ("success", "outcome", "latency_ns", "reasons")}
            for key, value in results.items()}), sort_keys=True))
        return 0 if ok else 1
    except (OSError, ValueError, RuntimeError, sp.SubprocessError) as error:
        write(output / "rejected.json", {"error": str(error)})
        print(json.dumps(dict(ok=False, evidence=str(output), error=str(error))))
        return 1


if __name__ == "__main__":
    sys.exit(main())
