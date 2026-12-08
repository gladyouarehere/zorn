#!/usr/bin/env python3
"""Independent resize oracle for the single-extent work queue (examples/work-queue/with-extents).

`four.zorn` and `eight.zorn` are the hand-checked single-file programs that `zorn pack` must
emit for the project and for the project after the one-literal capacity edit. Every expected
state in expectations.json was written by hand, never captured from a run. Each state also
carries its logical FIFO order and free slot count, and the oracle checks these against the
full state before it compares the live cell.

The oracle reuses the v0.3 oracle (../oracle.py): its CLI helpers, its live step runner and the
v0.3 behavioral cases from ../expectations.json, which the four-slot program must pass with
unchanged state type hash.

1. Static: both programs check, are canonical and have the pinned IR hash, state type hash and
   layout. Apart from 0 and 1, the only integer literal in either program is the capacity in
   `items: [i64; N]`, and eight.zorn is four.zorn with only that line changed. The project members
   are canonical; joined and formatted they give four.zorn, `pack` gives four.zorn and `ir` matches
   the single-file IR. Edited in that one line, the project packs to eight.zorn. Explicit
   `[0; N]` has the same layout as `[0; _]` and a different program identity, and matches the
   v0.3 layout at N = 4. The resize changes the state type hash. Both v0.3 programs adopt the
   four-slot spelling with offline `diff` at the pinned four-slot hash. Offline `diff` refuses
   the resize without a migration, and with migrate_capacity.zorn gives an ordinary patch at the
   exact base hash.
2. Live: the v0.3 behavioral cases on the four-slot project; a wrapped nonempty four-slot FIFO
   resized with the derived patch, then refilled, refused and drained; a fresh eight-slot
   project.
3. Self-check: independently written wrong inputs must fail: a duplicated capacity bound
   (static) and a migration that keeps the old slots and head (wrong FIFO order, live).

Each host started here is stopped (and if need be killed) on every exit path.

Environment: ZORN and ZORN_HOST choose the CLI and host; both default to this
checkout's build outputs.
"""

import importlib.util
import json
import re
import shutil
import signal
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]

_spec = importlib.util.spec_from_file_location("work_queue_v03_oracle", HERE.parent / "oracle.py")
v03 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v03)

OracleFailure = v03.OracleFailure
check = v03.check
zorn = v03.zorn
ok = v03.ok

EXPECT = json.loads((HERE / "expectations.json").read_text(encoding="utf-8"))
CAPS = ("four", "eight")


def read(path):
    return Path(path).read_text(encoding="utf-8")


def replace_once(text, old, new, what):
    check(text.count(old) == 1, f"{what}: {old!r} occurs exactly once", text.count(old))
    return text.replace(old, new)


# ---- static ------------------------------------------------------------------------------------

INT_LITERAL = re.compile(r"(?<![\w#])(\d+)(?:[iu](?:8|16|32|64|size))?(?![\w.])")


def literals(text):
    """Integer literals outside `//` comments, as (value, stripped line). No string literals here."""
    found = []
    for line in text.splitlines():
        code = line.split("//", 1)[0]
        found += [(int(m.group(1)), code.strip()) for m in INT_LITERAL.finditer(code)]
    return found


def capacity_literal(text, capacity, what):
    """Apart from 0 and 1, the only integer literal is the capacity in the items declaration."""
    others = [lit for lit in literals(text) if lit[0] not in (0, 1)]
    check(others == [(capacity, f"items: [i64; {capacity}],")],
          f"capacity literal: {what} states the capacity once, in the items declaration", others)


def layout(ir):
    m = ir["manifest"]
    fields = m["types"][ir["state_type_hash"]]["fields"]
    return {"state_size": m["state_size"], "state_align": m["state_align"],
            "fields": [{k: f[k] for k in ("name", "type", "offset", "size")} for f in fields]}


