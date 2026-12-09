"""Unit tests for the blind-authoring analyzer, shim and preflight on synthetic input.

Run: python3 -IB -m unittest discover -s tests/agent/blind-authoring -p 'test_*.py'
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import analyze  # noqa: E402
import sandbox_preflight  # noqa: E402

T0 = 1000.0


def assistant(*blocks, mid="m"):
    return {"type": "assistant", "message": {"id": mid, "content": list(blocks)}}


def tool_use(tid, name, **inp):
    return {"type": "tool_use", "id": tid, "name": name, "input": inp}


def tool_result(tid, text, is_error=False):
    return {"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": tid, "content": text, "is_error": is_error}]}}


def shim(iid, argv, start, end=None, exit_code=None, codes=()):
    sub = next((a for a in argv[1:] if not a.startswith("-")), None)
    events = [{"event": "start", "id": iid, "argv": argv, "cwd": "/home/u/work", "subcommand": sub,
               "mono": T0 + start, "wall": 1.0, "pid": 1}]
    if end is not None:
        events.append({"event": "end", "id": iid, "exit": exit_code, "mono": T0 + end, "wall": 2.0,
                       "duration_s": end - start, "codes": list(codes)})
    return events


def synthetic_session():
    events = [
        {"type": "system", "subtype": "init", "skills": ["zorn"], "model": "claude-haiku-5-5"},
        assistant(tool_use("t1", "Skill", skill="zorn"), mid="a1"),
        tool_result("t1", "skill loaded"),
        assistant(tool_use("t2", "Read", file_path="/home/u/.claude/skills/zorn/SKILL.md"), mid="a2"),
        tool_result("t2", "..."),
        assistant(tool_use("t3", "Bash", command="grep -n SDL_CreateGPUDevice /usr/include/SDL3/SDL_gpu.h"),
                  mid="a3"),
        tool_result("t3", "..."),
        assistant(tool_use("t4", "Write", file_path="/home/u/work/main.zorn", content="x"), mid="a4"),
        tool_result("t4", "ok"),
        assistant(tool_use("t5", "Bash", command="zorn check main.zorn"), mid="a5"),
        # The same assistant message streamed twice must not double-count its tool call.
        assistant(tool_use("t5", "Bash", command="zorn check main.zorn"), mid="a5"),
        tool_result("t5", "error[E_PARSE]: expected ;", is_error=True),
        assistant(tool_use("t6", "Bash", command="zorn explain E_PARSE && zorn check main.zorn"), mid="a6"),
        tool_result("t6", "ok"),
        assistant(tool_use("t7", "Glob", pattern="**/*.h", path="/usr/include/SDL3"), mid="a7"),
        tool_result("t7", "..."),
        {"type": "result", "subtype": "success", "is_error": False, "num_turns": 7, "duration_ms": 5000,
         "result": "Done. " + "x" * 3000, "permission_denials": [{"tool_name": "WebFetch"}]},
    ]
    times = [float(i) for i in range(len(events))]
    shim_events = (shim("a", ["zorn", "check", "main.zorn"], 10, 11, 1, ["E_PARSE"])
                   + shim("b", ["zorn", "explain", "E_PARSE"], 12, 12.5, 0)
                   + shim("c", ["zorn", "--json", "check", "main.zorn"], 13, 14.25, 0)
                   + shim("d", ["zorn", "run", "main.zorn", "--allow-native"], 15))
    return events, times, shim_events


class AnalyzeTest(unittest.TestCase):
    def test_session_fields(self):
        events, times, shim_events = synthetic_session()
        with tempfile.TemporaryDirectory() as work:
            with open(os.path.join(work, "main.zorn"), "w") as fh:
                fh.write("println(\"hi\");\n")
            os.mkdir(os.path.join(work, "main.zornbundle"))
            with open(os.path.join(work, "main.zornbundle", "cell.c"), "w") as fh:
                fh.write("/* generated */\n")
            got = analyze.analyze_session(events, times, shim_events, T0, work)
        self.assertEqual(got["tool_calls"], 7)
        self.assertEqual(got["tool_call_counts"], {"Bash": 3, "Glob": 1, "Read": 1, "Skill": 1, "Write": 1})
        self.assertEqual(got["shell_commands"][1], "zorn check main.zorn")
        self.assertEqual(got["files_read"], ["/home/u/.claude/skills/zorn/SKILL.md"])
        self.assertEqual(got["files_written"], ["/home/u/work/main.zorn"])
        self.assertEqual(got["time_to_first_successful_check_s"], 14.25)
        self.assertEqual(got["first_successful_check_argv"], ["zorn", "--json", "check", "main.zorn"])
        corrections = got["syntax_corrections"]
        self.assertEqual(corrections["count"], 1)
        self.assertEqual(corrections["failures"][0]["first_code"], "E_PARSE")
        self.assertTrue(corrections["before_first_successful_check"])
        docs = got["docs_consulted"]
        self.assertEqual(docs["zorn_doc_commands"], [["zorn", "explain", "E_PARSE"]])
        self.assertEqual(docs["skill_tool"], ["zorn"])
        self.assertEqual(docs["skill_reads"][0]["path"], "/home/u/.claude/skills/zorn/SKILL.md")
        self.assertIn({"via": "Bash", "path": "/usr/include/SDL3/SDL_gpu.h"}, docs["sdl_headers"])
        self.assertIn({"via": "Glob", "path": "/usr/include/SDL3"}, docs["sdl_headers"])
        # Generated C inside a bundle is not hand-written.
        self.assertEqual([f["path"] for f in got["authored_files"]], ["main.zorn"])
        self.assertEqual(got["authored_files"][0]["kind"], "zorn")
        self.assertFalse(got["hand_written_c"])
        self.assertEqual(got["permission_denials"], ["WebFetch"])
        self.assertTrue(got["final"]["text"].endswith("...[truncated]"))
        self.assertLessEqual(len(got["final"]["text"]), analyze.FINAL_TEXT_LIMIT + 20)
        unfinished = got["zorn_invocations"][-1]
        self.assertFalse(unfinished["finished"])
        self.assertIsNone(unfinished["exit"])

    def test_hand_written_c(self):
        events, times, shim_events = synthetic_session()
        events.insert(-1, assistant(tool_use("t9", "Write", file_path="/home/u/work/shim.c", content="int x;"),
                                    mid="a9"))
        times = [float(i) for i in range(len(events))]
        with tempfile.TemporaryDirectory() as work:
            with open(os.path.join(work, "helper.h"), "w") as fh:
                fh.write("int x;\n")
            got = analyze.analyze_session(events, times, shim_events, T0, work)
        self.assertTrue(got["hand_written_c"])
        self.assertEqual(got["hand_written_c_files"], ["/home/u/work/shim.c", "helper.h"])

    def test_no_successful_check(self):
        shim_events = (shim("a", ["zorn", "check", "x.zorn"], 1, 2, 1, ["E_PARSE"])
                       + shim("b", ["zorn", "build", "x.zorn"], 3, 4, 1, ["E_TYPE_MISMATCH", "E_PARSE"])
                       + shim("c", ["zorn", "check", "--help"], 5, 6, 2))
        got = analyze.analyze_session([], [], shim_events, T0, None)
        self.assertIsNone(got["time_to_first_successful_check_s"])
        self.assertEqual(got["syntax_corrections"]["count"], 2)
        self.assertFalse(got["syntax_corrections"]["before_first_successful_check"])
        self.assertEqual(got["syntax_corrections"]["failures"][1]["first_code"], "E_TYPE_MISMATCH")

    def test_bypass_and_header_detection(self):
        commands = ["~/.local/bin/zorn check x.zorn",
                    "cd w && /home/u/.local/bin/zorn run y --allow-native",
                    "cat ~/.local/bin/zorn-host.profile",
                    "ls ~/.local/bin/zorn",
                    "cat > b.zorn <<'EOF'\nheader(\"SDL3/SDL.h\");\nEOF\nzorn check b.zorn",
                    "sed -n 1,40p /usr/include/SDL3/SDL_gpu.h | head"]
        events = [assistant(*[tool_use("b%d" % i, "Bash", command=c) for i, c in enumerate(commands)])]
        got = analyze.analyze_session(events, None, [], T0, None)
        self.assertEqual(got["shim_bypass_suspected"], commands[:2])
        self.assertEqual(got["docs_consulted"]["sdl_headers"],
                         [{"via": "Bash", "path": "/usr/include/SDL3/SDL_gpu.h"}])

    def test_frame_summary_and_verdict(self):
        lines = ["7 loaded zorn-host", "7 SDL_CreateGPUDevice ok", "7 SDL_ClaimWindowForGPUDevice true",
                 "7 SDL_WaitAndAcquireGPUSwapchainTexture null-texture", "7 SDL_SubmitGPUCommandBuffer true",
                 "7 SDL_WaitAndAcquireGPUSwapchainTexture texture", "7 SDL_SubmitGPUCommandBuffer true",
                 "7 SDL_SubmitGPUCommandBuffer true", "garbage"]
        summary = analyze.frame_summary(lines)
        self.assertEqual(summary["frames"], 1)
        self.assertEqual(summary["processes_with_probe"], ["zorn-host"])
        self.assertTrue(summary["device_created"])
        ref_ok = {"frames": 30}
        self.assertIs(analyze.frame_verdict(ref_ok, summary, "x")[0], True)
        self.assertIsNone(analyze.frame_verdict({"frames": 0}, {"frames": 0}, "x")[0])
        no_frame = analyze.frame_summary(["7 loaded zorn-host", "7 SDL_CreateGPUDevice NULL"])
        self.assertIs(analyze.frame_verdict(ref_ok, no_frame, "x")[0], False)
        self.assertEqual(analyze.frame_verdict(ref_ok, None, "no .zorn file"), (False, "no .zorn file"))
        failed = dict(analyze.frame_summary([]), exit=1, timed_out=False, error_code="E_PARSE")
        self.assertIs(analyze.frame_verdict(ref_ok, failed, "x")[0], False)
        silent = dict(analyze.frame_summary([]), exit=None, timed_out=True, error_code=None)
        self.assertIsNone(analyze.frame_verdict(ref_ok, silent, "x")[0])


class ShimTest(unittest.TestCase):
    def test_shim_logs_and_preserves_status(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = os.path.join(tmp, "zorn-real")
            with open(fake, "w") as fh:
                fh.write("#!/bin/sh\necho 'error[E_PARSE]: bad' >&2\necho out\nexit 3\n")
            os.chmod(fake, 0o755)
            fifo = os.path.join(tmp, "calls.fifo")
            os.mkfifo(fifo)
            with open(os.path.join(HERE, "zorn_shim.py")) as fh:
                text = fh.read().replace("@REAL_ZORN@", fake).replace("@LOG_FIFO@", fifo)
            shim_path = os.path.join(tmp, "zorn")
            with open(shim_path, "w") as fh:
                fh.write(text)
            os.chmod(shim_path, 0o755)
            reader = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
            proc = subprocess.run([shim_path, "--json", "check", "a b.zorn"], capture_output=True, text=True)
            data = os.read(reader, 65536).decode()
            os.close(reader)
        self.assertEqual(proc.returncode, 3)
        self.assertEqual(proc.stdout, "out\n")
        self.assertIn("E_PARSE", proc.stderr)
        events = analyze.load_jsonl(data.splitlines())
        self.assertEqual([e["event"] for e in events], ["start", "end"])
        self.assertEqual(events[0]["argv"], ["zorn", "--json", "check", "a b.zorn"])
        self.assertEqual(events[0]["subcommand"], "check")
        self.assertEqual(events[1]["exit"], 3)
        self.assertEqual(events[1]["codes"], ["E_PARSE"])


class PreflightTest(unittest.TestCase):
    def test_checks_detect_leaks(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertFalse(sandbox_preflight.check_hidden(tmp)["ok"])
            self.assertTrue(sandbox_preflight.check_hidden(os.path.join(tmp, "absent"))["ok"])
            self.assertTrue(sandbox_preflight.check_visible(tmp, "dir")["ok"])
            open(os.path.join(tmp, "extra"), "w").close()
            self.assertFalse(sandbox_preflight.check_only(tmp, set())["ok"])
            self.assertTrue(sandbox_preflight.check_only(tmp, {"extra"})["ok"])
            os.mkdir(os.path.join(tmp, "zorn-copy"))
            self.assertEqual(sandbox_preflight.scan([tmp], "zorn", 2), [os.path.join(tmp, "zorn-copy")])


if __name__ == "__main__":
    unittest.main()
