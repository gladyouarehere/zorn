#!/usr/bin/env python3
"""Check A89 size and result vectors against a synthetic provider model."""

import json
from pathlib import Path


MAX_RESIZE_AXIS = (1 << 24) - 1
MAX_BYTES = (1 << 32) - 1
MAX_U64 = (1 << 64) - 1


def resize_error(size):
    if min(size) <= 0:
        return "EINVAL"
    if max(size) > MAX_RESIZE_AXIS:
        return "EOVERFLOW"
    return None


def fits(size, limits):
    return all(axis <= limit for axis, limit in zip(size, limits))


def backend_budget(case):
    if case["charge"] > case["budget"]:
        return "ENOSPC"
    if not case.get("allocated", True):
        return "ENOMEM"
    return None


def terminal_event(error):
    return {"kind": 5, "a": error, "b": 0}


def open_window(case):
    size = case["size"]
    if resize_error(size):
        return {"open": "invalid_handle"}
    if not fits(size, case["backend_limit"]):
        return {"open": "queued", "event": terminal_event("ENOTSUP")}
    error = backend_budget(case)
    if error:
        return {"open": "queued", "event": terminal_event(error)}
    return {"open": "queued"}


def resize(case):
    width, height = case["size"]
    error = resize_error((width, height))
    if error:
        # The event carries the Linux errno in its first 24-bit field.
        linux_errno = {"EINVAL": 22, "EOVERFLOW": 75}
        return (5 << 48) | (linux_errno[error] << 24)
    return (3 << 48) | (width << 24) | height


def present(case):
    if not case.get("live_handle", True):
        return {"result": "-EBADF"}
    width, height = case["size"]
    if not width or not height:
        return {"result": "-EINVAL"}
    stride = width * 4
    if height > MAX_U64 // stride:
        return {"result": "-EOVERFLOW"}
    length = height * stride
    if length > MAX_BYTES:
        return {"result": "-EMSGSIZE"}
    if case["length"] != length:
        return {"result": "-EINVAL"}

    charge = length + case.get("overhead", 0)
    if charge > case.get("transport_limit", MAX_U64):
        return {"result": "-EOVERFLOW"}
    if not case.get("connected", True):
        return {"result": "-EPIPE"}
    budget = case["budget"]
    if charge > budget:
        return {"result": "-ENOSPC"}
    if charge > budget - case.get("occupied", 0) or not case.get("slot_available", True):
        return {"result": "-EAGAIN"}
    return {"result": 0, "stride": stride, "length": length}


def display(case):
    if not fits(case["drawable"], case["drawable_limit"]):
        return terminal_event("ENOTSUP")
    tiled = not fits(case["source"], case["texture_limit"])
    if tiled and not case.get("exact_tiling", False):
        return terminal_event("ENOTSUP")
    error = backend_budget(case)
    if error:
        return terminal_event(error)
    return {
        "displayed_source": case["source"],
        "drawable": case["drawable"],
        "tiled": tiled,
    }


def main():
    groups = {"open": open_window, "resize": resize, "present": present, "display": display}
    vectors = json.loads(Path(__file__).with_name("vectors.json").read_text(encoding="utf-8"))
    count = 0
    for group, check in groups.items():
        for case in vectors[group]:
            actual = check(case)
            if actual != case["expect"]:
                raise SystemExit(f"{group}/{case['name']}: expected {case['expect']!r}, got {actual!r}")
            count += 1
    print(f"Checked {count} frame and window size vectors")


if __name__ == "__main__":
    main()
