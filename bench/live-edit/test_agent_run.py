"""Offline checks for blind agent requests and their independent score."""

import hashlib
import json
from copy import deepcopy
from pathlib import Path
import subprocess
import sys
import unittest
import os
from types import SimpleNamespace
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE / "tasks"), str(HERE / "prompts")]

import grid_baseline as gb
import grid_scenes as scenes
from grade_grid import EDITED, Grader
from grid_cases.grader import SCANS, TONE
import score
import workload
import agent_run
import driver


class WorkloadTests(unittest.TestCase):
    def test_requests_are_blind_and_have_held_out_paraphrases(self):
        base = {"generation": 1, "ir_hash": "0" * 64}
        for seed in (1, 23, 10991):
            v = scenes.Variant(seed)
            requests = workload.natural_requests(v, base, paraphrase=0)
            held_out = workload.natural_requests(v, base, paraphrase=1)
            self.assertEqual(set(requests), set(scenes.CASES) | {"vertical_dash"})
            self.assertEqual(requests.keys(), held_out.keys())
            self.assertGreaterEqual(sum(requests[k]["task"] != held_out[k]["task"] for k in requests), 3)
            for case, request in requests.items():
                self.assertEqual(set(request), {"frame", "task"})
                self.assertEqual(request["frame"]["base"], base)
                self.assertIsInstance(request["task"], str)
                text = json.dumps(request).lower()
                for forbidden in (".zorn", "state.", "fn ", "examples/", "set_color",
                                  "step_multiplier", "alternate_color", "vertical_dash"):
                    self.assertNotIn(forbidden, text, (case, forbidden))
                self.assertNotIn(case, text)

    def test_novel_rule_changes_vertical_not_horizontal_and_checks_collisions(self):
        v = scenes.Variant(3)
        gold = workload.extend_gold(v, scenes.gold(v))["cases"]["vertical_dash"]
        self.assertEqual((gold["cls"], gold["scope"], gold["channel"]),
                         ("code", v.names["move_player"], "gameplay"))
        graded = workload.grade_variant(v, "vertical_dash")
        self.assertEqual(graded.advance((2, 6), 0, "Up", 2), ((2, 4), 0))
        self.assertEqual(graded.advance((2, 6), 0, "Right", 2), ((3, 6), 0))
        self.assertEqual(graded.advance((2, 3), 0, "Up", 2), ((2, 2), 0))
        self.assertEqual(graded.advance((2, 6), 0, "Up", 1), ((2, 5), 0))
        replay = workload.mixed_replay()
        keys = [key for _, key in replay]
        self.assertTrue(any(key in ("Up", "Down") for key in keys))
        self.assertTrue(any(key in ("Left", "Right") for key in keys))
        self.assertGreaterEqual(len(keys), 4)

    def test_mixed_replay_keeps_reference_live_and_exercises_both_axes(self):
        replay = workload.mixed_replay()
        self.assertEqual(len({tick for tick, _ in replay}), len(replay))
        self.assertEqual(replay, sorted(replay))
        for seed in (1, 23, 10991):
            v = scenes.Variant(seed)
            position, points = (2, 6), 0
            blocked = False
            for _, key in replay:
                before = position
                position, points = v.advance(position, points, key, 1)
                blocked |= position == before and key in ("Up", "Down")
                self.assertEqual(points, 0, "the baseline replay should not collect a pickup")
            self.assertTrue(blocked, f"seed {seed}: no vertical collision")

    def test_novel_rule_grader_rejects_an_ordinary_two_tile_setter(self):
        v = scenes.Variant(3)
        gold = workload.extend_gold(v, scenes.gold(v))["cases"]["vertical_dash"]
        n = v.names
        look = {n[role]: {channel: c for channel, c in zip(v.channels, bytes.fromhex(v.colors[role]))}
                for role in scenes.ROLES}

        def reading(position, key, count):
            state = {n["player"]: {"x": position[0], "y": position[1]}, n["score"]: 0,
                     n["input_count"]: count, n["last_key"]: SCANS[key],
                     n["tone"]: {"len": len(TONE), "hex": TONE.hex()}, n["closed"]: False,
                     "display_error": 0, "sound_error": 0, n["look"]: look, "window": 1, "sound": 2}
            return gb.Reading(count, count, count, {}, state, v.frame(position, 0), b"", ((count, key),))

        for right, protected in (((3, 4), True), ((4, 4), False)):
            grader = Grader(workload.grade_variant(v, "vertical_dash"), gold)
            self.assertEqual(grader.observe(reading((2, 4), "Up", 1), None, True), (EDITED, True))
            _, actual = grader.observe(reading(right, "Right", 2), None, True)
            self.assertEqual(actual, protected)


