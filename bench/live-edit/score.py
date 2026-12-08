#!/usr/bin/env python3
"""Score independent live-edit observations against a frozen trial manifest."""

import argparse
import hashlib
import json
import math
import re
from collections import defaultdict
from pathlib import Path

SCHEMA = "zorn.live-edit/v1"
EFFECT_BUDGET_NS = 1_000_000_000
BINDING_BUDGET_NS = 50_000_000
EDIT_CLASSES = ("state", "code", "schema")
EDIT_STAGES = ("patch_ready", "verified", "built", "committed")
METRICS = (
    "stalls", "dropped_inputs", "bytes_read", "bytes_returned", "tool_calls",
    "peak_rss_bytes", "index_build_ns", "index_update_ns", "agent_elapsed_ns",
)
AGENT_TIMES = ("agent_wait_ns", "agent_reasoning_ns")


class InvalidReport(ValueError):
    """The evidence cannot account for the frozen run."""


def require(condition, path, message):
    if not condition:
        raise InvalidReport(f"{path}: {message}")


def record(value, path, *fields):
    require(isinstance(value, dict), path, "expected an object")
    missing = set(fields) - value.keys()
    extra = value.keys() - set(fields)
    require(not missing and not extra, path, f"missing {sorted(missing)}, extra {sorted(extra)}")


def array(value, path):
    require(isinstance(value, list), path, "expected an array")
    return value


def choice(value, options, path):
    require(value in options, path, f"expected one of {options}")


def nat(value, path, minimum=0):
    require(type(value) is int and minimum <= value < 2**64, path,
            f"expected a u64 >= {minimum}")
    return value


def string(value, path):
    require(isinstance(value, str) and bool(value.strip()), path, "expected a nonempty string")


def digest(value, path):
    require(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value),
            path, "expected a lowercase SHA-256 digest")


def revision(value, path):
    require(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{40}|[a-f0-9]{64}", value),
            path, "expected a full Git revision or SHA-256 digest")


def by_id(values, path):
    result = {}
    for value in array(values, path):
        require(isinstance(value, dict), path, "expected objects with an id")
        key = value.get("id")
        string(key, f"{path}.id")
        require(key not in result, path, f"duplicate id {key!r}")
        result[key] = value
    require(bool(result), path, "expected at least one entry")
    return result


def decode(raw):
    def unique(pairs):
        obj = {}
        for key, value in pairs:
            require(key not in obj, "JSON", f"duplicate key {key!r}")
            obj[key] = value
        return obj

    def reject_constant(value):
        raise InvalidReport(f"JSON: invalid constant {value}")

    def finite(value):
        result = float(value)
        require(math.isfinite(result), "JSON", "number must be finite")
        return result

    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique,
                      parse_constant=reject_constant, parse_float=finite)


def validate_row(row, path):
    record(row, path, "id", "mode", "index", "implementation", "revision", "workload_sha256",
           "settings", "permissions")
    choice(row["mode"], ("structured", "agent", "throughput"), path + ".mode")
    choice(row["index"], ("none", "cold", "warm", "post_edit"), path + ".index")
    string(row["implementation"], path + ".implementation")
    revision(row["revision"], path + ".revision")
    digest(row["workload_sha256"], path + ".workload_sha256")
    require(isinstance(row["settings"], dict) and row["settings"], path, "settings must be pinned")
    for permission in array(row["permissions"], path + ".permissions"):
        string(permission, path + ".permissions")
    if row["mode"] == "throughput":
        require(row["index"] == "none", path, "throughput uses no index")
    if row["mode"] == "agent":
        settings = row["settings"]
        choice(settings.get("effort"), ("low",), path + ".settings.effort")
        for field in ("model", "harness", "context"):
            string(settings.get(field), path + ".settings." + field)
        for field in ("tool_budget", "token_budget"):
            nat(settings.get(field), path + ".settings." + field, 1)
        require("model_seed" in settings, path, "record model_seed (null if unavailable)")
        if settings["model_seed"] is not None:
            nat(settings["model_seed"], path + ".settings.model_seed")


