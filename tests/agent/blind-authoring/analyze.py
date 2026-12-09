"""Turns one blind-authoring session into the measured fields of its record.

Pure functions over the Claude Code stream-json transcript, the `zorn` shim log, the work
directory and the frame probe log, so tests/agent/blind-authoring/test_analyze.py can check them
on synthetic input. blind_authoring.py adds the run facts (revision, isolation, timing) around
the result of `analyze_session`.
"""
import hashlib
import json
import os
import re

FINAL_TEXT_LIMIT = 2000
C_EXTENSIONS = {".c", ".h", ".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx"}
KIND_BY_EXTENSION = {".zorn": "zorn", ".zornproj": "zorn-project", ".zornpatch": "zorn-patch",
                     ".json": "json", ".md": "markdown", ".sh": "shell", ".py": "python",
                     ".glsl": "shader", ".vert": "shader", ".frag": "shader", ".hlsl": "shader",
                     ".spv": "shader-binary", ".msl": "shader", ".metal": "shader"}
for _ext in C_EXTENSIONS:
    KIND_BY_EXTENSION[_ext] = "c"
DOC_SUBCOMMANDS = {"doc", "help", "explain"}
BUILD_SUBCOMMANDS = {"check", "build", "run"}
# SDL header paths a command or tool looked at (an `#include` or `header("SDL3/SDL.h")` written
# into a source file is not a read, so only absolute include paths count).
SDL_HEADER_RE = re.compile(r"/usr/include/SDL3[^\s'\"|;&)]*")
# The installed zorn or zorn-host run directly (at a command position), bypassing the logging shim.
DIRECT_ZORN_RE = re.compile(r"(?:^|[;&|(`]\s*|\bexec\s+|\btimeout\s+\S+\s+)(?:\w+=\S*\s+)*"
                            r"\S*/(?:\.local/bin/zorn|bin/zorn-host)(?=\s|$|[;&|)])", re.M)


def load_jsonl(lines):
    """Parses JSON lines, skipping blanks and lines that are not JSON objects."""
    out = []
    for line in lines:
        line = line.strip()
        if not line:
            continue
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if isinstance(value, dict):
            out.append(value)
    return out


def _content_blocks(event):
    message = event.get("message")
    if not isinstance(message, dict):
        return []
    content = message.get("content")
    return content if isinstance(content, list) else []


def _result_text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text", "") for b in content if isinstance(b, dict))
    return ""


def parse_transcript(events, times=None):
    """Extracts tool calls, their results and the final result event.

    events: stream-json objects in order; times: receive offsets in seconds (same length) or None.
    """
    calls, results, seen = [], {}, set()
    final = None
    for index, event in enumerate(events):
        t = times[index] if times is not None and index < len(times) else None
        etype = event.get("type")
        if etype == "assistant":
            for block in _content_blocks(event):
                if isinstance(block, dict) and block.get("type") == "tool_use":
                    tid = block.get("id")
                    if tid in seen:
                        continue
                    seen.add(tid)
                    calls.append({"id": tid, "name": block.get("name"),
                                  "input": block.get("input") or {}, "t_s": t})
        elif etype == "user":
            for block in _content_blocks(event):
                if isinstance(block, dict) and block.get("type") == "tool_result":
                    results[block.get("tool_use_id")] = {
                        "is_error": bool(block.get("is_error")),
                        "text": _result_text(block.get("content")), "t_s": t}
        elif etype == "result":
            final = event
    return calls, results, final


def pair_shim_events(shim_events, session_start_mono):
    """Joins start/end shim events into invocations with times relative to the session start."""
    starts, ends = {}, {}
    order = []
    for event in shim_events:
        iid = event.get("id")
        if not isinstance(iid, str):
            continue
        if event.get("event") == "start" and iid not in starts:
            starts[iid] = event
            order.append(iid)
        elif event.get("event") == "end":
            ends[iid] = event
    out = []
    for iid in order:
        start, end = starts[iid], ends.get(iid)
        rel = (lambda mono: None if mono is None or session_start_mono is None
               else round(mono - session_start_mono, 3))
        out.append({
            "argv": start.get("argv"), "cwd": start.get("cwd"), "subcommand": start.get("subcommand"),
            "t_start_s": rel(start.get("mono")), "wall_start": start.get("wall"),
            "t_end_s": rel(end.get("mono")) if end else None,
            "exit": end.get("exit") if end else None,
            "duration_s": round(end["duration_s"], 3) if end and "duration_s" in end else None,
            "codes": end.get("codes", []) if end else [],
            "finished": end is not None,
        })
    return out


