#!/usr/bin/env python3
"""Multi-file project scenarios for the work queue (DESIGN.md §10.1); run by ./run.sh.

The reference is the hand-written single-file oracle tests/projects/work_queue/expected.zorn with
its pinned hashes and expectations.json. Nothing here regenerates it from the packer. Each
scenario prints one `PASS projects: <name>` line; the first failed check prints `FAIL: ...` and
exits 1. Exit 77 skips the suite when the host's native profile is not admitted.

Environment (from run.sh and common.sh): ZORN, E2E_TMP, ZORN_RUNTIME_DIR, and the
CLI's own variables such as ZORN_HOST.
"""

import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
ZORN = os.environ["ZORN"]
HOST = Path(os.environ["ZORN_HOST"])
TMP = Path(os.environ["E2E_TMP"])
RUNTIME = Path(os.environ["ZORN_RUNTIME_DIR"])
sys.path.insert(0, str(HERE.parent / "lib"))
from runtime_cleanup import owned_host
EXAMPLE = ROOT / "examples/work-queue"
ORACLE_DIR = ROOT / "tests/projects/work_queue"
EXPECT = json.loads((ORACLE_DIR / "expectations.json").read_text(encoding="utf-8"))
ORACLE = (ORACLE_DIR / EXPECT["program"]).read_text(encoding="utf-8")
SEED = EXPECT["seed"]
EDIT = EXPECT["edit"]
MANIFEST = "queue.zornproj"
OPERATIONS = "queue/operations.zorn"
I64_MAX = 2**63 - 1

# A deliberately faulty code-only edit for trap_site: the stored job id overflows for i64::MAX.
TRAP_OLD = "    q.items[tail] = job;\n"
TRAP_NEW = "    q.items[tail] = job + 1;\n"
# Capacity 4 -> 8 for migration_restart: (member, old, new, occurrences).
CAPACITY_EDIT = [
    ("types.zorn", "items: [i64; 4]", "items: [i64; 8]", 1),
    ("types.zorn", "Capacity is 4 jobs", "Capacity is 8 jobs", 1),
    (OPERATIONS, "return 4usize;", "return 8usize;", 1),
    ("cell.zorn", "4usize", "8usize", 2),
    ("cell.zorn", "[0; 4]", "[0; 8]", 1),
]


class Failure(Exception):
    pass


class Skip(Exception):
    pass


def check(cond, what, detail=None):
    if not cond:
        raise Failure(what if detail is None else f"{what}: {json.dumps(detail, sort_keys=True, default=str)}")


def passed(name, detail):
    print(f"PASS projects: {name}: {detail}", flush=True)


# ---- CLI ----------------------------------------------------------------------------------------

def cli(*args, cwd=TMP, json_mode=True):
    """Runs the CLI; returns (exit code, the single JSON envelope or raw stdout bytes)."""
    argv = [ZORN] + (["--json"] if json_mode else []) + [str(a) for a in args]
    proc = subprocess.run(argv, capture_output=True, cwd=cwd, timeout=300)
    if not json_mode:
        return proc.returncode, proc.stdout
    try:
        envelope = json.loads(proc.stdout)  # rejects trailing data: exactly one JSON value
    except (json.JSONDecodeError, UnicodeDecodeError) as err:
        raise Failure(f"`zorn {' '.join(map(str, args))}` printed no single JSON object "
                      f"(exit {proc.returncode}): {err}; stdout={proc.stdout!r} stderr={proc.stderr!r}")
    check(isinstance(envelope, dict) and envelope.get("command"), "JSON envelope", envelope)
    return proc.returncode, envelope


def ok(rc, envelope, what):
    check(rc == 0 and envelope.get("ok") is True, f"{what} failed (exit {rc})", envelope)
    return envelope["result"]


def refused(rc, envelope, code, what, exit_code=1):
    check(rc == exit_code and envelope.get("ok") is False and envelope["error"]["code"] == code,
          f"{what}: expected {code} with exit {exit_code}, got exit {rc}", envelope)
    return envelope