def validate_edit_trial(trial, path):
    choice(trial["class"], EDIT_CLASSES, path + ".class")
    choice(trial["expect"], ("effect", "ambiguous", "refused"), path + ".expect")
    choice(trial["channel"], ("pixel", "audio", "gameplay"), path + ".channel")
    for field in ("request_sha256", "before_sha256", "protected_sha256"):
        digest(trial[field], path + "." + field)
    scheduled = nat(trial["scheduled_ns"], path + ".scheduled_ns")
    require(scheduled < trial["timeout_ns"], path, "scheduled delay must fit the trial")
    if trial["expect"] == "effect":
        string(trial["scope"], path + ".scope")
        digest(trial["after_sha256"], path + ".after_sha256")
        require(trial["before_sha256"] != trial["after_sha256"], path, "effect must change output")
    else:
        require(trial["scope"] is None and trial["after_sha256"] is None and scheduled == 0,
                path, "controls must have null scope and effect, and zero delay")


def validate_pairs(pairs, rows):
    for pair, trials in pairs.items():
        path = f"throughput pair {pair}"
        implementations = [rows[trial["row"]]["implementation"] for trial in trials]
        require("zorn" in implementations and len(set(implementations)) >= 2, path,
                "requires zorn and at least one native reference")
        require(len(implementations) == len(set(implementations)), path, "duplicate implementation")
        first = trials[0]
        for trial in trials[1:]:
            require(all(trial[key] == first[key] for key in
                        ("seed", "timeout_ns", "units", "output_sha256")), path,
                    "seed, time limit and expected output must match")
            for key in ("workload_sha256", "permissions"):
                require(rows[trial["row"]][key] == rows[first["row"]][key], path,
                        f"unmatched {key}")


def validate_plan(plan):
    record(plan, "plan", "schema", "clock", "frozen_ns", "hardware", "observer", "rows", "trials")
    require(plan["schema"] == SCHEMA, "plan.schema", "unsupported version")
    record(plan["clock"], "plan.clock", "source", "domain")
    choice(plan["clock"]["source"], ("CLOCK_MONOTONIC", "CLOCK_MONOTONIC_RAW"),
           "plan.clock.source")
    string(plan["clock"]["domain"], "plan.clock.domain")
    nat(plan["frozen_ns"], "plan.frozen_ns")
    hardware = plan["hardware"]
    record(hardware, "plan.hardware", "cpu", "os", "cpu_affinity", "memory_bytes", "environment")
    for key in ("cpu", "os", "environment"):
        string(hardware[key], f"plan.hardware.{key}")
    affinity = array(hardware["cpu_affinity"], "plan.hardware.cpu_affinity")
    require(bool(affinity), "plan.hardware.cpu_affinity", "select at least one CPU")
    for cpu in affinity:
        nat(cpu, "plan.hardware.cpu_affinity")
    require(len(affinity) == len(set(affinity)), "plan.hardware.cpu_affinity", "duplicate CPU")
    nat(hardware["memory_bytes"], "plan.hardware.memory_bytes", 1)
    record(plan["observer"], "plan.observer", "revision", "method")
    revision(plan["observer"]["revision"], "plan.observer.revision")
    string(plan["observer"]["method"], "plan.observer.method")
    rows = by_id(plan["rows"], "plan.rows")
    for key, row in rows.items():
        validate_row(row, f"plan.rows[{key}]")
    trials = by_id(plan["trials"], "plan.trials")
    row_ids = set()
    pairs = defaultdict(list)
    for key, trial in trials.items():
        path = f"plan.trials[{key}]"
        row_id = trial.get("row")
        string(row_id, path + ".row")
        require(row_id in rows, path, "unknown row")
        row_ids.add(row_id)
        common = ("id", "row", "seed", "timeout_ns")
        if rows[row_id]["mode"] == "throughput":
            record(trial, path, *common, "pair", "units", "output_sha256")
            nat(trial["timeout_ns"], path + ".timeout_ns", 1)
            string(trial["pair"], path + ".pair")
            nat(trial["units"], path + ".units", 1)
            digest(trial["output_sha256"], path + ".output_sha256")
            pairs[trial["pair"]].append(trial)
        else:
            record(trial, path, *common, "class", "expect", "request_sha256", "scope",
                   "channel", "before_sha256", "after_sha256", "protected_sha256", "scheduled_ns")
            nat(trial["timeout_ns"], path + ".timeout_ns", EFFECT_BUDGET_NS)
            validate_edit_trial(trial, path)
        nat(trial["seed"], path + ".seed")
    require(row_ids == rows.keys(), "plan.rows", "every row must have trials")
    validate_pairs(pairs, rows)
    return rows, trials


