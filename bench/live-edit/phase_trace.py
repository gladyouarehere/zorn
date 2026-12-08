"""Join opt-in production phase records within one observed request window."""

import json
from pathlib import Path

PREFIX = "ZORN_PHASE "
PHASES = ("verification", "c_generation", "c_build", "snapshot_clone", "migration", "publication")


def records(text):
    found = []
    for line in text.splitlines():
        if line.startswith(PREFIX):
            try:
                value = json.loads(line[len(PREFIX):])
            except ValueError:
                continue
            if isinstance(value, dict):
                found.append(value)
    return found


def read_from(path, offset):
    with Path(path).open("rb") as stream:
        stream.seek(offset)
        return records(stream.read().decode("utf-8", errors="replace"))


def summarize(events, start_ns, end_ns, *, base=None, candidate=None, committed=False):
    """Keep exact timestamps; ambiguous, outside-window or mismatched records are unavailable."""
    matched = {name: [] for name in PHASES}
    for event in events:
        phase = event.get("phase")
        if phase not in matched:
            continue
        start, end = event.get("start_ns"), event.get("end_ns")
        if (type(start) is not int or type(end) is not int or not start_ns <= start <= end <= end_ns
                or type(event.get("ok")) is not bool):
            continue
        identity_phase = phase in ("verification", "snapshot_clone", "migration", "publication")
        if identity_phase and base is not None and event.get("base_ir_hash") != base:
            continue
        if (identity_phase and candidate is not None and event["ok"]
                and event.get("ir_hash") != candidate):
            continue
        matched[phase].append(event)
    result = {name: (items[0] if len(items) == 1 else None) for name, items in matched.items()}
    build, generation = result.pop("c_build"), result["c_generation"]
    result["c_compilation"] = None
    if (build and generation and generation["ok"] and
            build["start_ns"] <= generation["start_ns"] <= generation["end_ns"] <= build["end_ns"]):
        segments = [{"start_ns": build["start_ns"], "end_ns": generation["start_ns"]},
                    {"start_ns": generation["end_ns"], "end_ns": build["end_ns"]}]
        result["c_compilation"] = {"segments": segments,
            "duration_ns": sum(segment["end_ns"] - segment["start_ns"] for segment in segments),
            "ok": build["ok"]}
    intervals = [result[name] for name in ("verification", "c_generation", "snapshot_clone", "migration", "publication")
                 if result[name] is not None]
    if result["c_compilation"]:
        intervals.extend(result["c_compilation"]["segments"])
    intervals.sort(key=lambda item: (item["start_ns"], item["end_ns"]))
    result["overlap"] = any(left["end_ns"] > right["start_ns"] for left, right in zip(intervals, intervals[1:]))
    result["commit_ns"] = (result["publication"]["end_ns"]
                           if committed and not result["overlap"] and result["publication"] and result["publication"]["ok"] else None)
    result["window"] = {"start_ns": start_ns, "end_ns": end_ns}
    result["events"] = [event for name in PHASES for event in matched[name]]
    result["ambiguous"] = [name for name, items in matched.items() if len(items) > 1]
    return result


def require(phases, *names, commit=True):
    if (phases.get("overlap") or phases.get("ambiguous") or (commit and phases.get("commit_ns") is None)
            or any(not phases.get(name) or not phases[name]["ok"] for name in names)):
        raise ValueError("production phase evidence is missing, failed, ambiguous or overlapping")
