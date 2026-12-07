#!/usr/bin/env python3
"""Exercise bench_host's owned values with a real cell and with digest unit checks."""

import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"
SOURCES = ["guard", "domain", "arena", "bytes", "reflect", "json", "platform", "resource", "host"]


def run(command, *, env=None):
    result = subprocess.run([str(x) for x in command], cwd=ROOT, text=True,
                            capture_output=True, env=env)
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {shlex.join(map(str, command))}\n"
                           f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}")
    return result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--asan", action="store_true", help="instrument host, tests and cell with ASan/UBSan")
    parser.add_argument("--agentlang", default=os.environ.get("AGENTLANG", ROOT / "compiler/target/debug/agentlang"))
    args = parser.parse_args()
    cc = shlex.split(os.environ.get("CC", "cc"))
    flags = ["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]
    flags += (["-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=all",
               "-fno-omit-frame-pointer"] if args.asan else ["-O2"])
    env = os.environ.copy()
    if args.asan:
        env["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1:abort_on_error=1"
        env["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"

    with tempfile.TemporaryDirectory(prefix="agentlang-bench-host-") as temp:
        temp = Path(temp)
        bundle = temp / "owned.albundle"
        run([args.agentlang, "--json", "build", HERE / "owned_state.al", "-o", bundle])
        cell = temp / "owned.so"
        run(cc + flags + ["-fPIC", "-shared", "-fvisibility=hidden", "-fno-strict-aliasing",
                          "-ffp-contract=off", bundle / "generated.c", "-o", cell])
        includes = ["-I", RUNTIME / "include", "-I", ROOT / "bench/ref"]
        runtime = [RUNTIME / "src" / f"{name}.c" for name in SOURCES]
        runtime += [ROOT / "providers/event/event.c"]
        host, unit = temp / "bench_host", temp / "test_digest"
        link_flags = ["-pthread", "-ldl", "-lm"]
        # A non-PIE sanitizer executable avoids shadow-address collisions on Linux.
        if args.asan:
            link_flags.append("-no-pie")
        for source, output in [(ROOT / "bench/harness/bench_host.c", host),
                               (HERE / "test_digest.c", unit)]:
            run(cc + flags + includes + [source] + runtime + ["-o", output] + link_flags)

        run([unit], env=env)
        step = json.loads(run([host, "step", cell, "--validate", 3, "--warmup", 2,
                               "--steps", 3, "--samples", 2, "--post-validate", 1], env=env))
        assert step["mode"] == "step" and step["result"] == 325296, step
        assert step["result_final"] == 1235196 and len(step["ns_per_step"]) == 2, step
        domain = json.loads(run([host, "domain", cell, "--validate", 1, "--warmup", 1,
                                 "--steps", 1, "--samples", 2], env=env))
        assert domain["result"] == domain["result_final"] == 123170, domain
        clone = json.loads(run([host, "clone", cell, "--runs", 3], env=env))
        assert clone["mode"] == "clone" and clone["runs"] == 3, clone
        assert clone["clone_bytes"] > 0 and len(clone["clone_ns"]) == 3, clone
    print(f"bench_host owned-state checks passed ({'ASan/UBSan' if args.asan else 'normal'})")


if __name__ == "__main__":
    main()