def timestamp(value, low, high, path):
    nat(value, path)
    require(low <= value <= high, path, f"timestamp must be in [{low}, {high}]")
    return value


def validate_metrics(metrics, row, duration, path):
    record(metrics, path, *METRICS, *AGENT_TIMES)
    for field in METRICS:
        nat(metrics[field], path + "." + field)
    elapsed = metrics["agent_elapsed_ns"]
    require(elapsed <= duration, path, "agent time exceeds the trial window")
    measured = 0
    for field in AGENT_TIMES:
        if metrics[field] is not None:
            measured += nat(metrics[field], path + "." + field)
    require(measured <= elapsed, path, "agent wait and reasoning exceed agent elapsed time")
    if row["mode"] != "agent":
        require(elapsed == 0 and all(metrics[key] == 0 for key in AGENT_TIMES), path,
                "agent times must be zero without a model")
    if row["index"] == "none":
        require(metrics["index_build_ns"] == metrics["index_update_ns"] == 0, path,
                "index costs must be zero without an index")


def validate_binding(binding, start, end, path):
    if binding is not None:
        record(binding, path, "at_ns", "scope")
        timestamp(binding["at_ns"], start, end, path + ".at_ns")
        string(binding["scope"], path + ".scope")


def validate_stages(stages, task_class, start, end, path):
    record(stages, path, *EDIT_STAGES)
    if task_class == "state":
        require(stages["built"] is None, path, "state transactions do not build code")
    prior = start
    for field in EDIT_STAGES:
        value = stages[field]
        if field == "built" and task_class == "state":
            continue
        if value is not None:
            require(prior is not None, path, "stage is missing a predecessor")
            timestamp(value, prior, end, path + "." + field)
        prior = value


def observe(watch, trial, start, deadline, path):
    record(watch, path, "started_ns", "ended_ns", "session_start", "session_end", "restarts",
           "edits", "protected_changes", "readings", "triggered_ns")
    began = nat(watch["started_ns"], path + ".started_ns")
    ended = nat(watch["ended_ns"], path + ".ended_ns")
    require(began < start and ended >= deadline, path, "observer did not cover the trial")
    string(watch["session_start"], path + ".session_start")
    string(watch["session_end"], path + ".session_end")
    restarted = (nat(watch["restarts"], path + ".restarts") > 0
                 or watch["session_start"] != watch["session_end"])
    protected_changed = nat(watch["protected_changes"], path + ".protected_changes") > 0
    trigger = watch["triggered_ns"]
    if trigger is not None:
        require(trial["scheduled_ns"] > 0, path, "unexpected scheduled trigger")
        timestamp(trigger, start, deadline, path + ".triggered_ns")
    edits = array(watch["edits"], path + ".edits")
    prior = began
    for edit in edits:
        record(edit, path + ".edits", "at_ns", "scope", "class")
        choice(edit["class"], EDIT_CLASSES, path + ".edits.class")
        prior = timestamp(edit["at_ns"], prior, ended, path + ".edits.at_ns")
        string(edit["scope"], path + ".edits.scope")
    first = None
    output_changed = False
    baseline = False
    prior = began
    for reading in array(watch["readings"], path + ".readings"):
        record(reading, path + ".readings", "observed_ns", "presented_ns", "session",
               "channel", "sha256", "protected_sha256")
        at = timestamp(reading["observed_ns"], prior, ended, path + ".readings.observed_ns")
        prior = at
        if reading["presented_ns"] is not None:
            timestamp(reading["presented_ns"], 0, at, path + ".readings.presented_ns")
        string(reading["session"], path + ".readings.session")
        require(reading["channel"] == trial["channel"], path, "wrong observation channel")
        digest(reading["sha256"], path + ".readings.sha256")
        digest(reading["protected_sha256"], path + ".readings.protected_sha256")
        restarted |= reading["session"] != watch["session_start"]
        protected_changed |= reading["protected_sha256"] != trial["protected_sha256"]
        changed = reading["sha256"] != trial["before_sha256"]
        if at < start:
            baseline = True
            require(not changed, path, "oracle baseline does not match the frozen trial")
        output_changed |= changed
        if first is None and at <= deadline and reading["sha256"] == trial["after_sha256"]:
            first = reading
    require(baseline and prior >= deadline, path, "missing baseline or terminal reading")
    return first, restarted, protected_changed, edits, output_changed