def _is_help(inv):
    argv = inv.get("argv") or []
    return inv.get("subcommand") in DOC_SUBCOMMANDS or "--help" in argv or "-h" in argv


def first_successful_check(invocations):
    for inv in invocations:
        if inv.get("subcommand") == "check" and inv.get("exit") == 0:
            return inv
    return None


def syntax_corrections(invocations):
    """Failed check/build/run invocations before the first successful check (all, if none)."""
    first = first_successful_check(invocations)
    failures = []
    for inv in invocations:
        if first is not None and inv is first:
            break
        if inv.get("subcommand") in BUILD_SUBCOMMANDS and inv.get("finished") and inv.get("exit") != 0:
            if _is_help(inv):
                continue
            failures.append({"argv": inv.get("argv"), "exit": inv.get("exit"),
                             "first_code": (inv.get("codes") or [None])[0],
                             "codes": inv.get("codes"), "t_start_s": inv.get("t_start_s")})
    return {"count": len(failures), "failures": failures,
            "before_first_successful_check": first is not None}


def _kind(path):
    return KIND_BY_EXTENSION.get(os.path.splitext(path)[1].lower(), "other")


def authored_files(workdir):
    """Regular files in the work directory, skipping build output (*.zornbundle) and dot-dirs."""
    files = []
    for dirpath, dirnames, filenames in os.walk(workdir):
        dirnames[:] = sorted(d for d in dirnames
                             if not d.startswith(".") and not d.endswith(".zornbundle"))
        for name in sorted(filenames):
            path = os.path.join(dirpath, name)
            if not os.path.isfile(path) or os.path.islink(path):
                continue
            digest = hashlib.sha256()
            with open(path, "rb") as fh:
                for chunk in iter(lambda: fh.read(1 << 16), b""):
                    digest.update(chunk)
            rel = os.path.relpath(path, workdir)
            files.append({"path": rel, "size": os.path.getsize(path),
                          "sha256": digest.hexdigest(), "kind": _kind(rel)})
    return files


def frame_summary(probe_lines):
    """Counts real GPU frames in frame_probe.so output: a non-NULL swapchain texture followed by a
    successful submit in the same process."""
    calls, loaded = {}, {}
    pending, frames = {}, {}
    for line in probe_lines:
        parts = line.split()
        if len(parts) < 3:
            continue
        pid, fn, result = parts[0], parts[1], " ".join(parts[2:])
        if fn == "loaded":
            loaded[pid] = result
            continue
        key = "%s %s" % (fn, result)
        calls[key] = calls.get(key, 0) + 1
        if fn in ("SDL_AcquireGPUSwapchainTexture", "SDL_WaitAndAcquireGPUSwapchainTexture") \
                and result == "texture":
            pending[pid] = True
        elif fn in ("SDL_SubmitGPUCommandBuffer", "SDL_SubmitGPUCommandBufferAndAcquireFence") \
                and result == "true" and pending.get(pid):
            frames[pid] = frames.get(pid, 0) + 1
            pending[pid] = False
    return {"frames": sum(frames.values()), "calls": calls,
            "processes_with_probe": sorted(set(loaded.values())),
            "device_created": any(k.startswith("SDL_CreateGPUDevice") and k.endswith(" ok")
                                  for k in calls)}


def _unique(items):
    seen, out = set(), []
    for item in items:
        key = json.dumps(item, sort_keys=True)
        if key not in seen:
            seen.add(key)
            out.append(item)
    return out


def frame_verdict(reference_c, authored, selection):
    """(observed, reason) for the record: True only for a frame the probe saw; None when this
    display or the probe cannot tell; False when the program demonstrably presented none."""
    if authored is not None and authored.get("frames", 0) > 0:
        return True, ("%d frame(s): swapchain texture acquired and command buffer submitted"
                      % authored["frames"])
    if not reference_c or reference_c.get("frames", 0) == 0:
        return None, ("the C reference program presented no frame on this display, so it cannot show "
                      "SDL3 GPU frames here")
    if authored is None:
        return False, selection
    if authored.get("processes_with_probe"):
        return False, ("the program loaded SDL3 (%s) but presented no frame: %s"
                       % (", ".join(authored["processes_with_probe"]),
                          ", ".join(sorted(authored.get("calls") or {})) or "no SDL3 GPU call"))
    if authored.get("error_code") or (not authored.get("timed_out") and authored.get("exit") not in (0, None)):
        return False, ("the program did not run: zorn run exited %s (%s)"
                       % (authored.get("exit"), authored.get("error_code") or "no error code"))
    return None, ("no process loaded libSDL3.so.0 through the library search path, so the probe was not "
                  "reached (the program does not use SDL3, or loads it by absolute path)")


