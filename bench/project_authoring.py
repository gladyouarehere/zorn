"""Warm-file, fresh-process v0.3 work-queue timings; no running cell or privileged endpoint."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from time import monotonic_ns

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("ZORN", ROOT / "compiler/target/release/zorn")).resolve()
ORACLE = ROOT / "tests/projects/work_queue"
SAMPLES = 21


def main():
    contract = json.loads((ORACLE / "expectations.json").read_bytes())
    seed = contract["seed"]["ir_hash"]
    source = ORACLE / contract["program"]
    text = source.read_text(encoding="utf-8")
    project = ROOT / contract["project"]
    edit = contract["edit"]
    with tempfile.TemporaryDirectory() as tmp:
        workspace = Path(tmp) / "edited"
        shutil.copytree(project.parent, workspace)
        member = workspace / edit["member"]
        before = member.read_text(encoding="utf-8")
        old, new = ("\n".join(edit[k]) for k in ("old", "new"))
        if before.count(old) != 1:
            raise ValueError(f"documented FIFO edit no longer matches {member}")
        member.write_text(before.replace(old, new), encoding="utf-8")
        cases = [
            ("check_file", ["check", source], {"ir_hash": seed}),
            ("check_project", ["check", project], {"ir_hash": seed}),
            ("pack_project", ["pack", project], {"ir_hash": seed, "text": text}),
            ("diff_project", ["diff", source, workspace / project.name],
             {"base_ir_hash": seed, "ir_hash": edit["ir_hash"], "reordered": False}),
            ("build_project", ["build", project, "-o", Path(tmp) / "fifo.zornbundle"], {"ir_hash": seed}),
        ]
        timings = {name: [] for name, _, _ in cases}
        for n in range(SAMPLES + 1):  # Discard one warm-up per case and rotate the starting case.
            start = n % len(cases)
            for name, args, expected in cases[start:] + cases[:start]:
                t = monotonic_ns()
                data = subprocess.check_output([BIN, "--json", *args])
                elapsed = monotonic_ns() - t
                reply = json.loads(data)
                if not reply["ok"] or any(reply["result"][key] != val for key, val in expected.items()):
                    raise ValueError(f"{name} diverged from the independent FIFO oracle: {reply}")
                if n:
                    timings[name].append(elapsed)
    columns = {name: sorted(values) for name, values in timings.items()}
    print(json.dumps({"samples_per_case": SAMPLES, "base_ir_hash": seed, "edited_ir_hash": edit["ir_hash"],
                      "median_ns": {k: v[10] for k, v in columns.items()},
                      "p95_ns": {k: v[19] for k, v in columns.items()}}))


if __name__ == "__main__":
    main()