def score_edit(trial, row, sample, frozen):
    path = f"trace.samples[{trial['id']}]"
    record(sample, path, "id", "request_ns", "request_sha256", "finished_ns", "outcome",
           "binding", "stages", "watch", "visible_ack_ns", "metrics")
    start = nat(sample["request_ns"], path + ".request_ns", frozen + 1)
    deadline = start + trial["timeout_ns"]
    finished = timestamp(sample["finished_ns"], start, deadline, path + ".finished_ns")
    require(sample["request_sha256"] == trial["request_sha256"], path, "request differs from plan")
    outcome = sample["outcome"]
    choice(outcome, ("ok", "ambiguous", "refused", "timeout", "unsupported", "error"),
           path + ".outcome")
    require(outcome != "timeout" or finished == deadline, path, "timeout must reach deadline")
    binding = sample["binding"]
    validate_binding(binding, start, finished, path + ".binding")
    validate_stages(sample["stages"], trial["class"], binding["at_ns"] if binding else start,
                    deadline, path + ".stages")
    require(binding is not None or sample["stages"]["patch_ready"] is None, path,
            "patch has no binding evidence")
    validate_metrics(sample["metrics"], row, trial["timeout_ns"], path + ".metrics")
    first, restarted, protected_changed, edits, output_changed = observe(
        sample["watch"], trial, start, deadline, path + ".watch")
    committed = sample["stages"]["committed"]
    scope = trial["scope"]
    correct_binding = binding is not None and binding["scope"] == scope
    reasons = []
    if restarted:
        reasons.append("restart")
    if protected_changed:
        reasons.append("protected_change")
    if (binding is not None and not correct_binding) or any(edit["scope"] != scope for edit in edits):
        reasons.append("wrong_scope")
    if any(edit["class"] != trial["class"] for edit in edits):
        reasons.append("wrong_edit_class")
    actual_commit = [{"at_ns": committed, "scope": scope, "class": trial["class"]}]
    if committed is None:
        actual_commit = []
    if edits != actual_commit:
        reasons.append("commit_evidence_mismatch")

    presented = first["presented_ns"] if first else None
    observed = first["observed_ns"] if first else None
    effect_ns = presented if presented is not None else observed
    trigger = sample["watch"]["triggered_ns"]
    ready_ns = committed
    if trial["scheduled_ns"]:
        ready_ns = trigger if (trigger is not None and committed is not None
                               and trigger >= committed + trial["scheduled_ns"]) else None
    ordered_effect = effect_ns is not None and ready_ns is not None and effect_ns >= ready_ns
    ack = sample["visible_ack_ns"]
    if ack is not None:
        timestamp(ack, start, finished, path + ".visible_ack_ns")
        if not ordered_effect or ack < effect_ns or reasons or not correct_binding:
            reasons.append("false_visible_ack")

    eligible = trial["expect"] == "effect"
    if not eligible and (edits or committed is not None or output_changed or protected_changed):
        reasons.append("failed_control_change")
    violations = list(reasons)
    if not eligible and outcome != trial["expect"]:
        reasons.append("unexpected_outcome")
    if eligible:
        if not correct_binding:
            reasons.append("unresolved")
        if not ordered_effect:
            reasons.append("effect_missing" if first is None else "effect_order")
    success = not reasons
    latency = observed - start if eligible and success else None
    # Apply latency starts when the editor submits its edit: Zorn verification,
    # build, commit and the first independent observation, without agent time.
    submitted = sample["stages"]["patch_ready"]
    apply_latency = observed - submitted if latency is not None and submitted is not None else None
    return {
        "id": trial["id"], "outcome": outcome, "eligible": eligible, "success": success,
        "reasons": reasons, "violations": violations, "metrics": sample["metrics"],
        "binding_ns": binding["at_ns"] - start if correct_binding and not restarted else None,
        "scheduled_ns": trial["scheduled_ns"], "triggered_ns": trigger,
        "scheduled_delay_ns": ready_ns - committed if trigger is not None and ready_ns is not None else None,
        "observed_ns": observed, "presented_ns": presented, "runner_elapsed_ns": finished - start,
        "observer_lag_ns": observed - presented if presented is not None else None,
        "latency_ns": latency, "within_1000ms": latency is not None and latency <= EFFECT_BUDGET_NS,
        "apply_latency_ns": apply_latency,
        "apply_within_1000ms": apply_latency is not None and apply_latency <= EFFECT_BUDGET_NS,
        "stages_ns": {key: value - start if value is not None else None
                      for key, value in sample["stages"].items()},
    }