def analyze_session(events, times, shim_events, session_start_mono, workdir=None):
    calls, results, final = parse_transcript(events, times)
    invocations = pair_shim_events(shim_events, session_start_mono)
    counts = {}
    shell, reads, writes, searches, skills = [], [], [], [], []
    skill_reads, sdl_headers, bypass = [], [], []
    for call in calls:
        name, inp = call["name"], call["input"]
        counts[name] = counts.get(name, 0) + 1
        if name == "Bash":
            cmd = inp.get("command", "")
            shell.append(cmd)
            if "SKILL.md" in cmd:
                skill_reads.append({"via": "Bash", "command": cmd})
            for match in SDL_HEADER_RE.findall(cmd):
                sdl_headers.append({"via": "Bash", "path": match.rstrip("/")})
            if DIRECT_ZORN_RE.search(cmd):
                bypass.append(cmd)
        elif name == "Read":
            path = inp.get("file_path", "")
            reads.append(path)
            if path.endswith("SKILL.md") or "/share/zorn/" in path:
                skill_reads.append({"via": "Read", "path": path})
            if SDL_HEADER_RE.search(path):
                sdl_headers.append({"via": "Read", "path": path})
        elif name in ("Write", "Edit", "MultiEdit", "NotebookEdit"):
            writes.append(inp.get("file_path") or inp.get("notebook_path") or "")
        elif name in ("Glob", "Grep"):
            searches.append({"tool": name, **{k: v for k, v in inp.items() if isinstance(v, (str, int, bool))}})
            if SDL_HEADER_RE.search(str(inp.get("path", ""))):
                sdl_headers.append({"via": name, "path": inp.get("path")})
        elif name == "Skill":
            skills.append(inp.get("skill") or inp.get("command") or json.dumps(inp, sort_keys=True))
    first = first_successful_check(invocations)
    files = authored_files(workdir) if workdir and os.path.isdir(workdir) else []
    c_written = [w for w in writes if os.path.splitext(w)[1].lower() in C_EXTENSIONS]
    c_present = [f["path"] for f in files if f["kind"] == "c"]
    final_text = final.get("result") if isinstance(final, dict) else None
    if isinstance(final_text, str) and len(final_text) > FINAL_TEXT_LIMIT:
        final_text = final_text[:FINAL_TEXT_LIMIT] + "...[truncated]"
    denials = final.get("permission_denials") if isinstance(final, dict) else None
    return {
        "tool_calls": len(calls),
        "tool_call_counts": dict(sorted(counts.items())),
        "shell_commands": shell,
        "files_read": reads,
        "files_written": writes,
        "searches": searches,
        "docs_consulted": {
            "zorn_doc_commands": [inv["argv"] for inv in invocations if _is_help(inv)],
            "skill_tool": skills,
            "skill_reads": skill_reads,
            "sdl_headers": _unique(sdl_headers),
        },
        "zorn_invocations": invocations,
        "time_to_first_successful_check_s": first["t_end_s"] if first else None,
        "first_successful_check_argv": first["argv"] if first else None,
        "syntax_corrections": syntax_corrections(invocations),
        "authored_files": files,
        "hand_written_c": bool(c_written or c_present),
        "hand_written_c_files": sorted(set(c_written) | set(c_present)),
        "shim_bypass_suspected": bypass,
        "permission_denials": [d.get("tool_name") for d in denials if isinstance(d, dict)]
        if isinstance(denials, list) else [],
        "final": {
            "subtype": final.get("subtype") if isinstance(final, dict) else None,
            "is_error": final.get("is_error") if isinstance(final, dict) else None,
            "num_turns": final.get("num_turns") if isinstance(final, dict) else None,
            "duration_ms": final.get("duration_ms") if isinstance(final, dict) else None,
            "total_cost_usd": final.get("total_cost_usd") if isinstance(final, dict) else None,
            "usage": final.get("usage") if isinstance(final, dict) else None,
            "text": final_text,
        },
    }