def run_detached(*args, cwd=TMP):
    rc, env = cli("run", *args, "--detach", cwd=cwd)
    if rc != 0 and env.get("error", {}).get("code") == "E_TARGET_UNSUPPORTED" \
            and env["error"].get("details", {}).get("reason") == "native_stack_unqualified":
        raise Skip("zorn-host profile not admitted (E_TARGET_UNSUPPORTED, tk-53b022)")
    result = ok(rc, env, f"run {' '.join(map(str, args))}")
    STARTED.add(result["pid"])
    check(Path(result["runtime_dir"]) == RUNTIME and Path(f"/proc/{result['pid']}/exe").samefile(HOST),
          "detached cell runs on the selected host in this suite's runtime", result)
    return result


STARTED = set()


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    # A zombie still answers kill(0); it is gone for our purposes.
    try:
        return Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1][0] != "Z"
    except (OSError, IndexError):
        return True


def wait_gone(pid, what):
    deadline = time.monotonic() + 10
    while alive(pid):
        check(time.monotonic() < deadline, f"{what}: process {pid} is still running")
        time.sleep(0.05)


def stop(target):
    pid = int(target.rsplit("-", 1)[1])
    result = ok(*cli("stop", target), f"stop {target}")
    check(result.get("stopped") is True, f"stop {target}", result)
    wait_gone(pid, f"stop {target}")


def call(target, entry, *args):
    return ok(*cli("call", target, entry, *[json.dumps(a) for a in args]),
              f"call {target} {entry} {' '.join(map(json.dumps, args))}")


def state(target):
    return ok(*cli("state", target), f"state {target}")["value"]


def inspect(target):
    return ok(*cli("inspect", target, "--brief"), f"inspect {target}")


def source(target):
    return ok(*cli("source", target), f"source {target}")


def fingerprint(target):
    live = inspect(target)
    hist = ok(*cli("history", target), f"history {target}")["entries"]
    return {"generation": live["generation"], "ir_hash": live["ir_hash"], "tick": live["tick"],
            "status": live["status"], "last_fault": live["last_fault"], "state": state(target),
            "history": hist}


# ---- workspaces and inputs ----------------------------------------------------------------------

def members(manifest):
    return json.loads(Path(manifest).read_text(encoding="utf-8"))["sources"]


def workspace(*parts):
    """Copies the manifest and exactly its members to TMP/ws/<parts...>/work-queue."""
    dst = TMP.joinpath("ws", *parts, "work-queue")
    (dst / "queue").mkdir(parents=True)
    shutil.copyfile(EXAMPLE / MANIFEST, dst / MANIFEST)
    for member in members(EXAMPLE / MANIFEST):
        shutil.copyfile(EXAMPLE / member, dst / member)
    return dst


def replace(text, old, new, count, what):
    check(text.count(old) == count, f"{what}: {old!r} occurs {text.count(old)} times, expected {count}")
    return text.replace(old, new)


def edit_member(ws, member, old, new, count=1):
    path = ws / member
    path.write_text(replace(path.read_text(encoding="utf-8"), old, new, count, member), encoding="utf-8")


def documented_edit():
    return "\n".join(EDIT["old"]), "\n".join(EDIT["new"])


def snapshot_inputs():
    digests = {}
    for base in (EXAMPLE, ORACLE_DIR, HERE):
        for path in sorted(base.rglob("*")):
            if "__pycache__" in path.parts:
                continue
            digests[str(path.relative_to(ROOT))] = (
                hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "dir")
    return digests


def pack(manifest, cwd=TMP):
    result = ok(*cli("pack", manifest, cwd=cwd), f"pack {manifest}")
    rc, text = cli("pack", manifest, cwd=cwd, json_mode=False)
    check(rc == 0 and text.decode("utf-8") == result["text"], f"pack {manifest}: text output equals JSON result.text")
    return result


def fill(template, target):
    live = ok(*cli("inspect", target), f"inspect {target}")
    hashes = {t["name"]: h for h, t in live["manifest"]["types"].items()}
    text = template.read_text(encoding="utf-8").replace("{{ir_hash}}", live["ir_hash"])
    return re.sub(r"\{\{type_hash:([^{}]+)\}\}", lambda m: hashes[m.group(1)], text)