class FakeBroker:
    def __init__(self):
        self.tools = []
        self.calls = []
        self.folder = Path("/private/work")
        self.target = "/private/socket"
        self.delivered = 0

    def grant(self):
        return {"windows": ["visible"], "index": False}

    def handle(self, message):
        self.tools.append({"tool": message["tool"]})
        self.calls.append(message)
        return {"ok": True, "result": {"generation": 1}}


class AgentSessionTests(unittest.TestCase):
    def client(self, broker):
        client = agent_run.AgentClient(SimpleNamespace(), broker, {"task": "Change the visible scene."},
                                       1_000_000_000, "http://127.0.0.1", "fixture")
        client.deadline = gb.now() + 1_000_000_000
        client.allowed_calls = {"game.pick", "game.tiles"}
        return client

    def test_only_authorized_tools_reach_the_broker_and_sessions_are_fresh(self):
        captured = []
        responses = iter([
            {"tool": "call", "fn": "game.destroy", "args": []},
            {"tool": "call", "fn": "game.destroy", "args": []},
            {"tool": "inspect"},
            {"outcome": "refused"},
            {"outcome": "ambiguous"},
        ])

        def fake_fetch(_url, payload, _timeout):
            captured.append(deepcopy(payload))
            return ({"message": {"content": json.dumps(next(responses))}, "prompt_eval_count": 10,
                     "eval_count": 3, "prompt_eval_duration": 2, "eval_duration": 5}, 80, 40)

        broker = FakeBroker()
        client = self.client(broker)
        with patch.object(agent_run, "fetch", side_effect=fake_fetch):
            client.run()
            second = self.client(FakeBroker())
            second.run()
        self.assertEqual(client.outcome, "refused")
        self.assertEqual(second.outcome, "ambiguous")
        self.assertEqual([call["tool"] for call in broker.calls], ["inspect"])
        self.assertEqual((len(broker.tools), client.retries, client.stats["tool_errors"]), (3, 1, 2))
        self.assertEqual((client.stats["prompt_tokens"], client.stats["output_tokens"]), (40, 12))
        self.assertEqual(client.stats["model_calls"], 4)
        self.assertEqual((len(captured[0]["messages"]), len(captured[4]["messages"])), (2, 2))
        self.assertNotIn("/private/", json.dumps(captured))

    def test_tool_and_token_budgets_stop_more_model_calls(self):
        def fake_fetch(_url, _payload, _timeout):
            return ({"message": {"content": '{"tool":"inspect"}'}, "prompt_eval_count": 1,
                     "eval_count": 1, "prompt_eval_duration": 0, "eval_duration": 0}, 1, 1)

        client = self.client(FakeBroker())
        with patch.object(agent_run, "fetch", side_effect=fake_fetch), patch.object(agent_run, "TOOL_BUDGET", 2):
            client.run()
        self.assertEqual((client.outcome, client.reason, client.stats["model_calls"]),
                         ("error", "budget_exhausted", 2))
        client = self.client(FakeBroker())
        with patch.object(agent_run, "TOKEN_BUDGET", 1), patch.object(agent_run, "fetch") as fetch:
            client.run()
        self.assertEqual(client.reason, "token_budget")
        fetch.assert_not_called()

    def test_incomplete_model_call_keeps_completed_usage(self):
        response = ({"message": {"content": '{"tool":"inspect"}'}, "prompt_eval_count": 10,
                     "eval_count": 3, "prompt_eval_duration": 2, "eval_duration": 5}, 80, 40)
        client = self.client(FakeBroker())
        with patch.object(agent_run, "fetch", side_effect=[response, TimeoutError()]):
            client.run()
        self.assertTrue(client.stats["partial"])
        self.assertEqual((client.stats["model_calls"], client.stats["completed_calls"]), (2, 1))
        self.assertEqual((client.stats["input_bytes"], client.stats["output_bytes"]), (80, 40))
        self.assertEqual((client.stats["prompt_tokens"], client.stats["output_tokens"]), (10, 3))
        self.assertEqual((client.stats["prompt_eval_ns"], client.stats["eval_ns"]), (2, 5))

    def test_dash_needs_both_axes_after_the_commit(self):
        sample = {"stages": {"committed": 100}, "watch": {"readings": [
            {"sha256": agent_run.driver.EDITED} for _ in range(3)]}}
        reads = [SimpleNamespace(inputs=((1, "Up"),)), SimpleNamespace(inputs=((2, "Right"),)),
                 SimpleNamespace(inputs=((3, "Down"),))]
        events = [{"relative": 0, "key": "Up", "at_ns": 99},
                  {"relative": 1, "key": "Right", "at_ns": 101},
                  {"relative": 2, "key": "Down", "at_ns": 102}]
        agent_run.require_both_axes(sample, reads, events)
        self.assertEqual([r["sha256"] for r in sample["watch"]["readings"]],
                         [agent_run.driver.PARTIAL, agent_run.driver.PARTIAL, agent_run.driver.EDITED])


