#!/usr/bin/env python3
"""Exercise a generated A94 checkout through the CLI and a standalone host."""

import json
import os
from pathlib import Path
import resource
import shutil
import subprocess
import sys
import tempfile

from check import MIB, json_bytes, make_project, pad, project_inputs, require


QUOTA = "ZORN_PROJECT_INPUT_BYTES"
FORMAT = "zorn.project/v3"
STATE = "struct State { count: i64 }\n"
CELL = """cell counter { state: State; }
fn counter.init() -> State { return State { count: 0 }; }
fn counter.step(inout s: State, _dt: f64) -> void { s.count += lib64::delta(); }
"""
BASE_CELL = CELL.replace("lib64::delta()", "2")


def cli(binary, cwd, *args, status=0, quota=None):
    env = dict(os.environ, ZORN_RUNTIME_DIR=str(cwd / "rt"))
    env.pop(QUOTA, None)
    if quota is not None:
        env[QUOTA] = str(quota)
    proc = subprocess.run([binary, "--json", *args], cwd=cwd, env=env,
                          capture_output=True, timeout=120)
    require(proc.returncode == status,
            f"{args}: exit {proc.returncode}, {proc.stdout!r} {proc.stderr!r}")
    reply = json.loads(proc.stdout)
    require(reply["ok"] == (status == 0) and reply["command"] == args[0], f"{args}: {reply}")
    return reply


def make_large(root):
    root.mkdir()
    (root / "libs").mkdir()
    (root / "generated").mkdir()
    names = [f"lib{i:02}" for i in range(66)]
    modules = {}
    for i, name in enumerate(names):
        body = "return lib00::delta();" if i == 64 else f"return {i + 2};"
        function = "delta() -> i64 { " + body + " }\n"
        modules[name] = f"pub fn {name}::{function}"
        prefix = "import lib00;\n" if i == 64 else ""
        (root / "libs" / f"{name}.zorn").write_text(prefix + "pub fn " + function)
        document = {"format": FORMAT, "name": name, "version": "1.0.0", "sources": [f"{name}.zorn"]}
        if i == 64:
            document["libraries"] = ["lib00.zornproj", "lib65.zornproj"]
        (root / "libs" / f"{name}.zornproj").write_bytes(json_bytes(document))
    imports = names[64::-1]
    root_items = [STATE]
    (root / "z-imports.zorn").write_text("".join(f"import {name};\n" for name in imports) + STATE)
    members = ["z-imports.zorn"]
    # Reverse the lexical order so sorting the member list changes the IR.
    for i in range(256, -1, -1):
        member = f"generated/f{i:03}.zorn"
        decl = f"fn generated_{i:03}() -> i64 {{ return {i}; }}\n"
        (root / member).write_bytes(pad(decl.encode(), 34 * 1024))
        members.append(member)
        root_items.append(decl)
    (root / "a-cell.zorn").write_text(CELL)
    members.append("a-cell.zorn")
    root_items.append(CELL)
    document = {
        "format": FORMAT, "sources": members,
        "libraries": [f"libs/{name}.zornproj" for name in names[:-1]],
        "requires": [{"name": name, "version": "1.0.0"} for name in names],
    }
    (root / "app.zornproj").write_bytes(pad(json_bytes(document), 65_537))
    # lib00 is visited through lib64 before the other root imports. lib65 is only listed.
    order = [names[0], *imports[:-1]]
    flat = "".join(modules[name] for name in order) + "".join(root_items)
    (root / "flat.zorn").write_text(flat)
    # This is deliberately neither listed nor readable as source.
    with (root / "asset.bin").open("wb") as asset:
        asset.truncate(9 * MIB)
    return len(order) + len(root_items) + 2  # CELL has three declarations.


def check_old_ceiling(binary, root):
    root.mkdir()
    (root / "rest.zorn").write_text(BASE_CELL)
    (root / "app.zornproj").write_bytes(json_bytes(
        {"format": FORMAT, "sources": ["padded.zorn", "rest.zorn"]}))
    old = 8 * MIB
    hashes = []
    for size in (old - 1, old, old + 1):
        (root / "padded.zorn").write_bytes(pad(STATE.encode(), size - len(BASE_CELL)))
        hashes.append(cli(binary, root, "check", "app.zornproj")["result"]["ir_hash"])
    require(len(set(hashes)) == 1, "whitespace near the old 8 MiB boundary changed IR")


def check_quota(binary, root):
    project = make_project(root, "aggregate-source")
    limit = 6 * MIB
    out = root / "existing.zornbundle"
    out.mkdir()
    sentinel = out / "source.zorn"
    sentinel.write_bytes(b"previous build\n")
    before = set(root.iterdir())
    failure = cli(binary, root, "build", project.name, "-o", out.name, status=3, quota=limit)
    require(failure["error"]["code"] == "E_INPUT_RESOURCE", failure)
    require(failure["error"]["details"] == {
        "path": "libs/lib01.zorn", "reason": "quota", "kind": "input_bytes",
        "limit": limit, "observed": limit + 1, "index": 0,
    }, failure)
    require(sentinel.read_bytes() == b"previous build\n" and set(out.iterdir()) == {sentinel}, failure)
    require(set(root.iterdir()) == before, "quota failure left a new output or staging directory")