# ---- scenarios ----------------------------------------------------------------------------------

def oracle_hashes():
    ir = ok(*cli("ir", ORACLE_DIR / EXPECT["program"]), "ir expected.zorn")
    for key in ("ir_hash", "state_type", "state_type_hash"):
        check(ir[key] == SEED[key], f"pinned oracle {key}", {"actual": ir[key], "pinned": SEED[key]})
    rc, text = cli("pack", EXAMPLE / MANIFEST, json_mode=False)
    check(rc == 0 and text == ORACLE.encode("utf-8"), "pack queue.zornproj prints expected.zorn byte for byte",
          {"exit": rc, "bytes": len(text)})
    packed = ok(*cli("pack", EXAMPLE / MANIFEST), "pack --json queue.zornproj")
    check(packed == {"text": ORACLE, "ir_hash": SEED["ir_hash"]}, "pack --json result is {text, ir_hash}",
          {k: v for k, v in packed.items() if k != "text"})
    rc, env = cli("check", EXAMPLE / MANIFEST)
    checked = ok(rc, env, "check queue.zornproj")
    check(env["diagnostics"] == [] and checked["ir_hash"] == SEED["ir_hash"] and checked["kind"] == "program",
          "check queue.zornproj: no diagnostics, pinned ir_hash", env)
    passed("oracle_hashes", f"pack == expected.zorn ({len(text)} bytes), ir_hash {SEED['ir_hash']}")


def artifact_parity():
    project_ir = ok(*cli("ir", EXAMPLE / MANIFEST), "ir queue.zornproj")
    single_ir = ok(*cli("ir", ORACLE_DIR / EXPECT["program"]), "ir expected.zorn")
    strip = lambda r: {k: v for k, v in r.items() if k != "file"}  # noqa: E731 - the input path itself
    check(strip(project_ir) == strip(single_ir), "ir: canonical IR, manifest and every hash are equal",
          sorted(k for k in project_ir if project_ir.get(k) != single_ir.get(k)))

    single_dir = TMP / "single"
    single_dir.mkdir()
    (single_dir / "work_queue.zorn").write_text(ORACLE, encoding="utf-8")
    single = ok(*cli("build", single_dir / "work_queue.zorn", "-o", single_dir / "work_queue.zornbundle"),
                "build expected.zorn")

    # Default output from another cwd: next to the manifest, named after its stem.
    ws_a = workspace("a")
    rel = ws_a.relative_to(TMP)
    from_tmp = ok(*cli("build", rel / MANIFEST, cwd=TMP), "build ws/a/.../queue.zornproj")
    check(from_tmp["dir"] == str(rel / "queue.zornbundle") and (ws_a / "queue.zornbundle").is_dir(),
          "build queue.zornproj defaults to queue.zornbundle next to the manifest", from_tmp)
    # Relocated, deeper workspace, built from the manifest directory itself.
    ws_b = workspace("b", "nested", "deeper")
    from_ws = ok(*cli("build", MANIFEST, cwd=ws_b), "build queue.zornproj in its own directory")
    check(from_ws["dir"] == "queue.zornbundle" and (ws_b / "queue.zornbundle").is_dir(),
          "build queue.zornproj in the manifest directory writes ./queue.zornbundle", from_ws)
    stray = [str(p) for p in TMP.rglob("*.zornbundle")
             if p not in (ws_a / "queue.zornbundle", ws_b / "queue.zornbundle", single_dir / "work_queue.zornbundle")]
    check(stray == [], "no other bundle was written", stray)

    keys = ("bundle_hash", "ir_hash", "state_type", "state_type_hash", "cell_name")
    for name, result in (("project from another cwd", from_tmp), ("relocated project", from_ws)):
        check({k: result[k] for k in keys} == {k: single[k] for k in keys}, f"{name}: build facts equal single-file",
              {"project": {k: result[k] for k in keys}, "single": {k: single[k] for k in keys}})
    single_bundle = single_dir / "work_queue.zornbundle"
    files = sorted(p.name for p in single_bundle.iterdir())
    for bundle in (ws_a / "queue.zornbundle", ws_b / "queue.zornbundle"):
        check(sorted(p.name for p in bundle.iterdir()) == files, f"{bundle.name} file list", files)
        for name in files:
            check((bundle / name).read_bytes() == (single_bundle / name).read_bytes(),
                  f"{bundle.relative_to(TMP)}/{name} equals the single-file bundle's")
    check((single_bundle / "source.zorn").read_text(encoding="utf-8") == ORACLE, "bundle source.zorn is expected.zorn")
    check(hashlib.sha256((single_bundle / "ir.json").read_bytes()).hexdigest() == SEED["ir_hash"],
          "sha256(ir.json) is the pinned ir_hash")
    # The program's own comments name the member files, so look for what only the build knows.
    names = [MANIFEST, str(TMP), str(rel), "nested/deeper"]
    for bundle in (ws_a / "queue.zornbundle", ws_b / "queue.zornbundle"):
        for name in files:
            if name.endswith(".so"):
                continue
            body = (bundle / name).read_text(encoding="utf-8")
            check(not any(n in body for n in names), f"{name}: no manifest, member or workspace path in the artifact",
                  [n for n in names if n in body])
    passed("artifact_parity", f"bundle_hash {single['bundle_hash']} for project and single file; "
                              f"{len(files)} bundle files identical")
    return ws_a, single_dir