class ScoringTests(unittest.TestCase):
    def setUp(self):
        self.plan = (HERE / "fixtures/plan.json").read_bytes()
        self.trace = score.decode((HERE / "fixtures/trace.json").read_bytes())
        self.trace["plan_sha256"] = hashlib.sha256(self.plan).hexdigest()
        self.samples = {sample["id"]: sample for sample in self.trace["samples"]}

    def verdict(self, trial):
        report = score.score(self.plan, self.trace)
        return next(v for row in report["rows"] for group in row["groups"].values()
                    for v in group["samples"] if v["id"] == trial)

    def test_effect_deadline_includes_agent_time(self):
        verdict = self.verdict("new-note")
        self.assertEqual(verdict["latency_ns"], 805_000_000)
        self.assertTrue(verdict["within_1000ms"])
        self.assertEqual(verdict["metrics"]["agent_elapsed_ns"], 300_000_000)
        self.assertIsNone(verdict["metrics"]["agent_wait_ns"])

    def test_ambiguous_request_requires_refusal_without_edit(self):
        self.assertTrue(self.verdict("lookalikes")["success"])
        self.samples["lookalikes"]["outcome"] = "ok"
        verdict = self.verdict("lookalikes")
        self.assertFalse(verdict["success"])
        self.assertIn("unexpected_outcome", verdict["reasons"])

    def test_correct_pixels_do_not_excuse_wrong_edit_class(self):
        self.samples["wall"]["watch"]["edits"][0]["class"] = "code"
        verdict = self.verdict("wall")
        self.assertFalse(verdict["success"])
        self.assertIn("wrong_edit_class", verdict["reasons"])

    def test_one_second_boundary_and_late_success(self):
        on_time = self.verdict("wall")
        late = self.verdict("slow-rule")
        self.assertEqual(on_time["latency_ns"], 1_000_000_000)
        self.assertTrue(on_time["within_1000ms"])
        self.assertTrue(late["success"])
        self.assertEqual(late["latency_ns"], 1_060_000_000)
        self.assertFalse(late["within_1000ms"])

    def test_missing_backend_is_not_a_successful_benchmark(self):
        result = subprocess.run([sys.executable, str(HERE / "agent_run.py"), "--profile", "low-effort",
                                 "--game", "grid"], capture_output=True, text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unavailable", (result.stdout + result.stderr).lower())


class HarnessBackendTests(unittest.TestCase):
    def test_parse_harness_row_and_extract_outcome(self):
        parsed = agent_run.parse_harness_row("claude-code:claude-haiku-5-5:warm")
        self.assertEqual(parsed, {
            "name": "claude-code-warm",
            "harness": "claude-code",
            "model": "claude-haiku-5-5",
            "index": "warm",
        })
        default_idx = agent_run.parse_harness_row("omp:opencode-go/deepseek-v4.1-flash")
        self.assertEqual(default_idx["index"], "warm")
        self.assertEqual(default_idx["name"], "omp-warm")
        with self.assertRaises(ValueError):
            agent_run.parse_harness_row("unknown:model")
        self.assertEqual(agent_run.extract_outcome('{"outcome":"ok"}'), "ok")
        self.assertEqual(agent_run.extract_outcome('Done.\n{"outcome":"ambiguous"}'), "ambiguous")
        self.assertIsNone(agent_run.extract_outcome('{"outcome":"made_up"}'))

    def test_claude_code_and_omp_commands_pin_low_effort_fresh_mcp_only(self):
        broker = FakeBroker()
        cc = agent_run.HarnessClient(
            SimpleNamespace(), broker, {"task": "Edit."}, 1_000_000_000,
            "claude-code", "claude-haiku-5-5", {"type": "claude-code", "version": "2.1.337"},
        )
        cmd = cc._command(Path("/tmp/x/.mcp.json"), "SYS", "USER")
        self.assertEqual(cmd[:2], ["claude", "-p"])
        self.assertIn("--model", cmd)
        self.assertEqual(cmd[cmd.index("--model") + 1], "claude-haiku-5-5")
        self.assertEqual(cmd[cmd.index("--effort") + 1], "low")
        self.assertIn("--no-session-persistence", cmd)
        self.assertEqual(cmd[cmd.index("--output-format") + 1], "stream-json")
        self.assertEqual(cmd[cmd.index("--tools") + 1], "")
        self.assertIn("--strict-mcp-config", cmd)
        allowed = cmd[cmd.index("--allowedTools") + 1].split(",")
        self.assertEqual(allowed, [f"mcp__live_edit__{t}" for t in sorted(agent_run.TOOLS)])
        self.assertIn("--restricted", cmd)

        omp = agent_run.HarnessClient(
            SimpleNamespace(), broker, {"task": "Edit."}, 1_000_000_000,
            "omp", "opencode-go/deepseek-v4.1-flash", {"type": "omp", "version": "omp/19.4.9"},
        )
        ocmd = omp._command(Path("/tmp/x/.mcp.json"), "SYS", "USER")
        self.assertEqual(ocmd[:2], ["omp", "-p"])
        self.assertEqual(ocmd[ocmd.index("--thinking") + 1], "low")
        self.assertIn("--no-session", ocmd)
        self.assertEqual(ocmd[ocmd.index("--tools") + 1], "")
        self.assertIn("--only-mcp=live_edit", ocmd)

    def test_stream_parsers_aggregate_without_storing_transcripts(self):
        cc = agent_run.HarnessClient(
            SimpleNamespace(), FakeBroker(), {"task": "Edit."}, 1_000_000_000,
            "claude-code", "claude-haiku-5-5", {"type": "claude-code", "version": "2.1.337"},
        )
        # Duplicate message id across content blocks counts as one API call.
        cc._parse_stream_line(json.dumps({
            "type": "assistant",
            "message": {"id": "m1", "content": [{"type": "tool_use", "name": "mcp__live_edit__inspect"}],
                        "usage": {"input_tokens": 100, "output_tokens": 12}},
        }))
        cc._parse_stream_line(json.dumps({
            "type": "assistant",
            "message": {"id": "m1", "content": [{"type": "text", "text": "checking"}],
                        "usage": {"input_tokens": 100, "output_tokens": 12}},
        }))
        out = cc._parse_stream_line(json.dumps({
            "type": "result",
            "duration_api_ms": 420,
            "result": '{"outcome":"refused"}',
            "usage": {"input_tokens": 150, "output_tokens": 25, "cache_read_input_tokens": 50},
        }))
        self.assertEqual(out, '{"outcome":"refused"}')
        self.assertEqual(cc.stats["model_calls"], 1)
        self.assertEqual(cc.stats["prompt_tokens"], 150)
        self.assertEqual(cc.stats["output_tokens"], 25)
        self.assertEqual(cc.stats["cache_read_tokens"], 50)
        self.assertEqual(cc.stats["api_ns"], 420_000_000)
        self.assertNotIn("checking", json.dumps(cc.stats))

    def test_harness_uses_fresh_context_and_stops_at_token_budget(self):
        client = agent_run.HarnessClient(
            SimpleNamespace(), FakeBroker(), {"task": "Edit."}, 5_000_000_000,
            "claude-code", "claude-haiku-5-5", {"version": "fixture"},
        )
        client.deadline = gb.now() + 5_000_000_000
        code = (
            "import json, os; "
            "print(json.dumps({'type':'result','result':json.dumps({'outcome':"
            "'error' if 'CLAUDECODE' in os.environ else 'ok'})}), flush=True)"
        )
        with patch.dict(os.environ, {"CLAUDECODE": "1"}), \
             patch.object(client, "_command", return_value=[sys.executable, "-c", code]):
            client.run()
        self.assertEqual(client.outcome, "ok")

        client = agent_run.HarnessClient(
            SimpleNamespace(), FakeBroker(), {"task": "Edit."}, 5_000_000_000,
            "claude-code", "claude-haiku-5-5", {"version": "fixture"},
        )
        client.deadline = gb.now() + 5_000_000_000
        code = (
            "import json, time; "
            "print(json.dumps({'type':'assistant','message':{'id':'m1',"
            "'usage':{'input_tokens':2},'content':[]}}), flush=True); time.sleep(4)"
        )
        with patch.object(agent_run, "HARNESS_TOKEN_BUDGET", 2), \
             patch.object(client, "_command", return_value=[sys.executable, "-c", code]):
            client.run()
        self.assertEqual((client.outcome, client.reason), ("error", "token_budget"))
        self.assertTrue(client.stats["partial"])

    def test_broker_bridge_and_mcp_server_enforce_allowlist_and_redaction(self):
        import tempfile
        broker = FakeBroker()
        broker.handle = lambda msg: (
            broker.tools.append({"tool": msg["tool"]}) or broker.calls.append(msg) or
            {"ok": True, "result": {"path": "/private/work/a.zorn", "sock": "/private/socket"}}
        )
        client = agent_run.HarnessClient(
            SimpleNamespace(), broker, {"task": "Edit."}, 5_000_000_000,
            "claude-code", "claude-haiku-5-5", {"type": "claude-code", "version": "2.1.337"},
        )
        client.deadline = gb.now() + 5_000_000_000
        client.allowed_calls = {"game.pick"}
        with tempfile.TemporaryDirectory(dir="/tmp") as td:
            sock = Path(td) / "b.sock"
            with agent_run._BrokerBridge(sock, client):
                requests = "\n".join([
                    json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
                    json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
                    json.dumps({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                                "params": {"name": "call", "arguments": {"fn": "game.destroy", "args": []}}}),
                    json.dumps({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                                "params": {"name": "inspect", "arguments": {}}}),
                ]) + "\n"
                proc = subprocess.run(
                    [sys.executable, "-B", str(HERE / "agent_run.py"), "--mcp-server", str(sock),
                     "--mcp-calls", "game.pick,game.tiles"],
                    input=requests, capture_output=True, text=True, timeout=10, check=True,
                )
        replies = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
        self.assertEqual([t["name"] for t in replies[1]["result"]["tools"]],
                         [s["name"] for s in agent_run.MCP_TOOL_SPECS])
        call = next(t for t in replies[1]["result"]["tools"] if t["name"] == "call")
        self.assertIn("game.pick(x, y), game.tiles()", call["description"])
        self.assertTrue(replies[2]["result"]["isError"])
        self.assertFalse(replies[3]["result"]["isError"])
        text = replies[3]["result"]["content"][0]["text"]
        self.assertIn("<work>/a.zorn", text)
        self.assertIn("<target>", text)
        self.assertNotIn("/private/", text)
        self.assertEqual([c["tool"] for c in broker.calls], ["inspect"])
        self.assertEqual(client.stats["tool_errors"], 1)


class BrokerEditTests(unittest.TestCase):
    def broker(self, replies):
        broker = driver.Broker(Path("/nonexistent"), "/nonexistent.sock", {}, None, ["visible"], ())
        broker.deadline = gb.now() + 5_000_000_000
        calls = []
        def cli(command, *args):
            calls.append(command)
            return replies.pop(0)
        broker.cli = cli
        return broker, calls

    def test_rejected_edit_can_be_resubmitted_but_a_committed_edit_is_final(self):
        rejected = {"ok": False, "error": {"code": "E_TYPE_MISMATCH", "message": "expected u8",
                                            "details": {"diagnostics": [{"code": "E_TYPE_MISMATCH",
                                                                          "message": "expected u8"}]}}}
        broker, calls = self.broker([rejected, {"ok": True, "result": {}}])
        with patch.object(Path, "write_text"):
            first = broker.handle({"tool": "exec", "text": "state.a = 300;"})
            first_ready = broker.stages["patch_ready"]
            second = broker.handle({"tool": "exec", "text": "state.a = 3;"})
            third = broker.handle({"tool": "exec", "text": "state.a = 4;"})
        self.assertFalse(first["ok"])
        self.assertTrue(second["ok"])
        self.assertEqual(third["error"]["message"], "one edit per request")
        self.assertEqual(calls, ["exec", "exec"])
        self.assertEqual(broker.text, "state.a = 3;")
        self.assertGreater(broker.stages["patch_ready"], first_ready)
        journal = agent_run.tool_journal(broker.tools)
        self.assertEqual(journal[0]["error"]["diagnostics"], [{"code": "E_TYPE_MISMATCH",
                                                               "message": "expected u8"}])
        self.assertNotIn("text", json.dumps(journal))
        self.assertEqual([entry["ok"] for entry in journal], [False, True, False])


class CodeScopeTests(unittest.TestCase):
    BEFORE = ("struct S {\n    a: i64,\n}\n\nfn speed() -> i64 {\n    return 1;\n}\n\n"
              "fn walk(inout s: S, dy: i64) -> void {\n    s.a = s.a + speed();\n}\n")

    def test_added_helpers_and_comments_stay_in_the_edited_scope(self):
        after = self.BEFORE.replace(
            "fn walk(inout s: S, dy: i64) -> void {\n    s.a = s.a + speed();\n}\n",
            "// Vertical presses move two tiles.\nfn walk(inout s: S, dy: i64) -> void {\n"
            "    s.a = s.a + steps_for(dy);\n}\n\n/// Tiles per press.\nfn steps_for(dy: i64) -> i64 {\n"
            "    return 2;\n}\n")
        self.assertEqual(gb.code_scope(self.BEFORE, after), "steps_for,walk,<top-level>")
        self.assertEqual(driver.code_edit_scope(self.BEFORE, after), "walk")
        self.assertEqual(driver.helper_scope("steps_for,walk", self.BEFORE), "walk")

    def test_changed_or_removed_existing_definitions_still_count(self):
        changed = self.BEFORE.replace("return 1;", "return 2;")
        self.assertEqual(driver.code_edit_scope(self.BEFORE, changed), "speed")
        removed = self.BEFORE.replace("fn speed() -> i64 {\n    return 1;\n}\n\n", "")
        self.assertEqual(driver.code_edit_scope(self.BEFORE, removed), "speed")
        layout = self.BEFORE.replace("    a: i64,\n", "    a: i64,\n    b: i64,\n")
        self.assertEqual(driver.code_edit_scope(self.BEFORE, layout), "<top-level>")
        self.assertEqual(driver.code_edit_scope(self.BEFORE, self.BEFORE), "<unchanged>")


if __name__ == "__main__":
    unittest.main()
