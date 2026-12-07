"""Compiler scaling benchmark; the historical two-binary audit remains available."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time


def write_project_manifest(path, sources, libraries=(), *, name=None):
    """Write an ordered v2 project descriptor for a generated source graph."""
    manifest = {"format": "agentlang.project/v2", "sources": list(sources)}
    if libraries:
        manifest["libraries"] = list(libraries)
    if name is not None:
        manifest["name"] = name
    data = (json.dumps(manifest, separators=(",", ":")) + "\n").encode("utf-8")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return data


def historical(argv):
    parser = argparse.ArgumentParser(description="Compare two compiler builds on the original audit cases")
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args(argv)
    os.sched_setaffinity(0, {args.cpu})
    tools = {"before": args.before.resolve(), "after": args.after.resolve()}
    cases = {
        "2500_functions_and_calls": "\n".join(f"fn work_{i}() -> void {{}}" for i in range(2500))
            + "\n" + "\n".join(f"work_{i}();" for i in range(2500)),
        "4096_mixed_variants": "enum Choice {\n"
            + ",\n".join(f"V{i}" + ("(u32)" if i % 2 else "") for i in range(4096))
            + ',\n}\nprintln("checked");',
    }
    report = {"cpu": args.cpu, "rounds": 8, "warmup": 2, "cases": {},
              "binary_sha256": {k: hashlib.sha256(path.read_bytes()).hexdigest() for k, path in tools.items()}}
    with tempfile.TemporaryDirectory() as tmp:
        for name, source in cases.items():
            file = Path(tmp, name + ".al")
            file.write_text(source)
            samples = {key: [] for key in tools}
            hashes = set()
            for i in range(10):
                for key in (("after", "before") if i % 2 else ("before", "after")):
                    start = time.monotonic_ns()
                    check = subprocess.run([tools[key], "--json", "check", file], stdout=subprocess.PIPE)
                    elapsed = time.monotonic_ns() - start
                    result = json.loads(check.stdout)
                    if check.returncode or not result["ok"] or result["result"]["errors"]:
                        raise ValueError(f"{name} {key}: {result.get('error') or result['result']}")
                    hashes.add(result["result"]["ir_hash"])
                    if i >= 2:
                        samples[key].append(elapsed / 1e6)
            if len(hashes) != 1:
                raise ValueError(f"{name}: the compiler builds produced different IR hashes: {hashes}")
            report["cases"][name] = {"source_sha256": hashlib.sha256(file.read_bytes()).hexdigest(),
                                     "ir_hash": hashes.pop(), "samples_ms": samples,
                                     "median_ms": {key: statistics.median(xs) for key, xs in samples.items()}}
    print(json.dumps(report, indent=2))


def historical_invocation(argv):
    # argparse allowed --cpu before, between or after the two compiler paths.
    operands = 0
    args = iter(argv)
    for arg in args:
        if arg == "--cpu":
            next(args, None)
        elif arg.startswith("--cpu="):
            continue
        elif arg == "--":
            operands += sum(1 for _ in args)
            break
        elif arg != "-" and arg.startswith("-"):
            return False
        else:
            operands += 1
    return operands == 2


if __name__ == "__main__":
    if historical_invocation(sys.argv[1:]):
        historical(sys.argv[1:])
    else:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from compiler_scaling import main
        main()