class Pair:
    """A project-built and a single-file cell driven through the same steps."""

    def __init__(self, ws, single_dir):
        self.ws = ws
        self.single_dir = single_dir
        project = run_detached(MANIFEST, "--paused", cwd=ws)
        single = run_detached(single_dir / "work_queue.zorn", "--paused")
        keys = ("cell_name", "ir_hash", "state_type", "state_type_hash", "bundle_hash")
        check({k: project[k] for k in keys} == {k: single[k] for k in keys}, "run: project and single-file cells agree",
              {"project": project, "single": single})
        check(project["ir_hash"] == SEED["ir_hash"], "running seed ir_hash", project)
        self.ids = {"project": project["id"], "single": single["id"]}
        self.pid = project["pid"]
        self.texts = {"seed": ORACLE, "edit": replace(ORACLE, *documented_edit(), 1, "expected.zorn")}
        self.edit_gen = None

    def step(self, step):
        if "call" in step:
            entry = EXPECT["entries"][step["call"]]
            results = {k: call(t, step["call"], *step["args"]) for k, t in self.ids.items()}
            for kind, result in results.items():
                check(result["type"] == entry["result"]
                      and json.dumps(result["value"], sort_keys=True) == json.dumps(step["value"], sort_keys=True),
                      f"{kind}: call {step['call']} {step['args']}", {"actual": result, "expected": step["value"]})
        elif "state" in step:
            for kind, target in self.ids.items():
                actual = state(target)
                check(json.dumps(actual, sort_keys=True) == json.dumps(step["state"], sort_keys=True),
                      f"{kind}: state", {"actual": actual, "expected": step["state"]})
        elif "source" in step:
            pinned = SEED["ir_hash"] if step["source"] == "seed" else EDIT["ir_hash"]
            for kind, target in self.ids.items():
                live = source(target)
                check(live["ir_hash"] == pinned and live["text"] == self.texts[step["source"]],
                      f"{kind}: running source is the {step['source']} oracle", live["ir_hash"])
        elif "apply" in step:
            self.apply_edit()
        elif "stale_apply" in step:
            self.stale_apply()
        else:
            raise Failure(f"unknown step {step}")

    def apply_edit(self):
        # Project: edit the member in the multi-file workspace and apply the whole project.
        base = source(self.ids["project"])["ir_hash"]
        edit_member(self.ws, EDIT["member"], *documented_edit())
        check(pack(MANIFEST, cwd=self.ws)["text"] == self.texts["edit"], "the edited workspace packs to the edited oracle")
        project = ok(*cli("apply", self.ids["project"], MANIFEST, "--base", base, "--probation-ticks", "0", cwd=self.ws),
                     "apply queue.zornproj with the documented edit")
        # Single file: the same edit made in one source reply, as the oracle does it.
        live = source(self.ids["single"])
        edited = self.single_dir / "edited.zorn"
        edited.write_text(replace(live["text"], *documented_edit(), 1, "single-file source"), encoding="utf-8")
        single = ok(*cli("apply", self.ids["single"], edited, "--base", live["ir_hash"], "--probation-ticks", "0"),
                    "apply the edited single file")
        expect = {"base_ir_hash": SEED["ir_hash"], "ir_hash": EDIT["ir_hash"], "changed": EDIT["changed"],
                  "added": [], "removed": [], "migrated": False, "reordered": False,
                  "state_type_hash": EDIT["state_type_hash"], "new_gen": 2, "old_gen": 1}
        for kind, result in (("project", project), ("single", single)):
            actual = {k: result.get(k) for k in expect}
            check(actual == expect, f"{kind}: apply result", {"actual": actual, "expected": expect})
        check(project["bundle_hash"] == single["bundle_hash"], "both edits load the same bundle",
              {"project": project["bundle_hash"], "single": single["bundle_hash"]})
        # Same process: the id (which names the pid) still answers and the pid never exited.
        listed = ok(*cli("list"), "list")["processes"]
        check(alive(self.pid) and any(p["id"] == self.ids["project"] for p in listed),
              "the project cell kept its process", listed)
        self.edit_gen = project["new_gen"]

    def stale_apply(self):
        before = {k: fingerprint(t) for k, t in self.ids.items()}
        refused(*cli("apply", self.ids["project"], MANIFEST, "--base", SEED["ir_hash"], "--probation-ticks", "0",
                     cwd=self.ws), "E_PATCH_STALE_BASE", "project apply on the old base")
        refused(*cli("apply", self.ids["single"], self.single_dir / "edited.zorn", "--base", SEED["ir_hash"],
                     "--probation-ticks", "0"), "E_PATCH_STALE_BASE", "single-file apply on the old base")
        after = {k: fingerprint(t) for k, t in self.ids.items()}
        check(after == before, "stale apply leaves generation, state and history", {"before": before, "after": after})
        check(after["project"]["generation"] == self.edit_gen, "generation after the stale apply", after["project"])


