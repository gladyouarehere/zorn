#!/usr/bin/env python3
"""Opt-in low-effort agent benchmark paired with the typed-input floor."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
import secrets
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
TOOLS = {"inspect", "source", "query", "call", "state", "exec", "patch"}
TOOL_BUDGET = 16
TOKEN_BUDGET = 131072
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
    def __init__(self, work, output, seeds, held_out, rows, settings, cases, repeat, endpoint, model, identity):
        super().__init__(work, output, seeds, held_out, {"baseline", "cold", "warm"}, settings)
        self.selected_rows = [item for item in ROWS if item[0] in rows]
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
        settings = dict(self.plan_rows[0]["settings"], effort="low", thinking=False, model=self.model or "none",
                        harness=driver.digest(Path(__file__).read_bytes()), context=str(CONTEXT),
                        tool_budget=TOOL_BUDGET, token_budget=TOKEN_BUDGET, model_seed=MODEL_SEED,
                        num_predict=PREDICT, temperature=0, backend=self.identity,
                        skill_sha256=driver.digest(SKILL.read_bytes()),
                        request_generator_sha256=driver.digest(Path(workload.__file__).read_bytes()),
                        repeat=self.repeat, paraphrases={"development": [0, 1], "held_out": 2})
        workload_hash = driver.digest(driver.encode({"seeds": self.seeds, "cases": self.cases,
                                                      "repeat": self.repeat, "settings": settings}))
        template = self.plan_rows[0]
        self.plan_rows = [dict(template, id="grid-agent-" + name, mode="structured" if name == "floor" else "agent",
                               index=index, workload_sha256=workload_hash, settings=settings,
                               permissions=["broker inspect/source/call/state/exec/patch",
                                            "navigation index " + index,
                                            "typed-input floor" if name == "floor" else "natural-language request"])
                          for name, index in self.selected_rows]
        self.trials = []
        for seed in self.seeds:
            variant = self.variants[seed]
            for repeat in range(self.repeat):
                paraphrase = 2 if seed in self.held_out else repeat % 2
                natural = workload.natural_requests(variant, {"generation": 1, "ir_hash": self.gold[seed]["ir_hash"]},
                                                    paraphrase)
                for case in self.cases:
                    gold = self.gold[seed]["cases"][case]
                    for (name, _), row in zip(self.selected_rows, self.plan_rows):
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
                        self.trials.append((seed, case, name, trial, request))
        self.plan.update(rows=self.plan_rows, trials=[trial for _, _, _, trial, _ in self.trials],
                         frozen_ns=driver.now())
        self.plan["observer"]["revision"] = driver.digest(driver.encode({
            "baseline": self.plan["observer"]["revision"], "runner": settings["harness"],
            "workload": settings["request_generator_sha256"]}))
        driver.write(self.output / "plan.json", self.plan)
        self.plan_bytes = (self.output / "plan.json").read_bytes()

    def replays(self, variant):
        gold = driver.scenes.gold(variant)["cases"]
        needed = {"mixed" if case == "vertical_dash" else gold[case]["replay"] for case in self.cases}
        return {name: replay for name, replay in
                dict(super().replays(variant), mixed=workload.mixed_replay()).items() if name in needed}

    def trial(self, index, seed, case, row, trial, request, references, attempt=0):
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
            if row in ("cold", "warm"):
                index_dir = self.work / f"t{index}-{attempt}-index"
                index_dir.mkdir(mode=0o700)
            if row == "warm":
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
                sample["metrics"].update(agent_elapsed_ns=min(stats["model_ns"], client.finished - client.arrival),
                                         agent_wait_ns=None, agent_reasoning_ns=None, tool_calls=len(broker.tools))
            note = dict(reason=client.reason, retries=client.retries, model=stats, index_prime_ns=prime_ns,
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
        for index, (seed, case, row, trial, request) in enumerate(self.trials):
            if seed not in references:
                references[seed] = self.references(seed)
            rejected = []
            for attempt in range(driver.TRIAL_ATTEMPTS):
                try:
                    sample, note = self.trial(index, seed, case, row, trial, request, references[seed], attempt)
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
    parser.add_argument("--profile", choices=["low-effort"], required=True)
    parser.add_argument("--game", choices=["grid"], default="grid")
    parser.add_argument("--backend")
    parser.add_argument("--model")
    parser.add_argument("--cases", default=",".join((*driver.scenes.CASES, "vertical_dash")))
    parser.add_argument("--seeds", default="1")
    parser.add_argument("--held-out", type=int, default=1)
    parser.add_argument("--repeat", type=int, default=2)
    parser.add_argument("--timeout-ms", type=int, default=6000)
    parser.add_argument("--rows", default=",".join(name for name, _ in ROWS))
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    rows, cases = args.rows.split(","), args.cases.split(",")
    if not rows or len(set(rows)) != len(rows) or not set(rows) <= {name for name, _ in ROWS}:
        parser.error("invalid rows")
    if not cases or len(set(cases)) != len(cases) or not set(cases) <= {*driver.scenes.CASES, "vertical_dash"}:
        parser.error("invalid cases")
    try:
        seeds = [int(value) for value in args.seeds.split(",")]
    except ValueError:
        parser.error("invalid seeds")
    if len(set(seeds)) != len(seeds) or any(seed < 0 for seed in seeds) or args.held_out < 0 or args.repeat < 1 or args.timeout_ms < 1000:
        parser.error("seeds, held-out, repeat or timeout out of range (minimum timeout 1000ms)")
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
                          endpoint, args.model, identity).execute()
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
