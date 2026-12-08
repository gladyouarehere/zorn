#!/usr/bin/env python3
"""Exercise the standalone CLI on one paused corpus host, with independent replay checks."""

import json
import os
import re
import threading
import time
from pathlib import Path

import corpus
import phase_trace


CLASSES = ("state", "code_local", "code_fanout", "schema", "stale_base", "resource_pressure")


def pacing_counts(scheduled, completed, cadence, threshold, cursor, expected_cursor):
    missed = max(0, 1 + (completed - scheduled - threshold - 1) // cadence)
    return missed, max(0, missed - 1) + (cursor != expected_cursor)


def _monitored(command, trial, target, operation, settings, timeout):
    monitor_started = time.monotonic_ns()
    stop, ready = threading.Event(), threading.Event()
    evidence = {"kind": "logical_game_frames", "samples": [], "error": None}
    cadence = settings["logical_frame_cadence_ns"]
    threshold = settings["logical_frame_stall_ns"]

    def queue_waits(room):
        retried_after_stop = False
        while True:
            try:
                corpus.queue(command, target, room, False, ("wait",) * corpus.QUEUE_LENGTH)
                return
            except corpus.ToolFailure as error:
                # A stale unit is rejected before the queue executes.
                if error.evidence.get("code") != "E_UNIT_STALE_BASE" or retried_after_stop:
                    raise
                retried_after_stop = stop.is_set()

    def watch():
        try:
            scene = corpus.snapshot(command, target)
            room = scene["room"]
            queue_waits(room)
            cursor = 0
            scheduled = time.monotonic_ns()
            ready.set()
            while not stop.is_set():
                if cursor == corpus.QUEUE_LENGTH:
                    queue_waits(room)
                    cursor = 0
                corpus.tick(command, target, 1)
                actual = command("state", target, "--path", "cursor")["value"]
                frame = corpus.snapshot(command, target)
                completed = time.monotonic_ns()
                missed, dropped = pacing_counts(scheduled, completed, cadence, threshold, actual, cursor + 1)
                evidence["samples"].append({"scheduled_ns": scheduled, "completed_ns": completed,
                                            "cursor": actual, "expected_cursor": cursor + 1,
                                            "missed_frames": missed, "dropped_inputs": dropped,
                                            "frame_sha256": corpus.digest(frame["frame"])})
                cursor += 1
                scheduled += cadence * max(1, missed)
                stop.wait(max(0, scheduled - time.monotonic_ns()) / 1_000_000_000)
        except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
            evidence["error"] = error.evidence if isinstance(error, corpus.ToolFailure) else {"message": str(error)}
            ready.set()

    thread = threading.Thread(target=watch)
    thread.start()
    try:
        if not ready.wait(timeout * 3):
            evidence["error"] = {"message": "logical monitor setup exceeded its deadline"}
        submit_started = time.monotonic_ns()
        try:
            return operation()
        finally:
            trial["submission_ns"] = time.monotonic_ns() - submit_started
    finally:
        stop.set()
        thread.join()
        trial["submission_with_monitor_ns"] = time.monotonic_ns() - monitor_started
        samples = evidence["samples"]
        if samples and evidence["error"] is None:
            trial["missed_frames"] = sum(s["missed_frames"] for s in samples)
            trial["dropped_inputs"] = sum(s["dropped_inputs"] for s in samples)
        elif evidence["error"] is None:
            evidence["error"] = {"message": "mutation ended before a logical-frame sample completed"}
        trial["logical_monitor"] = evidence


def run_local(project, scratch, manifest, replays, *, timeout):
    project, scratch = Path(project), Path(scratch)
    plan = {"workload_sha256": manifest["workload_sha256"],
            "requests": ["Set the current scene stamina to 11",
                         f"Change the upper crystal in observed room {replays[0].public()['room']} to +",
                         "Change all crystal glyphs to +", "Add a state layout field",
                         "Reject a patch against the previous generation", "Refuse under resource pressure"],
            "replays": [r.public() for r in replays],
            "replays_sha256": corpus.digest([r.public() for r in replays]),
            "settings": {"timeout_seconds_per_operation": timeout, "input_quota_bytes": 1,
                         "logical_frame_cadence_ns": 100_000_000, "logical_frame_stall_ns": 250_000_000,
                         "logical_input": "wait", "host_mode": "paused with scheduled explicit ticks",
                         "state_stamina": 11, "crystal_glyph": 43, "migration_field": "bench_marker",
                         "migration_value": 1, "probation_ticks": 0, "router_depth_limit": 4,
                         "stale_control": "resubmit the exact previous patch",
                         "pressure_control": "apply current project with per-command input-byte quota",
                         "phase_trace": "operator-only stderr, CLOCK_MONOTONIC"}}
    report = {"mode": "local", "status": "failed",
              "stages": {name: {"status": "not_run", "duration_ns": None} for name in
                         ("check", "build", "baseline", "navigation_cold", "navigation_warm",
                          "navigation_stale", "navigation_post_edit")}, "trials": [],
              "plan": plan, "plan_sha256": corpus.digest(plan), "frozen_ns": time.monotonic_ns(),
              "limits": {"phase_breakdown": "Only reached production phases are recorded; publication requires a successful receipt",
                         "bytes": "Navigation transfer is reported by the CLI; editor bytes are the actual compact UTF-8 JSON handed to the in-process editor. Other operation transfer bytes are unavailable",
                         "logical_monitor": "Scheduled wait inputs and state-frame reads measure logical game ticks, not physical presentation",
                         "affected_definitions": "Authored declarations are reported; verifier recheck counts are unavailable"},
              "metrics": {"peak_rss_bytes": None, "missed_frames": None, "dropped_inputs": None}}
    trials = {name: {"class": name, "status": "unsupported", "duration_ns": None, "correct": None,
                     "attempted": False, "reason": "not reached", "navigation": None, "phases": None,
                     "patch_bytes": None, "affected_definitions": None,
                     "missed_frames": None, "dropped_inputs": None} for name in CLASSES}
    report["trials"] = [trials[name] for name in CLASSES]
    cli, host = corpus.toolchain()
    runtime = scratch / "rt"
    index = scratch / "navigation"
    runtime.mkdir(mode=0o700)
    env = dict(os.environ, ZORN_HOST=host, ZORN_RUNTIME_DIR=str(runtime), TMPDIR=str(scratch),
               XDG_CACHE_HOME=str(scratch / "cache"), ZORN_PHASE_TRACE="1")
    active = None

    def begin(trial):
        trial.pop("reason", None)
        trial["navigation"] = {"calls": [], "sent_bytes": 0, "received_bytes": 0,
                               "index_bytes_read": 0, "source_bytes_read": 0,
                               "editor_json_bytes": 0, "complete": True}
        return trial

    def command(*args):
        if args[0] == "stop" and "host" in report:
            host_info = report["host"]
            try:
                status = Path(f"/proc/{host_info['pid']}/status").read_text()
                stat = Path(f"/proc/{host_info['pid']}/stat").read_text()
                match = re.search(r"^VmHWM:\s+(\d+)\s+kB$", status, re.M)
                host_info["peak_rss_bytes"] = int(match.group(1)) * 1024 if match else None
                host_info["peak_rss_reason"] = None if match else "VmHWM not reported in proc status"
                host_info["end_start_ticks"] = stat[stat.rfind(")") + 2:].split()[19]
                host_info["same_incarnation"] = host_info["start_ticks"] == host_info["end_start_ticks"]
            except OSError as error:
                host_info.update(peak_rss_bytes=None, peak_rss_reason=str(error), same_incarnation=None)
        started = time.monotonic_ns()
        events = [] if args[0] == "patch" else None
        facts = {}
        log_path = report.get("host", {}).get("log")
        try:
            log_offset = Path(log_path).stat().st_size if events is not None and log_path else None
        except OSError:
            log_offset = None
        try:
            result = corpus.cli_command(cli, args, env=env, timeout=timeout, phase_events=events)
            facts = result
        except corpus.ToolFailure as error:
            facts = error.evidence.get("details", {})
            if active is not None and args[0] == "query":
                nav = active["navigation"]
                nav["calls"].append({"duration_ns": time.monotonic_ns() - started, "error": error.evidence})
                nav["complete"] = False
                for key in ("sent_bytes", "received_bytes", "index_bytes_read", "source_bytes_read", "editor_json_bytes"):
                    nav[key] = None
            raise
        finally:
            if events is not None and active is not None:
                end = time.monotonic_ns()
                if log_offset is not None:
                    try:
                        events.extend(phase_trace.read_from(log_path, log_offset))
                    except OSError:
                        pass
                active["phases"] = phase_trace.summarize(
                    events, started, end, base=facts.get("base_ir_hash"), candidate=facts.get("ir_hash"),
                    committed="new_gen" in facts)
        if active is not None and args[0] == "query":
            payload = json.dumps(result, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
            nav = active["navigation"]
            transfer = result["transfer"]
            delivered = len(payload)
            nav["calls"].append({"duration_ns": time.monotonic_ns() - started,
                                 "transfer": transfer, "editor_json_bytes": delivered})
            if nav["complete"]:
                for key in ("sent_bytes", "received_bytes", "index_bytes_read", "source_bytes_read"):
                    nav[key] += transfer[key]
                nav["editor_json_bytes"] += delivered
            result = json.loads(payload)
        if args[0] == "run":
            pid = result["pid"]
            stat = Path(f"/proc/{pid}/stat").read_text()
            report["host"] = {"pid": pid, "start_ticks": stat[stat.rfind(")") + 2:].split()[19],
                              "log": result.get("log")}
        return result

    def timed(stage, *args):
        start = time.monotonic_ns()
        try:
            result = command(*args)
        except corpus.ToolFailure as error:
            report["stages"][stage] = {"status": "limited" if error.limited else "failed",
                                       "duration_ns": time.monotonic_ns() - start, "error": error.evidence}
            raise
        report["stages"][stage] = {"status": "ok", "duration_ns": time.monotonic_ns() - start}
        return result

    def failed(trial, error, start):
        trial.update(status="limited" if isinstance(error, corpus.ToolFailure) and error.limited else "failed",
                     correct=False, attempted=True, operation_ns=time.monotonic_ns() - start,
                     error=error.evidence if isinstance(error, corpus.ToolFailure) else {"message": str(error)})

    def monitored(trial, target, operation):
        return _monitored(command, trial, target, operation, plan["settings"], timeout)

    def snippet(target, kind, name):
        response = command("query", target, "snippet", kind, name, "--index-dir", index)["response"]
        if response["status"] != "ok" or response["next_offset"] is not None:
            raise ValueError(f"navigation could not uniquely retrieve {kind} {name}")
        return response["text"]

    def unique(pattern, text, label):
        matches = re.findall(pattern, text, re.S)
        if len(matches) != 1:
            raise ValueError(f"navigation could not uniquely bind {label}")
        return matches[0]

    def scene_path(target):
        live = command("inspect", target, "--brief")
        root = live["state_type"]
        root_text = snippet(target, "type", root)
        candidates = re.findall(r"\b(\w+)\s*:\s*([\w:]+)\s*,", root_text)
        found = []
        for field, typ in candidates:
            if typ in ("bool", "usize", "u8", "u64", "i64"):
                continue
            text = snippet(target, "type", typ)
            if re.search(r"\bstamina\s*:\s*u8\b", text):
                found.append(field)
        if len(found) != 1:
            raise ValueError("state navigation did not uniquely find stamina")
        return found[0], live, root_text

    def local_rule(target, room):
        step = snippet(target, "function", "game.step")
        name = unique(r"\b([\w:]+::visit)\s*\(inout\s+\w+\.\w+,\s*action\)", step, "step route")
        path = [name]
        for _ in range(4):
            text = snippet(target, "function", name)
            choices = re.findall(r"if\s+\w+\.room\s*<\s*(\d+)usize\s*\{\s*([\w:]+)\s*\(", text)
            if not choices:
                break
            candidates = [callee for limit, callee in choices if room < int(limit)]
            if not candidates:
                raise ValueError("room is outside the discovered router")
            name = candidates[0]
            if "::" not in name:
                name = path[-1].split("::")[0] + "::" + name
            path.append(name)
        else:
            raise ValueError("router traversal exceeded the frozen depth bound")
        rule = unique(r"if\s*!\w+\.upper\s*\{\s*([\w:]+)\s*\(inout\s+\w+,\s*in\s+upper_at\)", text, "upper paint rule")
        if "::" not in rule:
            rule = name.split("::")[0] + "::" + rule
        path.append(rule)
        return rule, path

    try:
        checked = timed("check", "check", project / manifest["project"])
        if checked.get("kind") != "program" or checked.get("errors") != 0:
            raise ValueError("compiler did not check a complete program")
        report["checked_source_lines"] = manifest["source_lines"]
        bundle = scratch / "game.zornbundle"
        built = timed("build", "build", project / manifest["project"], "-o", bundle)
        native_manifest = json.loads((bundle / "manifest.json").read_bytes())
        if built["ir_hash"] != checked["ir_hash"] or native_manifest["ir_hash"] != checked["ir_hash"]:
            raise ValueError("check, build and bundle disagree on program identity")
        report["compiled_declarations"] = {"functions": len(native_manifest["functions"]),
                                           "types": len(native_manifest["types"])}
        report["state_size_bytes"] = native_manifest["state_size"]
        if report["compiled_declarations"]["functions"] != manifest["generated_declarations"]["fn"]:
            report["stages"]["build"]["status"] = "failed"
            raise ValueError("bundle function count does not match the generated corpus")
        report["bundle_bytes"] = sum(p.stat().st_size for p in bundle.rglob("*") if p.is_file())
        with corpus.cell(command, bundle, runtime) as target:
            baseline = corpus.observe(command, target, replays)
            report["stages"]["baseline"] = {"status": "ok", "observations": baseline}
            cold = timed("navigation_cold", "query", target, "symbols", "crystal", "--index-dir", index)
            warm = timed("navigation_warm", "query", target, "symbols", "crystal", "--index-dir", index)
            for name, result in (("navigation_cold", cold), ("navigation_warm", warm)):
                report["stages"][name].update(index=result["index"], transfer=result["transfer"],
                                              response=result["response"])
            if cold["index"]["outcome"] != "built" or warm["index"]["outcome"] != "loaded":
                raise ValueError("cold/warm navigation did not build/load the expected index")
            base = cold["response"]["base"]
            active = state = begin(trials["state"])
            start = time.monotonic_ns()
            state["attempted"] = True
            try:
                field, _, _ = scene_path(target)
                before = corpus.snapshot(command, target)
                desired = 11
                if before["stamina"] == desired:
                    raise ValueError("state request has no observable effect on this baseline")
                receipt = monitored(state, target, lambda: command("exec", target, f"state.{field}.stamina = {desired}u8;"))
                after = corpus.snapshot(command, target)
                expected = dict(before, stamina=desired)
                if after != expected:
                    raise ValueError("state transaction did not preserve the rest of the scene")
                state.update(status="ok", correct=True, duration_ns=time.monotonic_ns() - start,
                             before=before, after=after, receipt=receipt)
                command("exec", target, f"state.{field}.stamina = {before['stamina']}u8;")
                if corpus.snapshot(command, target) != before:
                    raise ValueError("state restoration changed the scene")
            except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
                failed(state, error, start)

            active = local = begin(trials["code_local"])
            start = time.monotonic_ns()
            local["attempted"] = True
            local_ok = False
            try:
                name, path = local_rule(target, plan["replays"][0]["room"])
                text = snippet(target, "function", name)
                needle = "materials::crystal()"
                if text.count(needle) != 1:
                    raise ValueError("the bound paint function has no unique crystal material")
                live = command("inspect", target, "--brief")
                patch = scratch / "local.zorn"
                patch.write_text(f"patch game base #{live['ir_hash']} {{\n{text.replace(needle, 'materials::Material { glyph: 43 }')}\n}}\n")
                local["patch_bytes"] = patch.stat().st_size
                local["affected_definitions"] = [{"kind": "function", "name": name}]
                local["affected_definition_count"] = 1
                local["verifier_rechecked_count"] = None
                receipt = monitored(local, target, lambda: command("patch", target, patch, "--probation-ticks", 0))
                phase_trace.require(local["phases"], "verification", "c_generation", "c_compilation",
                                    "snapshot_clone", "publication")
                corpus.queue(command, target, replays[0].room.number, True, ("wait",))
                corpus.tick(command, target, 1)
                actual = corpus.snapshot(command, target)
                expected = corpus.expected_frames(replays[0], render_edit=True)[0]
                if actual != expected:
                    raise ValueError("first local rendering observation disagrees with the independent oracle")
                effect_ns = time.monotonic_ns() - start
                observations = corpus.observe(command, target, replays, render_edit=True)
                local.update(status="ok", correct=True, duration_ns=effect_ns,
                             binding=name, discovery_path=path, patch_bytes=patch.stat().st_size,
                             receipt=receipt, observations=observations)
                local_ok = True
            except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
                failed(local, error, start)

            active = schema = begin(trials["schema"])
            start = time.monotonic_ns()
            schema["attempted"] = True
            try:
                field, live, root_text = scene_path(target)
                root = live["state_type"]
                initial = snippet(target, "function", "game.init")
                if root_text.count("}") != 1 or "bench_marker" in root_text:
                    raise ValueError("state type cannot be uniquely extended")
                initializer = re.compile(r"(\b" + re.escape(root) + r"\s*\{)([^{}]*)(\})", re.S)
                if len(initializer.findall(initial)) != 1:
                    raise ValueError("initial state construction cannot be uniquely extended")
                initial = initializer.sub(lambda m: m.group(1) + m.group(2) + " bench_marker: 1u64, " + m.group(3), initial)
                changed_root = root_text.replace("}", "    bench_marker: u64,\n}")
                before = corpus.snapshot(command, target)
                patch = scratch / "migration.zorn"
                patch.write_text(f"patch game base #{live['ir_hash']} {{\n{changed_root}\n{initial}\n"
                                 f"migrate {root}#{live['state_type_hash']} -> {root} (old) "
                                 f"{{ return {root} {{ bench_marker: 1u64, ..old }}; }}\n}}\n")
                schema["patch_bytes"] = patch.stat().st_size
                schema["affected_definitions"] = [{"kind": "type", "name": root}, {"kind": "function", "name": "game.init"}]
                schema["affected_definition_count"] = 2
                schema["verifier_rechecked_count"] = None
                receipt = monitored(schema, target, lambda: command("patch", target, patch, "--probation-ticks", 0))
                phase_trace.require(schema["phases"], "verification", "c_generation", "c_compilation",
                                    "migration", "publication")
                if schema["phases"]["snapshot_clone"] is not None:
                    raise ValueError("migration unexpectedly attributed a snapshot clone")
                after = corpus.snapshot(command, target)
                marker = command("state", target, "--path", "bench_marker")
                current = command("inspect", target, "--brief")
                if (after != before or marker["value"] != 1 or not receipt.get("migrated")
                        or current["state_type_hash"] == live["state_type_hash"]):
                    raise ValueError("migration did not preserve state and publish the new layout")
                effect_ns = time.monotonic_ns() - start
                observations = corpus.observe(command, target, replays, render_edit=local_ok)
                schema.update(status="ok", correct=True, duration_ns=effect_ns,
                              old_state_type_hash=live["state_type_hash"], new_state_type_hash=current["state_type_hash"],
                              receipt=receipt, before=before, after=after, marker=marker,
                              patch_bytes=patch.stat().st_size, observations=observations)
            except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
                failed(schema, error, start)
            active = pressure = begin(trials["resource_pressure"])
            start = time.monotonic_ns()
            pressure["attempted"] = True
            try:
                before = corpus.snapshot(command, target)
                old = command("inspect", target, "--brief")
                try:
                    monitored(pressure, target, lambda: corpus.cli_command(
                        cli, ("apply", target, project / manifest["project"], "--base", old["ir_hash"]),
                        env={**env, "ZORN_PROJECT_INPUT_BYTES": "1"}, timeout=timeout))
                except corpus.ToolFailure as error:
                    details = error.evidence.get("details", {})
                    after = corpus.snapshot(command, target)
                    current = command("inspect", target, "--brief")
                    if (error.evidence.get("code") != "E_INPUT_RESOURCE" or details.get("reason") != "quota"
                            or details.get("kind") != "input_bytes" or old["ir_hash"] != current["ir_hash"]
                            or before != after):
                        raise
                    pressure.update(status="refused", correct=True, duration_ns=time.monotonic_ns() - start,
                                    quota_bytes=1, error=error.evidence, state_unchanged=True,
                                    ir_hash=old["ir_hash"])
                else:
                    pressure.update(status="failed", correct=False, error={"message": "input quota did not refuse apply"})
            except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
                failed(pressure, error, start)
            active = fanout = begin(trials["code_fanout"])
            start = time.monotonic_ns()
            fanout["attempted"] = True
            try:
                discovery = command("query", target, "symbols", "crystal", "--index-dir", index)
                response = discovery["response"]
                base = response["base"]
                items = response["items"]
                if response["status"] != "ok" or len(items) != 1 or items[0]["def"]["kind"] != "function":
                    raise ValueError("crystal role did not resolve to one function")
                name = items[0]["def"]["name"]
                incoming = command("query", target, "calls", name, "--incoming", "--index-dir", index)
                fanout["direct_caller_count"] = incoming["response"]["total"]
                fanout["affected_definitions"] = [{"kind": "function", "name": name}]
                fanout["affected_definition_count"] = 1
                fanout["verifier_rechecked_count"] = None
                result = command("query", target, "snippet", "function", name, "--index-dir", index)
                text = result["response"]["text"]
                if result["response"]["status"] != "ok" or result["response"]["next_offset"] is not None or text.count("glyph: 42") != 1:
                    raise ValueError("crystal function is not a uniquely editable glyph definition")
                patch = scratch / "fanout.zorn"
                patch.write_text(f"patch game base #{base['ir_hash']} {{\n{text.replace('glyph: 42', 'glyph: 43')}\n}}\n")
                fanout["patch_bytes"] = patch.stat().st_size
                receipt = monitored(fanout, target, lambda: command("patch", target, patch, "--probation-ticks", 0))
                phase_trace.require(fanout["phases"], "verification", "c_generation", "c_compilation",
                                    "snapshot_clone", "publication")
                if receipt["base_ir_hash"] != base["ir_hash"] or receipt["ir_hash"] == base["ir_hash"]:
                    raise ValueError("patch receipt did not advance the exact base")
                corpus.queue(command, target, replays[1].room.number, True, ("wait",))
                corpus.tick(command, target, 1)
                first = corpus.snapshot(command, target)
                expected = corpus.expected_frames(replays[1])[0]
                expected = dict(expected, frame=[43 if pixel == 42 else pixel for pixel in expected["frame"]])
                if first != expected:
                    raise ValueError("first fanout observation disagrees with the independent oracle")
                effect_ns = time.monotonic_ns() - start
                observations = {}
                for replay in replays:
                    corpus.queue(command, target, replay.room.number, True, ("wait", *replay.actions))
                    observations[replay.name] = []
                    for expected in corpus.expected_frames(replay):
                        corpus.tick(command, target, 1)
                        actual = corpus.snapshot(command, target)
                        expected = dict(expected, frame=[43 if pixel == 42 else pixel for pixel in expected["frame"]])
                        if actual != expected:
                            raise ValueError(f"fanout replay mismatch: {replay.name}")
                        observations[replay.name].append(corpus.digest(actual))
                fanout.update(status="ok", correct=True, duration_ns=effect_ns,
                              binding=name, patch_bytes=patch.stat().st_size,
                              receipt=receipt, observations=observations)
                active = stale = begin(trials["stale_base"])
                stale["patch_bytes"] = patch.stat().st_size
                stale["attempted"] = True
                stale_start = time.monotonic_ns()
                before = corpus.snapshot(command, target)
                try:
                    monitored(stale, target, lambda: command("patch", target, patch, "--probation-ticks", 0))
                except corpus.ToolFailure as error:
                    after = corpus.snapshot(command, target)
                    if error.evidence.get("code") != "E_PATCH_STALE_BASE" or before != after:
                        raise
                    stale.update(status="refused", correct=True, duration_ns=time.monotonic_ns() - stale_start,
                                 error=error.evidence, state_unchanged=True)
                else:
                    stale.update(status="failed", correct=False, error={"message": "stale patch was accepted"})
                active = None
                try:
                    command("query", target, "symbols", "crystal", "--base", json.dumps(base), "--index-dir", index)
                except corpus.ToolFailure as error:
                    report["stages"]["navigation_stale"] = {"status": "refused" if error.evidence.get("code") == "E_NAVIGATION_STALE_BASE" else "failed", "error": error.evidence}
                else:
                    report["stages"]["navigation_stale"] = {"status": "failed", "error": "stale navigation base accepted"}
                updated = timed("navigation_post_edit", "query", target, "symbols", "crystal", "--index-dir", index)
                report["stages"]["navigation_post_edit"].update(index=updated["index"], transfer=updated["transfer"], response=updated["response"])
                if updated["response"]["base"]["ir_hash"] != receipt["ir_hash"] or updated["index"]["ir_hash"] != receipt["ir_hash"]:
                    report["stages"]["navigation_post_edit"]["status"] = "failed"
            except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
                if fanout["status"] == "ok":
                    if trials["stale_base"]["attempted"] and trials["stale_base"]["status"] == "unsupported":
                        failed(trials["stale_base"], error, stale_start)
                    else:
                        report["stages"]["navigation_post_edit"] = {"status": "failed", "duration_ns": None,
                            "error": error.evidence if isinstance(error, corpus.ToolFailure) else {"message": str(error)}}
                else:
                    failed(fanout, error, start)
        report["status"] = "ok" if all(t["status"] in ("ok", "refused") and t["correct"] for t in trials.values()) and all(s["status"] in ("ok", "refused") for s in report["stages"].values()) else "incomplete"
    except (corpus.ToolFailure, ValueError, OSError, KeyError) as error:
        report["failure"] = error.evidence if isinstance(error, corpus.ToolFailure) else {"message": str(error)}
        report["status"] = "limited" if isinstance(error, corpus.ToolFailure) and error.limited else "failed"
    return report