def entry_parity(pair):
    for part in EXPECT["scenario"]:
        if any("apply" in s for s in part["steps"]):
            break
        for step in part["steps"]:
            pair.step(step)
    passed("entry_parity", "project and single-file cells match expectations.json through "
                           + ", ".join(p["name"] for p in EXPECT["scenario"] if not any("apply" in s for s in p["steps"])))


def live_edit(pair):
    part = next(p for p in EXPECT["scenario"] if any("apply" in s for s in p["steps"]))
    for step in part["steps"]:
        pair.step(step)
    for kind, target in pair.ids.items():
        live = inspect(target)
        check(live["last_fault"] is None and live["status"] == "paused", f"{kind}: no fault after the edit", live)
    passed("live_edit", f"{EDIT['member']} edit applied to pid {pair.pid}: gen 1 -> {pair.edit_gen}, "
                        f"ir_hash {EDIT['ir_hash'][:8]}, queued jobs kept; stale base refused")


def trap_site(pair):
    base = inspect(pair.ids["project"])["ir_hash"]
    edit_member(pair.ws, OPERATIONS, TRAP_OLD, TRAP_NEW)
    ok(*cli("apply", pair.ids["project"], MANIFEST, "--base", base, "--probation-ticks", "0", cwd=pair.ws),
       "apply the trapping project edit")
    live = source(pair.ids["single"])
    trapping = pair.single_dir / "trapping.zorn"
    trapping.write_text(replace(live["text"], TRAP_OLD, TRAP_NEW, 1, "single-file source"), encoding="utf-8")
    ok(*cli("apply", pair.ids["single"], trapping, "--base", live["ir_hash"], "--probation-ticks", "0"),
       "apply the trapping single-file edit")

    faults = {}
    for kind, target in pair.ids.items():
        before = state(target)
        env = refused(*cli("call", target, "enqueue", str(I64_MAX)), "E_EXEC_TRAP", f"{kind}: enqueue i64::MAX",
                      exit_code=4)  # restored exec (DESIGN.md §8.3)
        details = env["error"]["details"]
        check(details.get("restored") is True and state(target) == before, f"{kind}: the trapped call changed no state")
        faults[kind] = details["fault"]
    check(faults["project"] == faults["single"], "project and single-file cells report the same fault", faults)
    fault = faults["project"]
    check(fault["trap"] == "TRAP_INT_OVERFLOW" and fault["function"] == "queue_push" and fault["expr"] == "job + 1",
          "fault names the overflow in queue_push", fault)

    # The site is a position in the running cell's canonical source ...
    text = source(pair.ids["project"])["text"]
    line = text.split("\n")[fault["line"] - 1]
    check(line[fault["column"] - 1:].startswith(fault["expr"]), "fault line/column locate the expression in "
          "`zorn source`", {"line": line, "fault": fault})
    # ... not in the member it was authored in, and no local path appears in it.
    member_lines = (pair.ws / OPERATIONS).read_text(encoding="utf-8").split("\n")
    local = next(i + 1 for i, l in enumerate(member_lines) if l == TRAP_NEW.rstrip("\n"))
    check(local != fault["line"], "the site is not the member-local line", {"member_line": local, "fault": fault})
    blob = json.dumps(fault)
    check(str(pair.ws) not in blob and ".zorn" not in blob and str(TMP) not in blob,
          "the fault record carries no file path", fault)
    for target in pair.ids.values():
        stop(target)
    passed("trap_site", f"TRAP_INT_OVERFLOW at queue_push {fault['line']}:{fault['column']} of the canonical source "
                        f"(member line {local}), identical for project and single file")


