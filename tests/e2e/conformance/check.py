"""Check one corpus fixture against the paused host owned by run.sh."""

import json
import os
from decimal import Decimal
from pathlib import Path
import subprocess
import sys


def require(condition, message):
    if not condition:
        sys.exit(message)


def zorn(command, *args, status=0):
    call = subprocess.run(
        [os.environ["ZORN"], "--json", command, target, *map(str, args)],
        capture_output=True, text=True, timeout=15,
    )
    allowed = status if isinstance(status, tuple) else (status,)
    require(call.returncode in allowed,
            f"{command}: exit {call.returncode}, expected {allowed}: {call.stdout}{call.stderr}")
    reply = json.loads(call.stdout, parse_float=Decimal)
    require(reply["ok"] is (call.returncode == 0), f"{command}: inconsistent envelope: {reply}")
    return reply


def expect_value(actual, expected, path, *, allow_extra_fields=False):
    # Python otherwise equates booleans with 0/1. Decimal keeps parsed fractions
    # separate from binary floats; JSON integers retain arbitrary precision.
    if isinstance(expected, dict) and isinstance(actual, dict):
        if not allow_extra_fields:
            require(actual.keys() == expected.keys(), f"{path}: expected {expected!r}, got {actual!r}")
        for key, value in expected.items():
            require(key in actual, f"{path}.{key}: missing in {actual}")
            expect_value(actual[key], value, f"{path}.{key}", allow_extra_fields=allow_extra_fields)
    elif isinstance(expected, list) and isinstance(actual, list) and len(actual) == len(expected):
        for index, (a, e) in enumerate(zip(actual, expected)):
            expect_value(a, e, f"{path}[{index}]", allow_extra_fields=allow_extra_fields)
    else:
        numeric = isinstance(actual, (int, Decimal)) and isinstance(expected, (int, Decimal))
        require((type(actual) is type(expected) or
                 (numeric and type(actual) is not bool and type(expected) is not bool))
                and actual == expected, f"{path}: expected {expected!r}, got {actual!r}")


def state():
    result = zorn("state")["result"]
    require(result["truncated"] is False, f"unexpectedly truncated state: {result}")
    return result["value"]


def inspect():
    return zorn("inspect", "--brief")["result"]


def run_case(fixture):
    annotations = dict(line[4:].split(": ", 1) for line in fixture.read_text().splitlines()
                       if line.startswith("//! "))
    ticks = int(annotations["ticks"])
    trap = annotations.get("expect-trap")
    question = annotations.get("expect")
    if question is not None:
        require(question.startswith("UNSPECIFIED "), f"unknown expectation: {question}")
    tick = zorn("tick", ticks, status=4 if trap else (0, 4) if question else 0)
    live = inspect()
    if tick["ok"]:
        expect_value(tick["result"]["ticks_run"], ticks, "ticks_run")
        expect_value(live["tick"], ticks, "inspect.tick")
        expect_value(live["status"], "paused", "inspect.status")
    else:
        fault = tick["error"]["details"]["fault"]
        ran = tick["error"]["details"]["ticks_run"]
        require(0 <= ran < ticks, f"fault reported after {ran} steps, requested {ticks}")
        expect_value(live["tick"], ran, "inspect.tick")
        expect_value(live["last_fault"], fault, "inspect.last_fault")
        if trap:
            code, function = trap.split(" in ", 1)
            expect_value(fault["trap"], code, "fault.trap")
            expect_value(fault["function"], function, "fault.function")
    if "expect-status" in annotations:
        expect_value(live["status"], annotations["expect-status"], "inspect.status")
    if "expect-state" in annotations:
        expected = json.loads(annotations["expect-state"], parse_float=Decimal)
        expect_value(state(), expected, "state", allow_extra_fields=True)
    if question:
        print(f"{fixture.name}: {question}; observed status={live['status']}, "
              f"fault={live['last_fault']}, state={state()}")


def patch_case(fixture):
    expected = json.loads((fixture / "expect.json").read_text(), parse_float=Decimal)
    ticks = expected.get("ticks_before", 0)
    if ticks:
        expect_value(zorn("tick", ticks)["result"]["ticks_run"], ticks, "ticks_run")
    request = expected["request"]
    grant = ["--grant", ",".join(request["grant"])] if "grant" in request else []
    flags = {"probation_ticks": "--probation-ticks", "deadline_ms": "--deadline-ms",
             "snapshot": "--snapshot", "note": "--note"}
    require(not request.keys() - flags.keys() - {"grant"}, f"unsupported patch request: {request}")
    options = [arg for key, option in flags.items() if key in request for arg in (option, request[key])]
    patch = Path(os.environ["E2E_TMP"]) / "patch.zorn"
    before = inspect()
    expect_value(before["tick"], ticks, "pre-patch tick")
    before_state = state()
    checks = expected["verify"]
    verify = zorn("verify", patch, *grant, status=0 if checks == "ok" else 1)
    apply = expected["apply"]
    if checks != "ok":
        errors = [d["code"] for d in verify["diagnostics"] if d["severity"] == "error"]
        expect_value(errors, checks, "verify diagnostics")
        require(apply is None, "expected a null apply after verification failure")
    else:
        if apply.get("ok") is True:
            reply = zorn("patch", patch, *grant, *options)["result"]
            live = inspect()
            probation = request.get("probation_ticks", 1)
            expect_value(reply["probation_ticks"], probation, "patch probation_ticks")
            expect_value(live["status"], "paused", "post-patch status")
            expect_value(live["tick"], ticks + probation, "post-patch tick")
            expect_value(live["ir_hash"], verify["result"]["ir_hash"], "post-patch ir_hash")
            expect_value(live["generation"], before["generation"] + 1, "post-patch generation")
            expect_value(state(), apply["state_after"], "state", allow_extra_fields=True)
            return
        error = zorn("patch", patch, *grant, *options, status=4)["error"]
        expect_value(error["code"], apply["error"], "patch error.code")
        expect_value(error["details"]["rolled_back"], apply["rolled_back"], "patch rolled_back")
    live = inspect()
    for key in ("generation", "ir_hash", "state_type_hash", "tick", "status", "caps"):
        expect_value(live[key], before[key], f"inspect.{key} after rejection")
    expect_value(state(), before_state, "state after rejection")


if __name__ == "__main__":
    fixture, target = Path(sys.argv[1]), sys.argv[2]
    (run_case if fixture.is_file() else patch_case)(fixture)