def score_throughput(trial, row, sample, frozen):
    path = f"trace.samples[{trial['id']}]"
    record(sample, path, "id", "started_ns", "finished_ns", "outcome", "units", "output_sha256",
           "metrics")
    start = nat(sample["started_ns"], path + ".started_ns", frozen + 1)
    elapsed = timestamp(sample["finished_ns"], start + 1, start + trial["timeout_ns"],
                        path + ".finished_ns") - start
    outcome = sample["outcome"]
    choice(outcome, ("ok", "timeout", "unsupported", "error"), path + ".outcome")
    require(outcome != "timeout" or elapsed == trial["timeout_ns"], path, "timeout must reach deadline")
    nat(sample["units"], path + ".units")
    if sample["output_sha256"] is not None:
        digest(sample["output_sha256"], path + ".output_sha256")
    validate_metrics(sample["metrics"], row, elapsed, path + ".metrics")
    matched = (sample["units"] == trial["units"]
               and sample["output_sha256"] == trial["output_sha256"])
    success = matched and outcome == "ok"
    violations = ["wrong_workload_output"] if outcome == "ok" and not matched else []
    return {
        "id": trial["id"], "pair": trial["pair"], "outcome": outcome, "success": success,
        "reasons": violations or ([] if success else ["unexpected_outcome"]),
        "violations": violations, "metrics": sample["metrics"], "elapsed_ns": elapsed,
        "units_per_second": trial["units"] * 1_000_000_000 / elapsed if success else None,
    }