def migration_restart():
    ws = workspace("m")
    store = TMP / "store"
    started = run_detached(MANIFEST, "--store", store, "--paused", cwd=ws)
    check(started["store"]["new"] is True and started["store"]["gen"] == 1, "new store at gen 1", started["store"])
    target, pid = started["id"], started["pid"]
    for job in (1, 2, 3, 4):
        check(call(target, "enqueue", job)["value"] is True, f"enqueue {job}")
    check(call(target, "dequeue")["value"] == {"some": 1}, "dequeue 1")
    check(call(target, "dequeue")["value"] == {"some": 2}, "dequeue 2")
    for job in (5, 6):
        check(call(target, "enqueue", job)["value"] is True, f"enqueue {job}")
    check(call(target, "enqueue", 7)["value"] is False, "enqueue on the full queue is refused")
    wrapped = {"items": [5, 6, 3, 4], "head": 2, "len": 4, "rejected": 1}
    check(state(target) == wrapped, "the ring has wrapped around", state(target))

    for member, old, new, count in CAPACITY_EDIT:
        edit_member(ws, member, old, new, count)
    packed = pack(MANIFEST, cwd=ws)
    edited_ir = ok(*cli("ir", MANIFEST, cwd=ws), "ir of the capacity edit")
    check(edited_ir["state_type_hash"] != SEED["state_type_hash"], "the capacity edit changes the state layout")

    before = fingerprint(target)
    env = refused(*cli("apply", target, MANIFEST, "--base", SEED["ir_hash"], "--probation-ticks", "0", cwd=ws),
                  "E_MIGRATE_UNDERIVABLE", "layout edit without --migrate")
    check(any(f["span"]["file"] == "<migration.zorn>"
              and f["replacement"].startswith(f"patch {EXPECT['cell']} base #{SEED['ir_hash']} {{\n")
              and f"migrate QueueState#{SEED['state_type_hash']} -> QueueState" in f["replacement"]
              for d in env["diagnostics"] for f in d.get("fixes", [])),
          "the refusal supplies a migration skeleton for this base and state type", env["diagnostics"])
    check(fingerprint(target) == before, "the refused layout edit left the cell", before)

    migration = TMP / "migrate_capacity.zorn"
    migration.write_text(fill(HERE / "migrate_capacity.zorn", target), encoding="utf-8")
    result = ok(*cli("apply", target, MANIFEST, "--base", SEED["ir_hash"], "--migrate", migration,
                     "--probation-ticks", "0", cwd=ws), "apply the capacity edit with --migrate")
    check(result["migrated"] is True and result["new_gen"] == 2 and result["ir_hash"] == packed["ir_hash"]
          and result["state_type_hash"] == edited_ir["state_type_hash"]
          and result["migration"]["from_state_hash"] == SEED["state_type_hash"],
          "migrating apply result", {k: result.get(k) for k in ("migrated", "new_gen", "ir_hash", "state_type_hash")})
    check(alive(pid) and inspect(target)["generation"] == 2, "same process after the migration")
    migrated = {"items": [3, 4, 5, 6, 0, 0, 0, 0], "head": 0, "len": 4, "rejected": 1}
    check(state(target) == migrated, "migration keeps the queued jobs in FIFO order", state(target))
    for job in (8, 9, 10, 11):
        check(call(target, "enqueue", job)["value"] is True, f"enqueue {job} into the larger queue")
    check(call(target, "enqueue", 12)["value"] is False, "the queue is full at 8 jobs")
    check(call(target, "dequeue")["value"] == {"some": 3}, "the oldest pre-migration job comes out first")
    final = {"items": [0, 4, 5, 6, 8, 9, 10, 11], "head": 1, "len": 7, "rejected": 2}
    check(state(target) == final, "state before the checkpoint", state(target))

    checkpoint = ok(*cli("checkpoint", target), "checkpoint")
    check(Path(checkpoint["path"]).is_file(), "checkpoint file exists", checkpoint)
    before = fingerprint(target)
    with owned_host(pid, TMP) as wrong:
        check(wrong is None, "a live PID outside the selected runtime is not a cleanup target")
    with owned_host(pid, RUNTIME) as fd:
        check(fd is not None, "forced restart targets this suite's own host")
        signal.pidfd_send_signal(fd, signal.SIGKILL)
    wait_gone(pid, "kill -9")

    restored = run_detached(EXPECT["cell"], "--store", store, "--restore", "--paused")
    st = restored["store"]
    check(st["restored"] is True and st["gen"] == 2 and st["replayed"] == [] and st["skipped_exec"] == []
          and st["checkpoint"]["path"] == checkpoint["path"], "restore from the checkpoint at gen 2", st)
    target = restored["id"]
    after = fingerprint(target)
    check(after == before, "restart preserves generation, ir_hash, tick, state and history",
          {"before": before, "after": after})
    live = source(target)
    check(live["text"] == packed["text"] and live["ir_hash"] == packed["ir_hash"],
          "the restored cell runs the packed edited workspace")
    check(call(target, "dequeue")["value"] == {"some": 4}, "FIFO continues after the restart")
    passed("migration_restart", f"capacity 4 -> 8 migrated at gen 2 (ir_hash {packed['ir_hash'][:8]}); "
                                f"queue {final['items']} restored after checkpoint + kill -9")
    return ws, store, target