def program_checks(cap):
    pin = EXPECT[cap]
    path = HERE / pin["program"]
    text = read(path)
    rc, env = zorn("check", path)
    ok(rc, env, f"check {pin['program']}")
    check(env["diagnostics"] == [], f"{pin['program']} checks without diagnostics", env["diagnostics"])
    rc, _ = zorn("fmt", path, "--check", json_mode=False)
    check(rc == 0, f"{pin['program']} is canonically formatted")
    ir = ok(*zorn("ir", path), f"ir {pin['program']}")
    for key in ("ir_hash", "state_type", "state_type_hash"):
        check(ir[key] == pin[key], f"pinned {cap} {key}", {"actual": ir[key], "pinned": pin[key]})
    check(ir["cell_name"] == EXPECT["cell"], "cell name", ir["cell_name"])
    expected_layout = {k: pin[k] for k in ("state_size", "state_align", "fields")}
    check(layout(ir) == expected_layout, f"{cap} layout", {"actual": layout(ir), "pinned": expected_layout})
    capacity_literal(text, pin["capacity"], pin["program"])
    check("[0; _]" in text and "state.items.len" in text and "q.items.len" in text,
          f"{pin['program']} keeps the contextual repeat and the extent reads")
    return text, ir


def edit_capacity(text):
    edit = EXPECT["capacity_edit"]
    return replace_once(text, edit["old"] + "\n", edit["new"] + "\n", "capacity edit")


def project_members(manifest):
    return json.loads(read(manifest))["sources"]


def same_ir(a, b):
    return {k: v for k, v in a.items() if k != "file"} == {k: v for k, v in b.items() if k != "file"}


def project_checks(tmp, texts, irs):
    project = ROOT / EXPECT["project"]
    members = project_members(project)
    joined = []
    for member in members:
        path = project.parent / member
        rc, _ = zorn("fmt", path, "--check", json_mode=False)
        check(rc == 0, f"member {member} is canonically formatted")
        joined.append(read(path))
    concat = tmp / "members.zorn"
    concat.write_text("\n".join(joined), encoding="utf-8")
    rc, formatted = zorn("fmt", concat, json_mode=False)
    check(rc == 0 and formatted == texts["four"], "four.zorn equals the members in order, canonically formatted")

    # Private copies: one as published, one with the plain author's single edit.
    copies = {"four": tmp / "project4", "eight": tmp / "project8"}
    for copy in copies.values():
        shutil.copytree(project.parent, copy)
    edited = copies["eight"] / EXPECT["capacity_edit"]["member"]
    edited.write_text(edit_capacity(read(edited)), encoding="utf-8")
    changed = []
    for member in members:
        before = read(copies["four"] / member).splitlines()
        after = read(copies["eight"] / member).splitlines()
        check(len(before) == len(after), f"{member} keeps its line count")
        changed += [(member, a, b) for a, b in zip(before, after) if a != b]
    edit = EXPECT["capacity_edit"]
    check(changed == [(edit["member"], edit["old"], edit["new"])],
          "the resize edits exactly one line in the whole project", changed)

    manifests = {}
    for cap, copy in copies.items():
        manifest = copy / project.name
        manifests[cap] = manifest
        packed = ok(*zorn("pack", manifest), f"pack the {cap}-slot project")
        check(packed["text"] == texts[cap] and packed["ir_hash"] == EXPECT[cap]["ir_hash"],
              f"the {cap}-slot project packs to {EXPECT[cap]['program']}", packed["ir_hash"])
        rc, raw = zorn("pack", manifest, json_mode=False)
        check(rc == 0 and raw == texts[cap], f"text-mode pack of the {cap}-slot project")
        ir = ok(*zorn("ir", manifest), f"ir of the {cap}-slot project")
        check(same_ir(ir, irs[cap]), f"the {cap}-slot project and {EXPECT[cap]['program']} have the same IR")
    print(f"ok: {len(members)} members pack to four.zorn; the one-line edit packs to eight.zorn")
    return manifests


