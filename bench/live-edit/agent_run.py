#!/usr/bin/env python3
"""Opt-in low-effort agent benchmark paired with the typed-input floor."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess as sp
import sys
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request

import driver

sys.path.insert(0, str(driver.HERE / "prompts"))
import workload

ROWS = (("floor", "none"), ("skill", "none"), ("cold", "cold"), ("warm", "warm"))
HARNESSES = ("claude-code", "omp")
VALID_OUTCOMES = ("ok", "ambiguous", "refused", "unsupported", "error")
TOOLS = {"inspect", "source", "query", "call", "state", "exec", "patch"}
TOOL_BUDGET = 16
TOKEN_BUDGET = 131072
# A hosted harness re-reads its whole prompt (skill, tools, results) on every
# model call; cache reads count. This keeps the tool budget the binding limit.
HARNESS_TOKEN_BUDGET = 524288
PROFILE = driver.HERE / "reference-profile.json"
CONTEXT = 8192
PREDICT = 512
MODEL_SEED = 1
MAX_RESPONSE = 2 * 1024 * 1024
SKILL = driver.ROOT / "skill/zorn/SKILL.md"
PROTOCOL = """You are editing a live application. The user supplies an observation and a task.
Use only the tools described here, not shell commands or files. Reply with exactly one JSON object per turn:
{"tool":"inspect"} or {"tool":"source"} or {"tool":"query","args":[...]} or
{"tool":"call","fn":"name","args":[...]} or {"tool":"state","path":"name","limit":100} or
{"tool":"exec","text":"Zorn statements"} or {"tool":"patch","text":"complete Zorn patch"}.
Query arguments follow the Zorn query CLI; the index may be unavailable. One edit is allowed.
When finished, reply {"outcome":"ok"}, or "ambiguous", "refused", "unsupported", or "error".
Do not guess an ambiguous selection or claim an edit that did not happen.
"""
MCP_PROTOCOL = """You are editing a live application. The user supplies an observation and a task.
Use only the authorized live_edit MCP tools (inspect, source, query, call, state, exec, patch), not shell commands or files.
Query arguments follow the Zorn query CLI; the index may be unavailable.
Tile coordinates in the task refer to the observed frame. The `call` tool lists the application's frame-view
entries: use them to find out what the frame shows at those tiles before you edit.
If the selection covers more than one kind of thing, reply {"outcome":"ambiguous"} and make no edit.
One committed edit is allowed. A rejected exec or patch changes nothing: read its diagnostics, fix it and resubmit.
When finished, reply with only one JSON object: {"outcome":"ok"}, or "ambiguous", "refused", "unsupported", or "error".
Do not guess an ambiguous selection or claim an edit that did not happen.
"""
MCP_TOOL_SPECS = (
    {"name": "inspect", "description": "Inspect live cell generation and ir_hash.",
     "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False}},
    {"name": "source", "description": "Read the complete canonical live Zorn program source and ir_hash.",
     "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False}},
    {"name": "query", "description": "Run a generation-scoped navigation query against the published index.",
     "inputSchema": {"type": "object", "properties": {
         "args": {"type": "array", "items": {"type": "string"}}}, "required": ["args"], "additionalProperties": False}},
    {"name": "call", "description": "Invoke an authorized read-only entry (fn and args); the live state is passed for you.",
     "inputSchema": {"type": "object", "properties": {
         "fn": {"type": "string"}, "args": {"type": "array"}}, "required": ["fn", "args"], "additionalProperties": False}},
    {"name": "state", "description": "Read typed live cell state at path.",
     "inputSchema": {"type": "object", "properties": {
         "path": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["path"], "additionalProperties": False}},
    {"name": "exec", "description": "Apply one verified state-only transaction (Zorn statements).",
     "inputSchema": {"type": "object", "properties": {
         "text": {"type": "string"}}, "required": ["text"], "additionalProperties": False}},
    {"name": "patch", "description": "Verify and apply one Zorn patch file: `patch CELL base #IR_HASH { complete "
                                     "changed definitions }`, not a whole program (see the skill's patch file form).",
     "inputSchema": {"type": "object", "properties": {
         "text": {"type": "string"}}, "required": ["text"], "additionalProperties": False}},
)


def fetch(url, payload=None, timeout=5):
    body = None if payload is None else json.dumps(payload).encode()
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as response:
        raw = response.read(MAX_RESPONSE + 1)
    if len(raw) > MAX_RESPONSE:
        raise ValueError("backend response exceeds byte limit")
    return json.loads(raw), len(body or b""), len(raw)


def backend_identity(endpoint, model):
    version, _, _ = fetch(endpoint + "/api/version")
    shown, _, _ = fetch(endpoint + "/api/show", {"model": model})
    tags, _, _ = fetch(endpoint + "/api/tags")
    entry = next((item for item in tags.get("models", []) if item.get("name") == model or
                  item.get("model") == model), None)
    if not entry or not entry.get("digest") or not version.get("version"):
        raise ValueError("backend did not provide model digest and version")
    return {"type": "ollama", "version": version["version"], "model_digest": entry["digest"],
            "model_details_sha256": driver.digest(driver.encode(shown))}


class AgentClient(driver.Client):
    def __init__(self, proxy, broker, request, timeout_ns, endpoint, model):
        super().__init__(proxy, broker, request, timeout_ns)
        self.endpoint, self.model = endpoint, model
        self.stats = dict(model_calls=0, completed_calls=0, input_bytes=None, output_bytes=None,
                          prompt_tokens=None, output_tokens=None, model_ns=0, tool_ns=0,
                          prompt_eval_ns=None, eval_ns=None, partial=False, errors=0, tool_errors=0, retries=0)

    def run(self):
        messages = [{"role": "system", "content": SKILL.read_text() + "\n" + PROTOCOL},
                    {"role": "user", "content": self.request.decode()}]
        total_tokens = token_bound = 0
        last_message, last_failed = None, False
        try:
            while len(self.broker.tools) < TOOL_BUDGET and total_tokens < TOKEN_BUDGET:
                remaining = (self.deadline - driver.now()) / 1e9
                if remaining <= 0:
                    raise TimeoutError
                # Byte count bounds tokens for Ollama's UTF-8 tokenizers.
                input_bound = len(json.dumps(messages, ensure_ascii=False).encode()) + 64
                allowance = min(PREDICT, TOKEN_BUDGET - token_bound - input_bound)
                if allowance <= 0:
                    self.reason = "token_budget"
                    break
                payload = {"model": self.model, "messages": messages, "stream": False, "think": False,
                           "format": "json", "options": {"seed": MODEL_SEED, "num_ctx": CONTEXT,
                                                        "num_predict": allowance, "temperature": 0}}
                token_bound += input_bound + allowance
                started = driver.now()
                self.stats["model_calls"] += 1
                try:
                    reply, sent, received = fetch(self.endpoint + "/api/chat", payload, remaining)
                finally:
                    self.stats["model_ns"] += driver.now() - started
                self.stats["completed_calls"] += 1
                self.stats["input_bytes"] = (self.stats["input_bytes"] or 0) + sent
                self.stats["output_bytes"] = (self.stats["output_bytes"] or 0) + received
                for field, key in (("prompt_eval_ns", "prompt_eval_duration"), ("eval_ns", "eval_duration")):
                    value = reply.get(key)
                    if type(value) is not int or value < 0:
                        self.stats["partial"] = True
                    else:
                        self.stats[field] = (self.stats[field] or 0) + value
                prompt = reply.get("prompt_eval_count")
                output = reply.get("eval_count")
                if type(prompt) is not int or type(output) is not int or prompt < 0 or output < 0:
                    raise ValueError("backend did not report token usage")
                self.stats["prompt_tokens"] = (self.stats["prompt_tokens"] or 0) + prompt
                self.stats["output_tokens"] = (self.stats["output_tokens"] or 0) + output
                total_tokens += prompt + output
                if driver.now() >= self.deadline:
                    raise TimeoutError
                if total_tokens > TOKEN_BUDGET:
                    self.reason = "token_budget"
                    break
                content = reply["message"]["content"]
                message = json.loads(content)
                if not isinstance(message, dict):
                    raise ValueError("expected a JSON object")
                outcome = message.get("outcome")
                if outcome in ("ok", "ambiguous", "refused", "unsupported", "error"):
                    self.outcome, self.reason = outcome, "model_outcome"
                    break
                tool = message.get("tool")
                if last_failed and message == last_message:
                    self.retries += 1
                    self.stats["retries"] = self.retries
                last_message = message
                tool_started = driver.now()
                if tool not in TOOLS:
                    result = driver.Broker.refusal("E_BAD_REQUEST", "unknown tool")
                    # Invalid calls count towards the same hard budget.
                    self.broker.tools.append({"tool": "invalid", "ok": False})
                elif tool == "query" and not safe_query(message.get("args")):
                    result = driver.Broker.refusal("E_BAD_REQUEST", "invalid query arguments")
                    self.broker.tools.append({"tool": "query", "ok": False})
                elif tool == "call" and message.get("fn") not in self.allowed_calls:
                    result = driver.Broker.refusal("E_BAD_REQUEST", "entry not authorized")
                    self.broker.tools.append({"tool": "call", "ok": False})
                else:
                    result = self.broker.handle(message)
                self.stats["tool_ns"] += driver.now() - tool_started
                last_failed = not result.get("ok")
                if not result.get("ok"):
                    self.stats["tool_errors"] += 1
                    error = result.get("error") or {}
                    result = driver.Broker.refusal(error.get("code", "E_TOOL"), "tool request failed")
                raw = driver.encode(result).replace(str(self.broker.folder).encode(), b"<work>").replace(
                    self.broker.target.encode(), b"<target>")
                self.broker.delivered += len(raw)
                messages.extend([{"role": "assistant", "content": content},
                                 {"role": "user", "content": raw.decode()}])
            else:
                self.reason = "budget_exhausted"
        except (TimeoutError, sp.TimeoutExpired):
            self.outcome, self.reason = "timeout", "deadline"
            self.stats["partial"] |= self.stats["completed_calls"] < self.stats["model_calls"]
        except (OSError, ValueError, KeyError, TypeError, urllib.error.URLError):
            self.stats["errors"] += 1
            self.stats["partial"] = True
            self.reason = "backend_or_protocol_error"
        self.finished = min(driver.now(), self.deadline)
        if self.finished == self.deadline:
            self.outcome, self.reason = "timeout", "deadline"
        elif self.outcome == "timeout":
            # A socket timeout before the overall deadline is an error, not a deadline observation.
            self.outcome = "error"


def extract_outcome(text):
    """Extract the terminal `{"outcome": ...}` JSON verdict from assistant text."""
    if not isinstance(text, str) or not text.strip():
        return None
    stripped = text.strip()
    try:
        parsed = json.loads(stripped)
        if isinstance(parsed, dict) and parsed.get("outcome") in VALID_OUTCOMES:
            return parsed["outcome"]
    except ValueError:
        pass
    found = None
    for match in re.finditer(r"\{[^{}]*\"outcome\"[^{}]*\}", stripped):
        try:
            parsed = json.loads(match.group(0))
        except ValueError:
            continue
        if isinstance(parsed, dict) and parsed.get("outcome") in VALID_OUTCOMES:
            found = parsed["outcome"]
    return found


def harness_identity(harness, model):
    """Verify the external CLI harness exists and return sanitized version metadata."""
    binary = "claude" if harness == "claude-code" else "omp"
    if not shutil.which(binary):
        raise OSError(f"{binary} not found on PATH")
    out = sp.check_output([binary, "--version"], text=True, stderr=sp.STDOUT, timeout=10)
    lines = [line.strip() for line in out.splitlines() if line.strip()]
    version = lines[0] if lines else "unknown"
    return {"type": harness, "binary": binary, "version": version, "model": model}


def parse_harness_row(spec):
    """Parse `HARNESS:MODEL[:INDEX]` into a row spec with a unique row name."""
    parts = spec.split(":")
    if len(parts) < 2:
        raise ValueError(f"expected HARNESS:MODEL[:INDEX], got {spec!r}")
    harness = parts[0]
    if harness not in HARNESSES:
        raise ValueError(f"unsupported harness {harness!r}; choose from {HARNESSES}")
    if len(parts) >= 3 and parts[-1] in ("none", "cold", "warm"):
        index = parts[-1]
        model = ":".join(parts[1:-1])
    else:
        index = "warm"
        model = ":".join(parts[1:])
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}", model) or "://" in model:
        raise ValueError(f"invalid model name {model!r}")
    return {"name": f"{harness}-{index}", "harness": harness, "model": model, "index": index}


def mcp_tool_specs(calls=()):
    """Tool specs; the `call` description names the authorized frame-view entries."""
    specs = [dict(spec) for spec in MCP_TOOL_SPECS]
    if calls:
        listed = ", ".join(f"{fn}(x, y)" if fn.endswith(".pick") else f"{fn}()" for fn in sorted(calls))
        for spec in specs:
            if spec["name"] == "call":
                spec["description"] += (
                    f" Authorized entries: {listed}. They are the application's frame view: `pick` "
                    "returns what the last presented frame shows at one tile (top role, every covering "
                    "layer as role bits, drawn color) and `tiles` returns the top role and color of "
                    "every tile. Read their declarations in the source.")
    return specs


def run_mcp_server(socket_path, calls=()):
    """Zero-dependency stdio JSON-RPC 2.0 MCP server backed by the trial's broker socket."""
    def call_broker(payload):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
            conn.settimeout(60)
            conn.connect(str(socket_path))
            conn.sendall(json.dumps(payload, separators=(",", ":")).encode("utf-8") + b"\n")
            with conn.makefile("rb") as stream:
                line = stream.readline(MAX_RESPONSE)
        if not line:
            return {"ok": False, "error": {"code": "E_TRANSPORT", "message": "broker closed"}}
        return json.loads(line)

    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        mid = msg.get("id")
        method = msg.get("method")
        if method == "initialize":
            resp = {"jsonrpc": "2.0", "id": mid, "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "live_edit", "version": "1.0"},
            }}
        elif method == "notifications/initialized":
            continue
        elif method == "tools/list":
            resp = {"jsonrpc": "2.0", "id": mid, "result": {"tools": mcp_tool_specs(calls)}}
        elif method == "tools/call":
            params = msg.get("params") or {}
            name = params.get("name")
            arguments = params.get("arguments") or {}
            if not isinstance(arguments, dict):
                arguments = {}
            reply = call_broker({"tool": name, **arguments})
            resp = {"jsonrpc": "2.0", "id": mid, "result": {
                "content": [{"type": "text", "text": json.dumps(reply, separators=(",", ":"))}],
                "isError": not bool(reply.get("ok")),
            }}
        elif mid is not None:
            resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
        else:
            continue
        sys.stdout.write(json.dumps(resp, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    return 0


class _BrokerBridge:
    """Private Unix-socket bridge serving only the authorized live-edit tools to the MCP server."""

    def __init__(self, sock_path, client):
        self.sock_path = Path(sock_path)
        self.client = client
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.last_message = None
        self.last_failed = False

    def __enter__(self):
        self.sock_path.unlink(missing_ok=True)
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(str(self.sock_path))
        os.chmod(self.sock_path, 0o600)
        self.server.listen(8)
        self.server.settimeout(0.1)
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()
        return self

    def _dispatch(self, message):
        with self.lock:
            client = self.client
            broker = client.broker
            if driver.now() >= client.deadline:
                return driver.Broker.refusal("E_DEADLINE", "trial deadline reached")
            if len(broker.tools) >= TOOL_BUDGET:
                client.reason = "budget_exhausted"
                return driver.Broker.refusal("E_BUDGET", "tool budget exhausted")
            if self.last_failed and message == self.last_message:
                client.retries += 1
                client.stats["retries"] = client.retries
            self.last_message = message
            tool = message.get("tool")
            started = driver.now()
            if tool not in TOOLS:
                result = driver.Broker.refusal("E_BAD_REQUEST", "unknown tool")
                broker.tools.append({"tool": "invalid", "ok": False})
            elif tool == "query" and not safe_query(message.get("args")):
                result = driver.Broker.refusal("E_BAD_REQUEST", "invalid query arguments")
                broker.tools.append({"tool": "query", "ok": False})
            elif tool == "call" and message.get("fn") not in client.allowed_calls:
                result = driver.Broker.refusal("E_BAD_REQUEST", "entry not authorized")
                broker.tools.append({"tool": "call", "ok": False})
            else:
                try:
                    result = broker.handle(message)
                except (OSError, ValueError, KeyError, TypeError, sp.TimeoutExpired):
                    result = driver.Broker.refusal("E_TOOL", "tool request failed")
            client.stats["tool_ns"] += driver.now() - started
            self.last_failed = not result.get("ok")
            if not result.get("ok"):
                client.stats["tool_errors"] += 1
                error = result.get("error") or {}
                clean_err = {
                    "code": error.get("code", "E_TOOL"),
                    "message": error.get("message", "tool request failed"),
                }
                if "details" in error:
                    clean_err["details"] = error["details"]
                if "diagnostics" in error:
                    clean_err["diagnostics"] = error["diagnostics"]
                clean_reply = {"ok": False, "error": clean_err}
                if "diagnostics" in result:
                    clean_reply["diagnostics"] = result["diagnostics"]
                result = clean_reply
            raw = driver.encode(result).replace(str(broker.folder).encode(), b"<work>").replace(
                broker.target.encode(), b"<target>")
            broker.delivered += len(raw)
            return json.loads(raw)

    def _serve(self):
        while not self.stop.is_set():
            try:
                conn, _ = self.server.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            if self.stop.is_set():
                conn.close()
                break
            with conn:
                conn.settimeout(5)
                try:
                    line = conn.makefile("rb").readline(MAX_RESPONSE)
                    if not line:
                        continue
                    reply = self._dispatch(json.loads(line))
                    conn.sendall(json.dumps(reply, separators=(",", ":")).encode("utf-8") + b"\n")
                except (OSError, ValueError):
                    pass

    def __exit__(self, *_):
        self.stop.set()
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as wake:
                wake.settimeout(0.2)
                wake.connect(str(self.sock_path))
        except OSError:
            pass
        self.thread.join(2)
        self.server.close()
        self.sock_path.unlink(missing_ok=True)


class HarnessClient(driver.Client):
    """Run a fresh external CLI harness (`claude-code` or `omp`) with MCP-only live-edit tools."""

    def __init__(self, proxy, broker, request, timeout_ns, harness, model, identity):
        super().__init__(proxy, broker, request, timeout_ns)
        self.harness = harness
        self.model = model
        self.identity = identity
        self.allowed_calls = set()
        self._seen_msg_ids = set()
        self.stats = dict(
            harness=harness, harness_version=(identity or {}).get("version"), model=model,
            model_calls=0, completed_calls=0, prompt_tokens=None, output_tokens=None,
            cache_read_tokens=None, cache_creation_tokens=None, reasoning_tokens=None,
            model_ns=0, tool_ns=0, api_ns=None, reasoning_ns=None,
            partial=False, errors=0, tool_errors=0, retries=0, exit_code=None,
        )

    def _command(self, mcp_config, system_prompt, user_prompt):
        if self.harness == "claude-code":
            allowed = ",".join(f"mcp__live_edit__{name}" for name in sorted(TOOLS))
            return [
                "claude", "-p",
                "--model", self.model,
                "--effort", "low",
                "--no-session-persistence",
                "--output-format", "stream-json",
                "--verbose",
                "--setting-sources", "",
                "--tools", "",
                "--strict-mcp-config",
                "--mcp-config", str(mcp_config),
                "--allowedTools", allowed,
                "--permission-mode", "dontAsk",
                "--restricted",
                "--disable-slash-commands",
                "--no-chrome",
                "--system-prompt", system_prompt,
                user_prompt,
            ]
        return [
            "omp", "-p",
            "--model", self.model,
            "--thinking", "low",
            "--no-session",
            "--mode", "json",
            "--tools", "",
            "--only-mcp=live_edit",
            "--auto-approve",
            "--no-lsp",
            "--no-skills",
            "--no-rules",
            "--no-context-files",
            "--no-extensions",
            "--system-prompt", system_prompt,
            user_prompt,
        ]

    def _parse_stream_line(self, line):
        """Extract only aggregate counters and terminal outcome; never persist prompts or transcripts."""
        try:
            event = json.loads(line)
        except ValueError:
            return None
        if not isinstance(event, dict):
            return None
        etype = event.get("type")
        if self.harness == "claude-code":
            if etype == "assistant":
                msg = event.get("message") or {}
                mid = msg.get("id")
                if not mid or mid not in self._seen_msg_ids:
                    if mid:
                        self._seen_msg_ids.add(mid)
                    self.stats["model_calls"] += 1
                    self.stats["completed_calls"] += 1
                    usage = msg.get("usage") or {}
                    for dst, src in (("prompt_tokens", "input_tokens"),
                                     ("output_tokens", "output_tokens"),
                                     ("cache_read_tokens", "cache_read_input_tokens"),
                                     ("cache_creation_tokens", "cache_creation_input_tokens")):
                        val = usage.get(src)
                        if isinstance(val, int) and val >= 0:
                            self.stats[dst] = (self.stats[dst] or 0) + val
                texts = [b.get("text", "") for b in msg.get("content", []) if isinstance(b, dict) and b.get("type") == "text"]
                return "\n".join(texts) if texts else None
            if etype == "result":
                usage = event.get("usage") or {}
                if isinstance(usage.get("input_tokens"), int):
                    self.stats["prompt_tokens"] = usage["input_tokens"]
                if isinstance(usage.get("output_tokens"), int):
                    self.stats["output_tokens"] = usage["output_tokens"]
                if isinstance(usage.get("cache_read_input_tokens"), int):
                    self.stats["cache_read_tokens"] = usage["cache_read_input_tokens"]
                if isinstance(usage.get("cache_creation_input_tokens"), int):
                    self.stats["cache_creation_tokens"] = usage["cache_creation_input_tokens"]
                details = usage.get("output_tokens_details") or {}
                if isinstance(details.get("thinking_tokens"), int):
                    self.stats["reasoning_tokens"] = details["thinking_tokens"]
                if isinstance(event.get("duration_api_ms"), (int, float)):
                    self.stats["api_ns"] = int(event["duration_api_ms"] * 1_000_000)
                if isinstance(event.get("result"), str):
                    return event["result"]
            return None

        # omp --mode json
        if etype == "message_end":
            msg = event.get("message") or {}
            if msg.get("role") == "assistant":
                self.stats["model_calls"] += 1
                self.stats["completed_calls"] += 1
                usage = msg.get("usage") or {}
                for dst, src in (("prompt_tokens", "input"), ("output_tokens", "output"),
                                 ("cache_read_tokens", "cacheRead"), ("cache_creation_tokens", "cacheWrite"),
                                 ("reasoning_tokens", "reasoningTokens")):
                    val = usage.get(src)
                    if isinstance(val, int) and val >= 0:
                        self.stats[dst] = (self.stats[dst] or 0) + val
                texts = []
                for block in msg.get("content", []):
                    if not isinstance(block, dict):
                        continue
                    if block.get("type") == "thinking" and isinstance(block.get("duration"), (int, float)):
                        self.stats["reasoning_ns"] = (self.stats["reasoning_ns"] or 0) + int(block["duration"] * 1_000_000)
                    elif block.get("type") == "text" and isinstance(block.get("text"), str):
                        texts.append(block["text"])
                return "\n".join(texts) if texts else None
        return None

    def run(self):
        system_prompt = SKILL.read_text() + "\n" + MCP_PROTOCOL
        user_prompt = self.request.decode("utf-8")
        started = driver.now()
        last_text = []
        with tempfile.TemporaryDirectory(prefix=f"zorn-{self.harness}-", dir="/tmp") as sdir:
            sdir = Path(sdir)
            os.chmod(sdir, 0o700)
            sock_path = sdir / "broker.sock"
            mcp_config = sdir / ".mcp.json"
            mcp_config.write_text(json.dumps({
                "mcpServers": {
                    "live_edit": {
                        "command": sys.executable,
                        "args": ["-B", str(Path(__file__).resolve()), "--mcp-server", str(sock_path),
                                 "--mcp-calls", ",".join(sorted(self.allowed_calls))],
                    }
                }
            }, separators=(",", ":")), encoding="utf-8")
            argv = self._command(mcp_config, system_prompt, user_prompt)
            proc = None
            with _BrokerBridge(sock_path, self):
                try:
                    env = os.environ.copy()
                    env.pop("CLAUDECODE", None)
                    proc = sp.Popen(
                        argv, cwd=sdir, stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.DEVNULL,
                        text=True, start_new_session=True, env=env,
                    )
                    def reader():
                        assert proc.stdout is not None
                        for raw in proc.stdout:
                            parsed = self._parse_stream_line(raw)
                            if parsed:
                                last_text.append(parsed)
                            total = sum(self.stats[key] or 0 for key in
                                        ("prompt_tokens", "output_tokens", "cache_read_tokens",
                                         "cache_creation_tokens"))
                            if total >= HARNESS_TOKEN_BUDGET:
                                self.reason = "token_budget"
                                try:
                                    os.killpg(proc.pid, signal.SIGKILL)
                                except OSError:
                                    proc.kill()
                                break
                    t = threading.Thread(target=reader, daemon=True)
                    t.start()
                    remaining = max(0.001, (self.deadline - driver.now()) / 1e9)
                    try:
                        proc.wait(timeout=remaining)
                    except sp.TimeoutExpired:
                        try:
                            os.killpg(proc.pid, signal.SIGKILL)
                        except OSError:
                            proc.kill()
                        proc.wait()
                        t.join(2)
                        self.stats["partial"] = True
                        self.outcome, self.reason = "timeout", "deadline"
                    else:
                        t.join(2)
                        self.stats["exit_code"] = proc.returncode
                        outcome = extract_outcome(last_text[-1] if last_text else None)
                        if self.reason == "token_budget":
                            self.stats["partial"] = True
                            self.outcome = "error"
                        elif outcome is not None:
                            self.outcome, self.reason = outcome, "model_outcome"
                        elif proc.returncode != 0:
                            self.stats["errors"] += 1
                            self.outcome, self.reason = "error", "harness_exit_nonzero"
                        else:
                            self.stats["errors"] += 1
                            self.outcome, self.reason = "error", "missing_outcome_json"
                except OSError:
                    self.stats["errors"] += 1
                    self.outcome, self.reason = "error", "harness_launch_error"
                finally:
                    if proc is not None and proc.poll() is None:
                        try:
                            os.killpg(proc.pid, signal.SIGKILL)
                        except OSError:
                            proc.kill()
                        proc.wait()
                    if proc is not None and proc.stdout is not None:
                        proc.stdout.close()
        ended = driver.now()
        self.finished = min(ended, self.deadline)
        wall_ns = max(0, self.finished - started)
        self.stats["model_ns"] = max(0, wall_ns - self.stats["tool_ns"])
        if self.finished == self.deadline:
            self.outcome, self.reason = "timeout", "deadline"
            self.stats["partial"] = True


def tool_journal(entries):
    """Summarize tool calls for diagnosis: names, timing and Zorn error codes, never submitted text."""
    journal = []
    for entry in entries:
        item = {key: entry[key] for key in ("tool", "ok", "start_ns", "end_ns", "index") if key in entry}
        if isinstance(entry.get("call"), dict):
            item["fn"] = entry["call"].get("fn")
        error = entry.get("error")
        if isinstance(error, dict):
            item["error"] = {"code": error.get("code"), "message": str(error.get("message", ""))[:400]}
            diagnostics = (error.get("details") or {}).get("diagnostics") if isinstance(
                error.get("details"), dict) else None
            if isinstance(diagnostics, list):
                item["error"]["diagnostics"] = [
                    {key: str(diag.get(key, ""))[:200] for key in ("code", "message") if key in diag}
                    for diag in diagnostics[:4] if isinstance(diag, dict)]
        journal.append(item)
    return journal


def safe_query(args):
    if not isinstance(args, list) or not args or args[0] not in {
            "symbols", "snippet", "calls", "accesses", "context"}:
        return False
    allowed = {"--ir-hash", "--offset", "--limit", "--def-kind", "--incoming", "--outgoing", "--read", "--write"}
    return all(isinstance(arg, str) and len(arg) <= 256 and
               (not arg.startswith("-") or arg in allowed) and "/" not in arg and "\\" not in arg
               for arg in args)


def require_both_axes(sample, reads, events):
    """Do not credit a dash until both post-commit axes have been observed."""
    commit = sample["stages"]["committed"]
    eligible = {(event["relative"] + 1, event["key"]) for event in events
                if commit is not None and event["at_ns"] >= commit}
    axes = set()
    for actual, normalized in zip(reads, sample["watch"]["readings"]):
        for item in actual.inputs:
            if item in eligible:
                axes.add("vertical" if item[1] in ("Up", "Down") else "horizontal")
        if normalized["sha256"] == driver.EDITED and axes != {"vertical", "horizontal"}:
            normalized["sha256"] = driver.PARTIAL



class Run(driver.Run):
    def __init__(self, work, output, seeds, held_out, rows, settings, cases, repeat, endpoint, model, identity,
                 harness_rows=()):
        super().__init__(work, output, seeds, held_out, {"baseline", "cold", "warm"}, settings)
        self.selected_rows = [(name, index, None) for name, index in ROWS if name in rows]
        for hrow in harness_rows:
            self.selected_rows.append((hrow["name"], hrow["index"], hrow))
        self.cases, self.repeat = cases, repeat
        self.endpoint, self.model, self.identity = endpoint, model, identity

    def prepare(self):
        original_write = driver.write
        def redacted_write(path, data):
            if path.name == "inputs.json":
                data = dict(data, requests={str(seed): {case: driver.digest(driver.encode(request))
                                                         for case, request in requests.items()}
                                            for seed, requests in data["requests"].items()})
            original_write(path, data)
        driver.write = redacted_write
        try:
            super().prepare()
        finally:
            driver.write = original_write
        for seed in self.seeds:
            self.gold[seed] = workload.extend_gold(self.variants[seed], self.gold[seed])
        driver.write(self.output / "gold.json", {str(seed): gold for seed, gold in self.gold.items()})
        base_settings = dict(self.plan_rows[0]["settings"], effort="low", thinking=False, model=self.model or "none",
                             harness=driver.digest(Path(__file__).read_bytes()), context=str(CONTEXT),
                             tool_budget=TOOL_BUDGET, token_budget=TOKEN_BUDGET, model_seed=MODEL_SEED,
                             num_predict=PREDICT, temperature=0, backend=self.identity,
                             skill_sha256=driver.digest(SKILL.read_bytes()),
                             request_generator_sha256=driver.digest(Path(workload.__file__).read_bytes()),
                             repeat=self.repeat, paraphrases={"development": [0, 1], "held_out": 2})
        template = self.plan_rows[0]
        self.plan_rows = []
        for name, index, hrow in self.selected_rows:
            if hrow is not None:
                row_settings = dict(
                    template["settings"],
                    effort="low", model=hrow["model"], harness=hrow["harness"],
                    harness_version=(hrow.get("identity") or {}).get("version"),
                    harness_sha256=driver.digest(Path(__file__).read_bytes()),
                    context="fresh", tool_budget=TOOL_BUDGET, token_budget=HARNESS_TOKEN_BUDGET,
                    token_count="input, cache reads, cache writes and output of every model call",
                    model_seed=None,
                    backend=hrow.get("identity"),
                    skill_sha256=driver.digest(SKILL.read_bytes()),
                    request_generator_sha256=driver.digest(Path(workload.__file__).read_bytes()),
                    repeat=self.repeat, paraphrases={"development": [0, 1], "held_out": 2},
                )
                perms = ["broker inspect/source/query/call/state/exec/patch via stdio MCP",
                         "no built-in shell/filesystem/web tools",
                         "navigation index " + index, "natural-language request"]
            else:
                row_settings = base_settings
                perms = ["broker inspect/source/call/state/exec/patch",
                         "navigation index " + index,
                         "typed-input floor" if name == "floor" else "natural-language request"]
            workload_hash = driver.digest(driver.encode({"seeds": self.seeds, "cases": self.cases,
                                                          "repeat": self.repeat, "settings": row_settings}))
            self.plan_rows.append(dict(template, id="grid-agent-" + name,
                                       mode="structured" if name == "floor" else "agent",
                                       index=index, workload_sha256=workload_hash, settings=row_settings,
                                       permissions=perms))
        self.trials = []
        for seed in self.seeds:
            variant = self.variants[seed]
            for repeat in range(self.repeat):
                paraphrase = 2 if seed in self.held_out else repeat % 2
                natural = workload.natural_requests(variant, {"generation": 1, "ir_hash": self.gold[seed]["ir_hash"]},
                                                    paraphrase)
                for case in self.cases:
                    gold = self.gold[seed]["cases"][case]
                    for (name, index, hrow), row in zip(self.selected_rows, self.plan_rows):
                        if name == "floor" and case == "vertical_dash":
                            request = dict(schema=driver.scenes.SCHEMA, frame=natural[case]["frame"],
                                           select={"input": "arrow_keys"},
                                           operation={"kind": "vertical_dash", "vertical_tiles": 2,
                                                      "horizontal_tiles": 1, "stop_at_walls": True},
                                           scope="rule")
                        else:
                            request = self.requests[seed][case] if name == "floor" else natural[case]
                        trial = dict(id=f"s{seed}-r{repeat}-{case}-{name}", row=row["id"], seed=seed,
                                     timeout_ns=self.settings["timeout_ms"] * driver.MS,
                                     **{"class": gold["cls"]}, expect=gold["expect"], scope=gold["scope"],
                                     channel=gold["channel"], request_sha256=driver.digest(driver.encode(request)),
                                     scheduled_ns=0, before_sha256=driver.ORIGINAL,
                                     after_sha256=driver.EDITED if gold["expect"] == "effect" else None,
                                     protected_sha256=driver.PROTECTED)
                        self.trials.append((seed, case, name, index, hrow, trial, request))
        self.plan.update(rows=self.plan_rows, trials=[trial for *_, trial, _ in self.trials],
                         frozen_ns=driver.now())
        self.plan["observer"]["revision"] = driver.digest(driver.encode({
            "baseline": self.plan["observer"]["revision"], "runner": base_settings["harness"],
            "workload": base_settings["request_generator_sha256"]}))
        driver.write(self.output / "plan.json", self.plan)
        self.plan_bytes = (self.output / "plan.json").read_bytes()

    def replays(self, variant):
        gold = driver.scenes.gold(variant)["cases"]
        needed = {"mixed" if case == "vertical_dash" else gold[case]["replay"] for case in self.cases}
        return {name: replay for name, replay in
                dict(super().replays(variant), mixed=workload.mixed_replay(self.ticks(0))).items()
                if name in needed}

    def trial(self, index, seed, case, row, row_index, hrow, trial, request, references, attempt=0):
        variant, gold = self.variants[seed], self.gold[seed]["cases"][case]
        folder = self.output / trial["id"]
        folder.mkdir()
        with ExitStack() as stack:
            game = driver.GridGame(stack, self.work / f"t{index}-{attempt}", self.helper, self.settings,
                                   self.files[seed], variant)
            if gold.get("prepatch"):
                patch = self.work / f"prepatch-{index}-{attempt}.zorn"
                patch.write_text(driver.scenes.prepatch(variant, self.gold[seed]["ir_hash"]))
                applied = json.loads(driver.gb.checked([driver.CLI, "--json", "patch", game.address, patch,
                                                        "--probation-ticks", "0"], env=game.env))
                if not applied["ok"]:
                    raise RuntimeError("stale-base preparation failed")
            index_dir, prime_ns = None, 0
            if row_index in ("cold", "warm"):
                index_dir = self.work / f"t{index}-{attempt}-index"
                index_dir.mkdir(mode=0o700)
            if row_index == "warm":
                began = driver.now()
                primed = json.loads(driver.gb.checked([driver.CLI, "--json", "query", game.address, "symbols", "pick",
                                                       "--index-dir", index_dir], env=game.env))
                prime_ns = driver.now() - began
                if not primed["ok"] or not primed["result"]["index"]["published"]:
                    raise RuntimeError("index priming failed")
            before = game.host.call("source")
            proxy = stack.enter_context(driver.Proxy(self.work / f"t{index}-{attempt}.sock", game.address))
            server = threading.Thread(target=proxy.serve_forever)
            server.start()
            stack.callback(server.join)
            stack.callback(proxy.shutdown)
            # Submitted source remains in the temporary work directory, not the evidence bundle.
            broker = driver.Broker(self.work, proxy.server_address, game.env, str(index_dir) if index_dir else None,
                                   [driver.scenes.WINDOW], variant.channels)
            if row == "floor":
                client = driver.Client(proxy, broker, request, trial["timeout_ns"])
            elif hrow is not None:
                client = HarnessClient(proxy, broker, request, trial["timeout_ns"],
                                       hrow["harness"], hrow["model"], hrow.get("identity"))
                client.allowed_calls = {variant.names["game"] + ".pick", variant.names["game"] + ".tiles"}
            else:
                client = AgentClient(proxy, broker, request, trial["timeout_ns"], self.endpoint, self.model)
                client.allowed_calls = {variant.names["game"] + ".pick", variant.names["game"] + ".tiles"}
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
            driver.gb.retain(folder, reads)
            original = driver.Grader
            try:
                driver.Grader = lambda _variant, case_gold: original(workload.grade_variant(variant, case), case_gold)
                sample, history = driver.make_sample(trial, gold, variant, game, client, reads,
                                                     references[gold["replay"]], stalls, dropped, restarts, before)
            finally:
                driver.Grader = original
            if case == "vertical_dash":
                require_both_axes(sample, reads, game.input_events)
            sample["metrics"]["index_build_ns"] += prime_ns
            stats = getattr(client, "stats", None)
            if stats is not None:
                elapsed_agent = min(stats["model_ns"], client.finished - client.arrival)
                reasoning = stats.get("reasoning_ns")
                if isinstance(reasoning, int):
                    reasoning = min(reasoning, elapsed_agent)
                # The harness reports its model API time; it is the agent's wait.
                wait = stats.get("api_ns")
                if isinstance(wait, int):
                    wait = min(wait, elapsed_agent - (reasoning or 0))
                sample["metrics"].update(agent_elapsed_ns=elapsed_agent,
                                         agent_wait_ns=wait, agent_reasoning_ns=reasoning,
                                         tool_calls=len(broker.tools))
            note = dict(reason=client.reason, retries=client.retries, model=stats, index_prime_ns=prime_ns,
                        tools=tool_journal(broker.tools),
                        session=game.session, input_events=game.input_events,
                        wire=[{key: event[key] for key in ("method", "start_ns", "end_ns", "ok", "sent_bytes",
                                                           "received_bytes", "bytes") if key in event}
                              for event in proxy.events],
                        publications=[{key: entry[key] for key in ("seq", "status", "kind", "gen", "ir_hash")
                                       if key in entry} for entry in history])
            driver.write(folder / "runner.json", note)
            return sample, note

    def execute(self):
        self.prepare()
        trace = dict(schema=driver.score.SCHEMA, plan_sha256=driver.digest(self.plan_bytes),
                     clock=self.plan["clock"], samples=[])
        driver.write(self.output / "freeze.json", {"sha256": trace["plan_sha256"], "frozen_ns": self.plan["frozen_ns"]})
        driver.write(self.output / "trace.json", trace)
        failures, notes, references = {}, {}, {}
        for index, (seed, case, row, row_index, hrow, trial, request) in enumerate(self.trials):
            if seed not in references:
                references[seed] = self.references(seed)
            rejected = []
            for attempt in range(driver.TRIAL_ATTEMPTS):
                try:
                    sample, note = self.trial(index, seed, case, row, row_index, hrow, trial, request, references[seed], attempt)
                except (OSError, RuntimeError, ValueError, KeyError, sp.SubprocessError) as error:
                    detail = "observer gap" if driver.HARNESS_GAP.search(str(error)) else type(error).__name__
                    rejected.append(detail)
                    driver.write(self.output / trial["id"] / "rejected.json", {"error": detail})
                    if attempt + 1 < driver.TRIAL_ATTEMPTS and driver.HARNESS_GAP.search(str(error)):
                        (self.output / trial["id"]).rename(self.output / f"{trial['id']}.attempt{attempt + 1}")
                        continue
                    failures[trial["id"]] = detail
                else:
                    notes[trial["id"]] = dict(note, harness_reruns=rejected)
                    trace["samples"].append(sample)
                    driver.write(self.output / "trace.json", trace)
                break
        if failures:
            raise RuntimeError("incomplete trial evidence: " + json.dumps(failures, sort_keys=True))
        report = driver.score.score(self.plan_bytes, trace)
        driver.write(self.output / "score.json", report)
        summary = {"accepted": report["accepted"], "seeds": self.seeds, "held_out": self.held_out,
                   "rows": report["rows"], "notes": notes,
                   "floor": "deterministic typed-input floor; not equivalent natural-language input"}
        driver.write(self.output / "paired.json", summary)
        return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mcp-server", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--mcp-calls", default="", help=argparse.SUPPRESS)
    parser.add_argument("--profile", choices=["low-effort"])
    parser.add_argument("--game", choices=["grid"], default="grid")
    parser.add_argument("--backend")
    parser.add_argument("--model")
    parser.add_argument("--harness-row", action="append", default=[],
                        help="external CLI harness row HARNESS:MODEL[:INDEX] (e.g. claude-code:claude-haiku-5-5:warm)")
    parser.add_argument("--cases", default=",".join((*driver.scenes.CASES, "vertical_dash")))
    parser.add_argument("--seeds", default="1")
    parser.add_argument("--held-out", type=int, default=1)
    parser.add_argument("--repeat", type=int, default=2)
    parser.add_argument("--timeout-ms", type=int, default=None,
                        help="per-trial deadline; harness rows default to the profile's low_effort_agent "
                             "timeout_ms, model rows to 6000")
    parser.add_argument("--rows", default=None)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.mcp_server is not None:
        return run_mcp_server(args.mcp_server, tuple(fn for fn in args.mcp_calls.split(",") if fn))
    if not args.profile:
        parser.error("--profile is required")
    if args.timeout_ms is None:
        args.timeout_ms = (json.loads(PROFILE.read_text())["workloads"]["low_effort_agent"]["timeout_ms"]
                           if args.harness_row else 6000)
    if args.rows is None:
        rows = ["floor"] if args.harness_row else [name for name, _ in ROWS]
    else:
        rows = [r for r in args.rows.split(",") if r]
    cases = args.cases.split(",")
    if len(set(rows)) != len(rows) or not set(rows) <= {name for name, _ in ROWS}:
        parser.error("invalid rows")
    if not rows and not args.harness_row:
        parser.error("select at least one row or --harness-row")
    if not cases or len(set(cases)) != len(cases) or not set(cases) <= {*driver.scenes.CASES, "vertical_dash"}:
        parser.error("invalid cases")
    try:
        seeds = [int(value) for value in args.seeds.split(",")]
    except ValueError:
        parser.error("invalid seeds")
    if len(set(seeds)) != len(seeds) or any(seed < 0 for seed in seeds) or args.held_out < 0 or args.repeat < 1 or args.timeout_ms < 1000:
        parser.error("seeds, held-out, repeat or timeout out of range (minimum timeout 1000ms)")
    harness_rows = []
    seen_names = set(rows)
    for spec in args.harness_row:
        try:
            hrow = parse_harness_row(spec)
        except ValueError as err:
            parser.error(str(err))
        if hrow["name"] in seen_names:
            parser.error(f"duplicate row {hrow['name']!r}")
        seen_names.add(hrow["name"])
        try:
            hrow["identity"] = harness_identity(hrow["harness"], hrow["model"])
        except (OSError, sp.SubprocessError):
            print(json.dumps({"ok": False, "status": "unavailable",
                              "error": f"harness {hrow['harness']} unavailable"}))
            return 2
        harness_rows.append(hrow)
    identity = None
    if any(row != "floor" for row in rows):
        if not args.backend or not args.model:
            print(json.dumps({"ok": False, "status": "unavailable", "error": "explicit --backend and --model required"}))
            return 2
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}", args.model) or "://" in args.model:
            parser.error("invalid model name")
        endpoint = args.backend.rstrip("/")
        try:
            parsed = urllib.parse.urlsplit(endpoint)
            valid = (parsed.scheme in ("http", "https") and parsed.hostname and parsed.port != 0 and
                     not parsed.username and not parsed.password and not parsed.query and not parsed.fragment)
        except ValueError:
            valid = False
        if not valid:
            parser.error("invalid backend endpoint")
        try:
            identity = backend_identity(endpoint, args.model)
        except (OSError, ValueError, KeyError, urllib.error.URLError):
            print(json.dumps({"ok": False, "status": "unavailable", "error": "backend or model unavailable"}))
            return 2
    else:
        endpoint = None
    held = set()
    while len(held) < args.held_out:
        seed = secrets.randbelow(2**31) + 1000
        if seed not in seeds:
            held.add(seed)
    held = sorted(held)
    output = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="zorn-agent-grid-"))
    try:
        if args.output:
            output.mkdir(mode=0o700)
        settings = dict(driver.SETTINGS, timeout_ms=args.timeout_ms)
        with tempfile.TemporaryDirectory(prefix="zorn-agent-", dir="/tmp") as work:
            summary = Run(Path(work), output, seeds + held, held, set(rows), settings, cases, args.repeat,
                          endpoint, args.model, identity, harness_rows=harness_rows).execute()
        print(json.dumps({"ok": summary["accepted"], "evidence": str(output), "accepted": summary["accepted"],
                          "seeds": seeds + held, "held_out": held}, sort_keys=True))
        return 0 if summary["accepted"] else 1
    except (OSError, ValueError, RuntimeError, sp.SubprocessError) as error:
        detail = type(error).__name__
        if output.is_dir():
            driver.write(output / "rejected.json", {"error": detail})
        print(json.dumps({"ok": False, "status": "error", "evidence": str(output), "error": detail}))
        return 1


if __name__ == "__main__":
    sys.exit(main())