def distribution(values):
    ordered = sorted(value for value in values if value is not None)
    count = len(ordered)
    return {"count": count, **{
        f"p{pct}": ordered[(pct * count + 99) // 100 - 1] if count else None
        for pct in (50, 95, 99)
    }, "max": ordered[-1] if count else None}


def ratio(count, total):
    return count / total if total else None


def summaries(results, index, mode):
    outcomes = defaultdict(int)
    for result in results:
        outcomes[result["outcome"]] += 1
    summary = {"trials": len(results), "outcomes": dict(outcomes), "metrics": {}}
    for key in (*METRICS, *AGENT_TIMES):
        values = [sample["metrics"][key] for sample in results if sample["metrics"][key] is not None]
        summary["metrics"][key] = distribution(values)
        if key != "peak_rss_bytes":
            summary["metrics"][key]["total"] = sum(values) if values else None
    if mode == "throughput":
        summary["successful"] = sum(sample["success"] for sample in results)
        summary["units_per_second"] = distribution(sample["units_per_second"] for sample in results)
        return summary
    eligible = [sample for sample in results if sample["eligible"]]
    success = sum(sample["success"] for sample in eligible)
    within = sum(sample["within_1000ms"] for sample in eligible)
    applied = sum(sample["apply_within_1000ms"] for sample in eligible)
    ambiguous = sum(sample["outcome"] == "ambiguous" for sample in results)
    bindings = distribution(sample["binding_ns"] for sample in eligible)
    summary.update(
        eligible=len(eligible), successful=success, within_1000ms=within,
        score=ratio(within, len(eligible)), success_rate=ratio(success, len(eligible)),
        ambiguous=ambiguous, ambiguity_rate=ratio(ambiguous, len(results)),
        controls=len(results) - len(eligible),
        controls_passed=sum(sample["success"] for sample in results if not sample["eligible"]),
        apply_within_1000ms=applied, apply_score=ratio(applied, len(eligible)),
        latency_ns=distribution(sample["latency_ns"] for sample in eligible),
        apply_latency_ns=distribution(sample["apply_latency_ns"] for sample in eligible),
        scheduled_delay_ns=distribution(sample["scheduled_delay_ns"] for sample in eligible),
        runner_elapsed_ns=distribution(sample["runner_elapsed_ns"] for sample in eligible),
        stages_ns={key: distribution(sample["stages_ns"][key] for sample in eligible)
                   for key in EDIT_STAGES},
        observer_lag_ns=distribution(sample["observer_lag_ns"] for sample in eligible
                                     if sample["success"]),
        binding_ns=bindings,
        warm_binding_budget_met=(bindings["p95"] < BINDING_BUDGET_NS
                                 if index == "warm" and bindings["count"] else None),
    )
    return summary


def score(plan_bytes, trace):
    """Validate the complete run and return per-row summaries and trial verdicts."""
    plan = decode(plan_bytes)
    rows, trials = validate_plan(plan)
    record(trace, "trace", "schema", "plan_sha256", "clock", "samples")
    require(trace["schema"] == SCHEMA, "trace.schema", "unsupported version")
    require(trace["plan_sha256"] == hashlib.sha256(plan_bytes).hexdigest(),
            "trace.plan_sha256", "trace does not match the frozen plan")
    require(trace["clock"] == plan["clock"], "trace.clock", "clock domain differs from plan")
    samples = by_id(trace["samples"], "trace.samples")
    missing = trials.keys() - samples.keys()
    extra = samples.keys() - trials.keys()
    require(not missing and not extra, "trace.samples",
            f"missing {sorted(missing)}, extra {sorted(extra)}")
    results = defaultdict(lambda: defaultdict(list))
    accepted = True
    for key, trial in trials.items():
        row = rows[trial["row"]]
        if row["mode"] == "throughput":
            verdict = score_throughput(trial, row, samples[key], plan["frozen_ns"])
            group = "throughput"
        else:
            verdict = score_edit(trial, row, samples[key], plan["frozen_ns"])
            group = trial["class"]
        accepted &= not verdict["violations"] and (trial.get("expect") not in
                     ("ambiguous", "refused") or verdict["success"])
        results[row["id"]][group].append(verdict)
    return {
        "schema": SCHEMA, "plan_sha256": trace["plan_sha256"], "accepted": accepted,
        "clock": plan["clock"], "hardware": plan["hardware"], "observer": plan["observer"],
        "rows": [{
            **row, "groups": {
                group: {"summary": summaries(verdicts, row["index"], row["mode"]),
                        "samples": verdicts}
                for group, verdicts in results[key].items()
            },
        } for key, row in rows.items()],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    try:
        report = score(args.plan.read_bytes(), decode(args.trace.read_bytes()))
    except (OSError, ValueError) as error:
        print(json.dumps({"schema": SCHEMA, "accepted": False, "error": str(error)}))
        return 2
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report["accepted"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
