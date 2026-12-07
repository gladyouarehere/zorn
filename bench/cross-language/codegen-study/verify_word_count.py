#!/usr/bin/env python3
"""Validate the checked unsigned-subtraction alternative on the production word-count app."""

import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from attribute import COMPILERS, cross, steady
from rotation import balanced_order
import word_count_bench as wc


def compiler_wrapper(out, cc):
    wrapper = out / f"{cc}-direct-unsigned-sub"
    receipt = wrapper.with_suffix(".sha256")
    wrapper.write_text(f"""#!{sys.executable}
import hashlib
import os
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, {str(HERE)!r})
from attribute import direct_unsigned_sub

if 'generated.c' in sys.argv[1:]:
    header = Path('agentlang_rt.h')
    header.write_text(direct_unsigned_sub(header.read_text()))
    Path({str(receipt)!r}).write_text(hashlib.sha256(header.read_bytes()).hexdigest())
os.execvp({cc!r}, [{cc!r}, *sys.argv[1:]])
""")
    wrapper.chmod(0o700)
    return wrapper, receipt


def measure(out, cli):
    runtime = out / "runtime"
    wc.run_checked("make", "-C", cross.ROOT / "runtime", f"BUILD={runtime}", "CC=gcc", "all")
    env = {**os.environ, "AGENTLANG_HOST": str(runtime / "agentlang-host"),
           "AGENTLANG_RUNTIME_DIR": str(out / "rt")}
    project = cross.ROOT / "examples/word-count/word-count.alproj"
    launcher = out / "measure"
    wc.run_checked("gcc", *steady.HOST_FLAGS, wc.SRC / "measure.c", "-pthread", "-o", launcher)
    builds, commands = {}, {}
    for cc in COMPILERS:
        wrapper, receipt = compiler_wrapper(out, cc)
        for variant, compiler in (("baseline", cc), ("direct_unsigned_sub", wrapper)):
            label = f"{cc}/{variant}"
            bundle = out / f"{cc}-{variant}.albundle"
            wc.run_checked(cli, "--json", "build", project, "-o", bundle, env={**env, "CC": str(compiler)})
            manifest = json.loads((bundle / "manifest.json").read_text())
            builds[label] = {key: manifest[key] for key in ("ir_hash", "bundle_hash", "build")}
            if variant != "baseline":
                builds[label]["patched_header_sha256"] = receipt.read_text()
            commands[label] = [cli, "run", bundle, "--", "input.txt"]

    work = out / "files"
    work.mkdir()
    valid = wc.fixture(work / "input.txt", work / "expected.txt", wc.MIB, wc.CASES[1])
    order = []
    samples = {label: [] for label in commands}
    for i in range(4 * len(commands)):
        labels = balanced_order(list(commands), i)
        order.append(labels)
        for label in labels:
            samples[label].append(wc.sample("agentlang", commands[label], launcher, work, env, valid["output_sha256"]))

    # A truncated multibyte word exercises the application's failure path.
    (work / "input.txt").write_bytes(b"valid \xe2\x82")
    errors = {}
    for label, command in commands.items():
        proc = subprocess.run(command, env={**env, "AGENTLANG_FILES_ROOT": str(work)}, capture_output=True, timeout=30)
        if proc.returncode != 1 or proc.stdout or b"input is not valid UTF-8" not in proc.stderr:
            raise ValueError(f"{label}: invalid UTF-8 produced {proc.returncode}, {proc.stdout!r}, {proc.stderr!r}")
        errors[label] = {"exit": proc.returncode, "stderr": proc.stderr.decode().strip()}
    return {"fixture": valid, "builds": builds, "order": order, "samples": samples,
            "median_wall_ns": {label: statistics.median(s["wall_ns"] for s in runs)
                               for label, runs in samples.items()}, "invalid_utf8": errors}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    cpu = steady.pick_cpu()
    os.sched_setaffinity(0, {cpu})
    with tempfile.TemporaryDirectory(prefix="word-count-ablation-") as temp:
        report = measure(Path(temp), steady.find_agentlang(None))
    report["conditions"] = cross.conditions(cpu)
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