def stale_base(ws, store, target):
    journal = (store / "journal.ndjson").read_bytes()
    before = fingerprint(target)
    edit_member(ws, EDIT["member"], *documented_edit())
    env = refused(*cli("apply", target, MANIFEST, "--base", SEED["ir_hash"], "--probation-ticks", "0", cwd=ws),
                  "E_PATCH_STALE_BASE", "project edit on the seed base")
    check(env["error"]["details"].get("expected") == before["ir_hash"], "the refusal names the live head",
          env["error"])
    check(fingerprint(target) == before, "stale apply leaves generation, state and history")
    check((store / "journal.ndjson").read_bytes() == journal, "stale apply writes no journal record")
    edit_member(ws, EDIT["member"], *reversed(documented_edit()))
    passed("stale_base", f"--base {SEED['ir_hash'][:8]} refused at gen {before['generation']}; head, state and "
                         "journal unchanged")


def position(text, offset):
    prefix = text.encode("utf-8")[:offset].decode("utf-8")
    return prefix.count("\n") + 1, len(prefix) - (prefix.rfind("\n") + 1) + 1


def malformed_member(target, store):
    ws = workspace("x")
    edit_member(ws, "types.zorn", "/// Persistent state", "// Zustand der Warteschlange – überprüft.\n"
                "/// Persistent state")
    edit_member(ws, "cell.zorn", "caps: [];", "caps: [log];")
    edit_member(ws, OPERATIONS, "fn queue_pop(",
                'extern "C" fn zorn_log_str(in text: str) caps [log] -> void;\n'
                'fn member_probe() caps [log] -> i64 { zorn_log_str(in "ältester"); return oldest_bonus; }\n'
                'fn queue_pop(')
    rel = ws.relative_to(TMP) / MANIFEST
    member_path = str(ws.relative_to(TMP) / OPERATIONS)
    text = (ws / OPERATIONS).read_text(encoding="utf-8")
    raw = text.encode("utf-8")

    def assert_span(env, what):
        check(env.get("ok") is False and env["error"]["code"] == "E_UNKNOWN_NAME"
              and [d["code"] for d in env["diagnostics"]] == ["E_UNKNOWN_NAME"], f"{what}: one E_UNKNOWN_NAME", env)
        span = env["diagnostics"][0]["span"]
        check(span["file"] == member_path, f"{what}: the span names the authored member", span)
        check(raw[span["start"]:span["end"]] == b"oldest_bonus", f"{what}: byte offsets select the name", span)
        check(span["start"] != len(raw[:span["start"]].decode("utf-8")), f"{what}: non-ASCII text precedes the name")
        leading_line = raw[:span["start"]].rsplit(b"\n", 1)[-1]
        check(len(leading_line) != len(leading_line.decode("utf-8")), f"{what}: UTF-8 before the name on the same line")
        check((span["line"], span["col"]) == position(text, span["start"])
              and (span["end_line"], span["end_col"]) == position(text, span["end"]),
              f"{what}: 1-based Unicode line/column", span)
        return span

    rc, env = cli("check", rel)
    check(rc == 1, "check of the malformed project exits 1", env)
    span = assert_span(env, "check")
    rc, out = cli("pack", rel, json_mode=False)
    check(rc == 1 and out == b"", "pack of the malformed project prints no partial source", {"exit": rc, "stdout": out[:80]})
    rc, env = cli("pack", rel)
    check(rc == 1 and "result" not in env, "pack --json of the malformed project has no result", env)
    assert_span(env, "pack --json")

    journal = (store / "journal.ndjson").read_bytes()
    before = fingerprint(target)
    rc, env = cli("apply", target, rel, "--base", before["ir_hash"], "--probation-ticks", "0")
    check(rc == 1, "apply of the malformed project exits 1", env)
    assert_span(env, "apply")
    check(fingerprint(target) == before and (store / "journal.ndjson").read_bytes() == journal,
          "the malformed project left the running cell and its journal")
    stop(target)
    passed("malformed_member", f"E_UNKNOWN_NAME at {member_path}:{span['line']}:{span['col']} "
                               f"(bytes {span['start']}..{span['end']}); no packed text; cell untouched")