def check_large(binary, root):
    declarations = make_large(root)
    snapshot = project_inputs(root / "app.zornproj")
    source_bytes = sum(len(source) for _, sources, _ in snapshot.values() for source in sources)
    manifest_bytes = sum(len(raw) for raw, _, _ in snapshot.values())
    input_bytes = source_bytes + manifest_bytes
    members = sum(len(sources) for _, sources, _ in snapshot.values())
    libraries = len(snapshot) - 1
    require(source_bytes > 8 * MIB and libraries == 66 and members == 325, "fixture did not cross retired limits")
    del snapshot
    packed = cli(binary, root, "pack", "app.zornproj", quota=input_bytes)["result"]
    base = packed["ir_hash"]
    require(cli(binary, root, "check", "app.zornproj")["result"]["ir_hash"] == base, "check hash")
    cli(binary, root, "check", "app.zornproj", status=3, quota=input_bytes - 1)
    project_ir = cli(binary, root, "ir", "app.zornproj")["result"]
    flat_ir = cli(binary, root, "ir", "flat.zorn")["result"]
    require(project_ir["ir"] == flat_ir["ir"] and project_ir["ir_hash"] == flat_ir["ir_hash"] == base,
            "project and independently flattened source differ")
    require(len(project_ir["ir"]["tree"]["kind"]["program"]) == declarations, "checked declaration count")
    bundle = cli(binary, root, "build", "app.zornproj")["result"]
    require(bundle["ir_hash"] == base, "build hash")
    require((root / "app.zornbundle/source.zorn").read_text() == packed["text"], "pack and build source differ")

    shutil.copytree(root, root.parent / "before", ignore=shutil.ignore_patterns("*.zornbundle", "asset.bin"))
    running = cli(binary, root, "run", "app.zornproj", "--detach", "--paused")["result"]
    target = running["socket"]
    try:
        require(running["ir_hash"] == base, "run hash")
        cli(binary, root, "tick", target)
        require(cli(binary, root, "state", target, "--path", "count")["result"]["value"] == 2, "base behavior")
        lib = root / "libs/lib00.zorn"
        lib.write_text(lib.read_text().replace("return 2;", "return 3;"))
        patch = cli(binary, root, "diff", "../before/app.zornproj", "app.zornproj",
                    quota=2 * input_bytes)["result"]
        require(patch["base_ir_hash"] == base and patch["changed"] == ["lib00::delta"], patch)
        (root / "saved.json").write_bytes(json_bytes({
            "ok": True, "command": "managed", "diagnostics": [],
            "result": {"text": packed["text"], "ir_hash": base, "commit_id": 7},
        }))
        prepared = cli(binary, root, "prepare", "saved.json", "../before/app.zornproj", "app.zornproj",
                       quota=2 * input_bytes)["result"]
        require(prepared == {"base_commit": 7, "base_ir_hash": base, "source": patch["text"]}, prepared)
        applied = cli(binary, root, "apply", target, "app.zornproj", "--base", base, "--probation-ticks", "0")["result"]
        require(applied["changed"] == ["lib00::delta"], applied)
        require(cli(binary, root, "source", target)["result"]["ir_hash"] == patch["ir_hash"], "live edited hash")
        cli(binary, root, "tick", target)
        require(cli(binary, root, "state", target, "--path", "count")["result"]["value"] == 5,
                "edited behavior and preserved state")
    finally:
        cli(binary, root, "stop", target)

    # A cycle closes at a library import, with its original path and position.
    lib.write_text("import lib64;\n" + lib.read_text())
    manifest = root / "libs/lib00.zornproj"
    document = json.loads(manifest.read_bytes())
    document["libraries"] = ["lib64.zornproj"]
    manifest.write_bytes(json_bytes(document))
    cycle = cli(binary, root, "check", "app.zornproj", status=1)["diagnostics"][0]
    require(cycle["code"] == "E_IMPORT_CYCLE" and cycle["details"]["cycle"] == ["lib64", "lib00", "lib64"],
            cycle)
    require(cycle["span"] == {"file": "libs/lib00.zorn", "start": 7, "end": 12,
                              "line": 1, "end_line": 1, "col": 8, "end_col": 13}, cycle)
    print(json.dumps({"input_bytes": input_bytes, "source_bytes": source_bytes,
                      "manifest_bytes": manifest_bytes, "asset_bytes": (root / "asset.bin").stat().st_size,
                      "source_members": members, "library_projects": libraries,
                      "checked_declarations": declarations,
                      "peak_child_rss_kib": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss}))


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    # Keep the host socket below Linux's 108-byte limit, independent of TMPDIR.
    with tempfile.TemporaryDirectory(prefix="zorn-a85-", dir="/tmp") as tmp:
        root = Path(tmp)
        check_old_ceiling(binary, root / "boundary")
        check_quota(binary, root / "quota")
        check_large(binary, root / "large")