def spelling_checks(tmp, texts, irs):
    for cap in CAPS:
        n = EXPECT[cap]["capacity"]
        explicit = tmp / f"explicit_{n}.zorn"
        explicit.write_text(replace_once(texts[cap], "[0; _]", f"[0; {n}]", "contextual repeat"), encoding="utf-8")
        ir = ok(*zorn("ir", explicit), f"ir of explicit [0; {n}]")
        check(ir["state_type_hash"] == irs[cap]["state_type_hash"] and layout(ir) == layout(irs[cap])
              and ir["manifest"]["types"] == irs[cap]["manifest"]["types"],
              f"explicit and contextual {n}-slot spelling have the same layout")
        check(ir["ir_hash"] != irs[cap]["ir_hash"], f"explicit and contextual {n}-slot spelling are distinct programs")
        init = "work_queue.init"
        check(ir["fn_body_hashes"][init] != irs[cap]["fn_body_hashes"][init], f"distinct {init} bodies at {n} slots")
    check(irs["four"]["state_type_hash"] == v03.EXPECT["seed"]["state_type_hash"],
          "the four-slot program keeps the v0.3 state type hash")
    check(irs["four"]["state_type_hash"] != irs["eight"]["state_type_hash"], "the resize changes the state type hash")
    print("ok: explicit and contextual spelling share the layout; the resize changes the state type")


def adoption_checks(tmp, manifests):
    v03_seed = HERE.parent / v03.EXPECT["program"]
    bases = {"seed": v03_seed}
    edited = tmp / "v03_edit.zorn"
    edited.write_text(v03.edit_text(read(v03_seed)), encoding="utf-8")
    bases["edit"] = edited
    for name in EXPECT["adopt_from_v03"]:
        result = ok(*zorn("diff", bases[name], manifests["four"]), f"diff v0.3 {name} -> four-slot project")
        check(result["base_ir_hash"] == v03.EXPECT[name]["ir_hash"] and result["ir_hash"] == EXPECT["four"]["ir_hash"]
              and result.get("migration") is None and result["reordered"] is False,
              f"the v0.3 {name} program adopts the four-slot spelling at its pinned hash",
              {k: result.get(k) for k in ("base_ir_hash", "ir_hash", "migration", "reordered")})
    print(f"ok: v0.3 seed and edit adopt the four-slot spelling at {EXPECT['four']['ir_hash']}")


def migration_checks(migration_path):
    text = read(migration_path)
    rc, _ = zorn("fmt", migration_path, "--check", json_mode=False)
    check(rc == 0, "the migration is canonically formatted")
    four = EXPECT["four"]
    check(text.startswith(f"patch {EXPECT['cell']} base #{four['ir_hash']} {{\n"), "migration base is the four-slot program")
    check(f"migrate {four['state_type']}#{four['state_type_hash']} -> {four['state_type']} (old) {{" in text,
          "migration converts the four-slot state type")
    check("old.items.len" in text and "[0; _]" in text, "the migration reads the old extent and repeats by context")
    others = [lit for lit in literals(text) if lit[0] not in (0, 1)]
    check(others == [], "capacity literal: the migration names no capacity", others)
    return text


def derive_patch(tmp, manifests, migration_path, name):
    four, eight = EXPECT["four"], EXPECT["eight"]
    result = ok(*zorn("diff", manifests["four"], manifests["eight"], "--migrate", migration_path),
                f"diff --migrate {name}")
    pin = EXPECT["patch"]
    actual = {k: result.get(k) for k in ("base_ir_hash", "ir_hash", *pin)}
    expect = {"base_ir_hash": four["ir_hash"], "ir_hash": eight["ir_hash"], **pin}
    check(actual == expect, f"diff --migrate {name} result", {"actual": actual, "expected": expect})
    migration = result["migration"]
    check(migration["from_state_hash"] == four["state_type_hash"]
          and migration["to_state_hash"] == eight["state_type_hash"],
          f"{name} migrates the four-slot state to the eight-slot state", migration)
    text = result["text"]
    check(text.startswith(f"patch {EXPECT['cell']} base #{four['ir_hash']} {{\n"), "an exact-base patch", text[:120])
    check("caps:" not in text and "extern" not in text, "the patch requests no capability")
    rc, raw = zorn("diff", manifests["four"], manifests["eight"], "--migrate", migration_path, json_mode=False)
    check(rc == 0 and raw == text, f"text-mode diff {name} prints only the patch")
    path = tmp / f"{name}.patch.zorn"
    path.write_text(text, encoding="utf-8")
    return path