def no_leftovers():
    listed = ok(*cli("list"), "final list")["processes"]
    check(listed == [], "no host is still listed", listed)
    left = sorted(p.name for p in RUNTIME.iterdir() if p.suffix in (".sock", ".json"))
    check(left == [], "no socket or sidecar is left in the runtime directory", left)
    running = sorted(pid for pid in STARTED if alive(pid))
    check(running == [], "every started host has exited", running)


def main():
    if not os.access(ZORN, os.X_OK):
        print(f"FAIL: {ZORN} is not executable; run `make build-compiler` first", file=sys.stderr)
        return 1
    inputs = snapshot_inputs()
    try:
        oracle_hashes()
        ws_a, single_dir = artifact_parity()
        pair = Pair(ws_a, single_dir)
        entry_parity(pair)
        live_edit(pair)
        trap_site(pair)
        ws, store, target = migration_restart()
        stale_base(ws, store, target)
        malformed_member(target, store)
        no_leftovers()
        check(snapshot_inputs() == inputs, "the example, the oracle and this suite are unchanged")
    except Skip as why:
        print(f"skipped: {why}", file=sys.stderr)
        return 77
    except Failure as err:
        print(f"FAIL: {err}", file=sys.stderr)
        return 1
    print("PASS projects: inputs unchanged, no host left running")
    return 0


if __name__ == "__main__":
    sys.exit(main())