def static_checks(tmp):
    texts, irs = {}, {}
    for cap in CAPS:
        texts[cap], irs[cap] = program_checks(cap)
        print(f"ok: {EXPECT[cap]['program']} pins ir_hash {EXPECT[cap]['ir_hash']}")
    check(edit_capacity(texts["four"]) == texts["eight"], "eight.zorn is four.zorn with only the capacity line changed")
    manifests = project_checks(tmp, texts, irs)
    spelling_checks(tmp, texts, irs)
    adoption_checks(tmp, manifests)

    migration_path = ROOT / EXPECT["migration"]
    migration_text = migration_checks(migration_path)
    rc, env = zorn("diff", manifests["four"], manifests["eight"])
    check(rc == 1 and env.get("ok") is False and env["error"]["code"] == "E_MIGRATE_UNDERIVABLE",
          f"diff refuses the resize without a migration (exit {rc})", env)
    patch = derive_patch(tmp, manifests, migration_path, "resize")
    body = migration_text.split("{\n", 1)[1].rsplit("}\n", 1)[0]
    check(body in read(patch), "the derived patch carries the migration verbatim")
    print("ok: diff refuses the resize without a migration and derives the exact-base patch with it")
    return texts, manifests, patch


# ---- live --------------------------------------------------------------------------------------

def consistent(step, capacity):
    """The hand-written order and free count agree with the hand-written full state."""
    s, order = step["state"], step["order"]
    items, head, n = s["items"], s["head"], s["len"]
    window = [(head + i) % capacity for i in range(n)]
    ok_ = (len(items) == capacity and head < capacity and n <= capacity
           and [items[i] for i in window] == order
           and all(items[i] == 0 for i in range(capacity) if i not in window)
           and step["free"] == capacity - n)
    check(ok_, "expectations: state, order and free slots agree", step)


class Cell(v03.Live):
    """One cell in its own runtime directory. Delegates v0.3 steps to the v0.3 runner."""

    def __init__(self, tmp, texts, patch=None):
        tmp.mkdir(mode=0o700)
        super().__init__(tmp, texts)
        self.patch = patch
        self.cap = None

    def start(self, manifest, cap):
        result = ok(*self.zorn("run", manifest, "--paused", "--detach"), f"run the {cap}-slot project")
        self.id = result["id"]
        check(Path(f"/proc/{result['pid']}/exe").samefile(v03.HOST), "running on the selected host", result)
        pin = EXPECT[cap]
        check(result["cell_name"] == EXPECT["cell"] and result["ir_hash"] == pin["ir_hash"]
              and result["state_type_hash"] == pin["state_type_hash"], f"running {cap}-slot identity", result)
        self.cap = cap

    def step(self, step):
        if "state" in step and "order" in step:
            pin = EXPECT[self.cap]
            consistent(step, pin["capacity"])
            result = ok(*self.zorn("state", self.id), "state")
            check(result["type"] == pin["state_type"] and result["type_hash"] == pin["state_type_hash"],
                  f"{self.cap}-slot state type", result)
            check(json.dumps(result["value"], sort_keys=True) == json.dumps(step["state"], sort_keys=True),
                  "state", {"actual": result["value"], "expected": step["state"]})
        elif "source" in step:
            which = "four" if step["source"] == "seed" else step["source"]
            check(which == self.cap, "source step names the running capacity", step)
            result = ok(*self.zorn("source", self.id), "source")
            check(result["ir_hash"] == EXPECT[which]["ir_hash"], f"running {which}-slot ir_hash", result["ir_hash"])
            check(result["text"] == self.texts[which], f"running source is {EXPECT[which]['program']}")
        elif "patch" in step:
            four, eight = EXPECT["four"], EXPECT["eight"]
            verified = ok(*self.zorn("verify", self.id, self.patch), "verify the derived patch")
            check(verified.get("added_caps", []) == [], "the patch adds no capability", verified)
            before = ok(*self.zorn("inspect", self.id, "--brief"), "inspect before the patch")
            result = ok(*self.zorn("patch", self.id, self.patch, "--probation-ticks", "0"), "patch the resize")
            actual = {k: result.get(k) for k in ("ir_hash", "state_type_hash", "migrated", "new_gen")}
            expect = {"ir_hash": eight["ir_hash"], "state_type_hash": eight["state_type_hash"], "migrated": True,
                      "new_gen": before["generation"] + 1}
            check(actual == expect, "patch result", {"actual": actual, "expected": expect, "result": result})
            check(before["ir_hash"] == four["ir_hash"], "the patch replaced the four-slot program", before)
            self.cap = "eight"
        else:
            super().step(step)

    def run(self, parts):
        for part in parts:
            try:
                for step in part["steps"]:
                    self.step(step)
            except OracleFailure as err:
                raise OracleFailure(f"[{part['name']}] {err}") from None
            print(f"ok: {part['name']}")
        live = ok(*self.zorn("inspect", self.id, "--brief"), "final inspect")
        check(live["last_fault"] is None and live["status"] == "paused", "no fault at the end", live)


def live_checks(tmp, texts, manifests, patch):
    cells = []
    try:
        reused = {p["name"]: p for p in v03.EXPECT["scenario"]}
        cell = Cell(tmp / "a", texts)
        cells.append(cell)
        cell.start(manifests["four"], "four")
        cell.run([reused[name] for name in EXPECT["four_reused_v03_parts"]])

        cell = Cell(tmp / "b", texts, patch)
        cells.append(cell)
        cell.start(manifests["four"], "four")
        cell.run(EXPECT["resize"])

        cell = Cell(tmp / "c", texts)
        cells.append(cell)
        cell.start(manifests["eight"], "eight")
        cell.run(EXPECT["eight_fresh"])
    finally:
        for cell in cells:
            cell.stop()


def self_check(tmp, texts, manifests):
    for case in EXPECT["self_check"]["static"]:
        try:
            capacity_literal(read(HERE / case["mutant"]), EXPECT["four"]["capacity"], case["mutant"])
        except OracleFailure as err:
            check(str(err).startswith(case["fails"]), f"self-check {case['mutant']} fails for the right reason", str(err))
        else:
            raise OracleFailure(f"self-check: {case['mutant']} ({case['why']}) was not detected")
        print(f"ok: self-check refuses {case['mutant']}")
    for i, case in enumerate(EXPECT["self_check"]["live"]):
        patch = derive_patch(tmp, manifests, HERE / case["mutant"], f"mutant{i}")
        cell = Cell(tmp / f"m{i}", texts, patch)
        try:
            cell.start(manifests["four"], "four")
            cell.run(EXPECT["resize"])
        except OracleFailure as err:
            prefix = f"[{case['fails_part']}] {case['fails']}"
            check(str(err).startswith(prefix), f"self-check {case['mutant']} fails at {prefix!r}", str(err))
        else:
            raise OracleFailure(f"self-check: {case['mutant']} ({case['why']}) was not detected")
        finally:
            cell.stop()
        print(f"ok: self-check detects {case['mutant']}")


def main():
    if not Path(v03.ZORN).is_file():
        print(f"FAIL: {v03.ZORN} is missing; run `make build-compiler` first", file=sys.stderr)
        return 1
    tmp = v03.short_tmpdir()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(130))
    try:
        texts, manifests, patch = static_checks(tmp)
        live_checks(tmp, texts, manifests, patch)
        self_check(tmp, texts, manifests)
    except OracleFailure as err:
        print(f"FAIL: {err}", file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(tmp)
    print("ok: work queue extents oracle")
    return 0


if __name__ == "__main__":
    sys.exit(main())
