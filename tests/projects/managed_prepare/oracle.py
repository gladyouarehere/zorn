#!/usr/bin/env python3
"""Independent offline oracle for exact-base managed handoff (`zorn prepare`, DESIGN.md §10.4).

The fixture set in cases.json describes one saved managed `source` reply, the author's pristine
workspace and the edited copy, as textual edits of the frozen v0.4 four-slot FIFO
(tests/projects/work_queue/extents/four.zorn and examples/work-queue/with-extents/, both read in
place and never modified). Programs, projects and reply files are built in a private scratch
directory; nothing is written anywhere else.

Modes (see README.md):

--reference   Proves the fixture set with the existing CLI only (`ir`, `fmt`, `pack`, `diff`):
              pinned hashes and canonical forms; that project and single-file forms agree; that
              `diff` emits exactly the hand-written golden patches; the stale-workspace hazard; and
              that an emulation of §10.4 built from those commands yields every pinned outcome.
              It never runs `prepare`.
--candidate   Runs `zorn prepare` on every case, in text mode (twice, byte-identical) and
              with `--json`, and compares exit code, error code and the exact params object.

Both modes finish with the self-check: mutated outputs (a substituted commit at the same hash, an
unrelated reverted definition, a nonce or path slipped into verify params, and more) must be
rejected by the comparator for the pinned reason.

No host, managed connection, socket, C compiler or file write outside scratch space is used.
Environment: ZORN selects the CLI (default: this checkout's compiler/target/debug/zorn).
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
ZORN = os.path.abspath(os.environ.get("ZORN") or ROOT / "compiler/target/debug/zorn")
DATA = json.loads((HERE / "cases.json").read_text(encoding="utf-8"))

FILE_LIMIT = 16 << 20
TEXT_LIMIT = 1 << 20
U64_MAX = (1 << 64) - 1
HEX64 = re.compile(r"[0-9a-f]{64}\Z")
HEX32 = re.compile(r"[0-9a-f]{32}\Z")


class OracleFailure(Exception):
    pass


def check(cond, what, detail=None):
    if not cond:
        raise OracleFailure(what if detail is None else f"{what}: {json.dumps(detail, sort_keys=True, default=str)}")


# ---- strict JSON -------------------------------------------------------------------------------

class NotStrict(ValueError):
    pass


def _pairs(pairs):
    keys = [k for k, _ in pairs]
    if len(set(keys)) != len(keys):
        raise NotStrict(f"duplicate key in {keys}")
    return dict(pairs)


def _no_float(text):
    raise NotStrict(f"non-integer number {text}")


def strict_loads(raw):
    """One JSON value with exact integers, no fractions/exponents, duplicates or lone surrogates."""
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")  # UnicodeDecodeError is a ValueError
    value = json.loads(raw, object_pairs_hook=_pairs, parse_float=_no_float, parse_constant=_no_float)

    def walk(v):
        if isinstance(v, str):
            v.encode("utf-8")  # lone surrogate -> UnicodeEncodeError
        elif isinstance(v, list):
            for x in v:
                walk(x)
        elif isinstance(v, dict):
            for k, x in v.items():
                walk(k)
                walk(x)
    walk(value)
    return value


def is_u64(v):
    return isinstance(v, int) and not isinstance(v, bool) and 0 <= v <= U64_MAX


# ---- fixtures ----------------------------------------------------------------------------------

def frozen(name):
    return ROOT / DATA["frozen"][name]


def read(path):
    return Path(path).read_text(encoding="utf-8")


def apply_edit(text, name):
    for r in DATA["edits"][name]["replace"]:
        check(text.count(r["old"]) == 1, f"edit {name}: old text occurs exactly once", r["old"])
        text = text.replace(r["old"], r["new"])
    return text


def program_text(name):
    text = read(frozen("@seed.zorn"))
    for edit in DATA["programs"][name]["edits"]:
        text = apply_edit(text, edit)
    return text


def member_texts(name):
    project = frozen("@seed.zornproj")
    members = json.loads(read(project))["sources"]
    check(members == DATA["members"], "frozen project members", members)
    texts = {m: read(project.parent / m) for m in members}
    for edit in DATA["programs"][name]["edits"]:
        member = DATA["edits"][edit]["member"]
        texts[member] = apply_edit(texts[member], edit)
    return texts


def build_project(tmp, rel, spec):
    layout = DATA["layouts"][spec["layout"]]
    manifest = tmp / rel
    check(manifest.name == layout["manifest"], f"{rel} uses the {spec['layout']} manifest name")
    texts = member_texts(spec["project"])
    sources = []
    for path, parts in layout["files"]:
        target = manifest.parent / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("\n".join(texts[p] for p in parts), encoding="utf-8")
        sources.append(path)
    manifest.write_text(json.dumps({"format": "zorn.project/v1", "sources": sources}), encoding="utf-8")


def hash_of(name):
    return DATA["programs"][name]["ir_hash"]


def commit_of(name):
    return DATA["commits"][name]


def reply_bytes(spec):
    """The saved reply as raw bytes, serialized by hand so malformed variants stay exact."""
    m = spec.get("mutate", {})
    text = program_text(spec["text"])
    if "text_bytes" in m:
        n = m["text_bytes"]
        text = chr(0xE9) * (n // 2) + "a" * (n % 2)
        check(len(text.encode("utf-8")) == n, "text_bytes construction")
    if m.get("invalid_utf8"):
        text += "INVALID_UTF8_HERE"
    text_raw = json.dumps(text, ensure_ascii=False)
    if "text_suffix_raw" in m:
        text_raw = text_raw[:-1] + m["text_suffix_raw"] + '"'
    ir_hash = hash_of(spec["ir_hash"])
    if m.get("ir_hash_upper"):
        ir_hash = ir_hash.upper()
    if "ir_hash_truncate" in m:
        ir_hash = ir_hash[:m["ir_hash_truncate"]]
    result = [['"text"', text_raw], ['"ir_hash"', json.dumps(ir_hash)],
              ['"commit_id"', m.get("commit_raw", str(commit_of(spec["commit_id"])))]]
    for key, new in m.get("result_rename", {}).items():
        check("\\u" in new, "result_rename spells the key with a JSON escape", new)
        for member in result:
            if member[0] == json.dumps(key):
                member[0] = f'"{new}"'
    if "result_drop" in m:
        result = [r for r in result if r[0] != json.dumps(m["result_drop"])]
    result += m.get("result_extra", [])
    top = [['"ok"', "true"], ['"command"', '"managed"'], ['"result"', None], ['"diagnostics"', "[]"]]
    for member in top:
        member[1] = m.get("top_set", {}).get(member[0], member[1])
    top += m.get("top_extra", [])

    def obj(members):
        return "{" + ",".join(f"{k}:{v}" for k, v in members) + "}"
    top[2][1] = obj(result)
    raw = (obj(top) + m.get("trailing", "") + "\n").encode("utf-8")
    raw = raw.replace(b"INVALID_UTF8_HERE", b"\xff")
    if "pad_to" in m:
        check(len(raw) <= m["pad_to"], "pad_to is larger than the reply")
        raw += b" " * (m["pad_to"] - len(raw) - 1) + b"\n"
    return raw


def strings(v):
    if isinstance(v, str):
        return [v]
    items = v.items() if isinstance(v, dict) else enumerate(v) if isinstance(v, list) else ()
    return [s for k, x in items for s in strings(k) + strings(x)]


def build(tmp):
    for rel, spec in DATA["inputs"].items():
        path = tmp / rel
        if "program" in spec:
            path.write_text(program_text(spec["program"]), encoding="utf-8")
        else:
            build_project(tmp, rel, spec)
    replies = tmp / "replies"
    replies.mkdir()
    for case in DATA["cases"]:
        path = replies / f"{case['name']}.json"
        kind = case["reply"].get("file")
        if kind == "missing":
            continue
        if kind == "directory":
            path.mkdir()
        elif kind == "fifo":
            os.mkfifo(path, 0o600)
        else:
            raw = reply_bytes(case["reply"])
            mutate = case["reply"].get("mutate", {})
            # Guard against an escape that was lost on the way to disk: the case would test nothing.
            escape = "\\" + "u"
            if any(escape in s for s in strings(mutate)):
                check(escape.encode() in raw, f"reply {case['name']} keeps its JSON escape")
            check(not mutate.get("invalid_utf8") or b"\xff" in raw, f"reply {case['name']} has an invalid byte")
            path.write_bytes(raw)


def argv(case):
    out = []
    for a in case["args"]:
        if a == "$REPLY":
            out.append(f"replies/{case['name']}.json")
        elif a == "$NONCE":
            out.append(DATA["nonce"])
        elif a.startswith("@"):
            out.append(str(frozen(a)))
        else:
            out.append(a)
    return out


def patch_text(name):
    pin = DATA["patches"][name]
    return read(HERE / pin["file"]) if "file" in pin else None


def expected_params(case):
    spec = case["expect"]["params"]
    params = {"base_commit": commit_of(spec["base_commit"]), "base_ir_hash": hash_of(spec["base_ir_hash"]),
              "source": spec["source"]}
    if "nonce" in spec:
        params["nonce"] = DATA["nonce"] if spec["nonce"] == "$NONCE" else spec["nonce"]
    return params


# ---- CLI ---------------------------------------------------------------------------------------

def run(tmp, args, json_mode=True):
    full = [ZORN] + (["--json"] if json_mode else []) + [str(a) for a in args]
    proc = subprocess.run(full, cwd=tmp, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    return proc.returncode, proc.stdout, proc.stderr


def zorn(tmp, *args):
    rc, out, err = run(tmp, args)
    try:
        env = strict_loads(out)
    except ValueError as e:
        raise OracleFailure(f"`zorn {' '.join(map(str, args))}` printed no single JSON object (exit {rc}): {e}; "
                            f"stdout={out[:400]!r} stderr={err[:400]!r}")
    check(isinstance(env, dict) and env.get("command"), "JSON envelope", env)
    return rc, env


def ok(rc, env, what):
    check(rc == 0 and env.get("ok") is True, f"{what} failed (exit {rc})", env)
    return env["result"]


def failure(rc, env):
    out = {"exit": rc, "code": env["error"]["code"], "details": env["error"].get("details", {})}
    errors = [d for d in env.get("diagnostics", []) if d.get("severity") == "error"]
    if errors and errors[0].get("span"):
        out["diagnostic_file"] = errors[0]["span"].get("file")
    return out


def canonical_source(tmp, path):
    if str(path).endswith(".zornproj"):
        return ok(*zorn(tmp, "pack", path), f"pack {path}")["text"]
    rc, out, _ = run(tmp, ["fmt", path], json_mode=False)
    check(rc == 0, f"fmt {path}")
    return out.decode("utf-8")


# ---- comparator --------------------------------------------------------------------------------

def definitions(patch):
    """Top-level members of a patch body: `fn name`, `struct Name`, `migrate Type` or the line."""
    found = []
    for line in patch.splitlines():
        if not line.startswith("    ") or line[4:5] in (" ", "") or line[4:].startswith(("//", "}")):
            continue
        body = line[4:]
        m = re.match(r"(fn|struct|enum)\s+([\w.]+)", body) or re.match(r"(migrate)\s+(\w+)", body)
        found.append(f"{m.group(1)} {m.group(2)}" if m else body.strip())
    return found


def forbidden(tmp, case):
    """Strings that never enter params: path markers, scratch/checkout roots and every operand path."""
    args = argv(case)
    operands = [a for i, a in enumerate(args) if not a.startswith("--") and (i == 0 or args[i - 1] != "--nonce")]
    return DATA["never_serialized"] + [str(tmp), str(ROOT)] + operands


def judge_params(case, obj, raw, tmp):
    """Compares one params object with the pinned expectation; raises with a stable reason."""
    exp = expected_params(case)
    keys = DATA["keys"]["submit" if "nonce" in exp else "verify"]
    check(isinstance(obj, dict) and sorted(obj) == sorted(keys), "key set", sorted(obj) if isinstance(obj, dict) else obj)
    leaked = [s for s in forbidden(tmp, case) if s in raw]
    check(not leaked, "serialized path", leaked)
    check(obj["base_ir_hash"] == exp["base_ir_hash"], "base_ir_hash",
          {"actual": obj["base_ir_hash"], "expected": exp["base_ir_hash"]})
    check(is_u64(obj["base_commit"]) and obj["base_commit"] == exp["base_commit"], "base_commit",
          {"actual": obj["base_commit"], "expected": exp["base_commit"]})
    if "nonce" in exp:
        check(obj["nonce"] == exp["nonce"], "nonce", {"actual": obj["nonce"], "expected": exp["nonce"]})
    pin = DATA["patches"][exp["source"]]
    source = obj["source"]
    check(isinstance(source, str), "source is a string", source)
    check(definitions(source) == pin["definitions"], "patch definitions",
          {"actual": definitions(source), "expected": pin["definitions"]})
    check(source.startswith(f"patch {DATA['cell']} base #{exp['base_ir_hash']} {{\n"), "source base line", source[:120])
    data = source.encode("utf-8")
    check(len(data) <= TEXT_LIMIT, "source is within 1 MiB", len(data))
    if "file" in pin:
        check(source == patch_text(exp["source"]), f"source equals {pin['file']}")
    else:
        digest = hashlib.sha256(data).hexdigest()
        check(len(data) == pin["bytes"] and digest == pin["sha256"], "source digest",
              {"actual": [len(data), digest], "expected": [pin["bytes"], pin["sha256"]]})


def judge_text(case, rc, stdout, tmp):
    exp = case["expect"]
    check(rc == exp["exit"], "exit", {"actual": rc, "expected": exp["exit"]})
    if rc != 0:
        check(stdout == b"", "stdout on failure", stdout[:200].decode("utf-8", "replace"))
        return
    try:
        obj = strict_loads(stdout)
    except ValueError as e:
        raise OracleFailure(f"stdout is not one strict JSON object: {e}") from None
    judge_params(case, obj, stdout.decode("utf-8"), tmp)


def judge_json(case, rc, stdout, tmp):
    exp = case["expect"]
    check(rc == exp["exit"], "exit", {"actual": rc, "expected": exp["exit"]})
    try:
        env = strict_loads(stdout)
    except ValueError as e:
        raise OracleFailure(f"stdout is not one strict JSON object: {e}") from None
    check(isinstance(env, dict) and env.get("command") == "prepare", "envelope command", env)
    if rc == 0:
        check(sorted(env) == ["command", "diagnostics", "ok", "result"] and env["ok"] is True
              and env["diagnostics"] == [], "success envelope", {k: v for k, v in env.items() if k != "result"})
        judge_params(case, env["result"], stdout.decode("utf-8"), tmp)
        return
    check(env.get("ok") is False and "result" not in env, "failure envelope carries no params", env)
    judge_failure(case, failure(rc, env))


def judge_failure(case, actual):
    exp = case["expect"]
    check(actual["exit"] == exp["exit"] and actual["code"] == exp["code"], "error code",
          {"actual": [actual["exit"], actual["code"]], "expected": [exp["exit"], exp["code"]]})
    for key, name in exp.get("details", {}).items():
        check(actual["details"].get(key) == hash_of(name), f"error details.{key}",
              {"actual": actual["details"].get(key), "expected": hash_of(name)})
    if "diagnostic_file" in exp:
        check(actual.get("diagnostic_file") == exp["diagnostic_file"], "member diagnostic",
              {"actual": actual.get("diagnostic_file"), "expected": exp["diagnostic_file"]})


# ---- reference ---------------------------------------------------------------------------------

def emulate(tmp, case):
    """§10.4 built from existing commands only. Returns ("params", obj) or ("failure", dict)."""
    def fail(exit_code, code, **details):
        return "failure", {"exit": exit_code, "code": code, "details": details}

    pos, opts = [], {}
    args = argv(case)
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("--migrate", "--nonce"):
            if a in opts or i + 1 >= len(args):
                return fail(2, "E_USAGE")
            opts[a] = args[i + 1]
            i += 2
        elif a.startswith("--"):
            return fail(2, "E_USAGE")
        else:
            pos.append(a)
            i += 1
    if len(pos) != 3 or ("--nonce" in opts and not HEX32.match(opts["--nonce"])):
        return fail(2, "E_USAGE")
    reply_path, before, edited = pos

    # 1. The saved reply: one regular file, bounded, strict envelope.
    try:
        fd = os.open(tmp / reply_path, os.O_RDONLY | os.O_NONBLOCK)
    except OSError:
        return fail(3, "E_IO")
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return fail(3, "E_IO")
        with os.fdopen(fd, "rb", closefd=False) as f:
            raw = f.read(FILE_LIMIT + 1)
    finally:
        os.close(fd)
    if len(raw) > FILE_LIMIT:
        return fail(2, "E_USAGE")
    try:
        env = strict_loads(raw)
    except ValueError:
        return fail(2, "E_USAGE")
    if not (isinstance(env, dict) and sorted(env) == ["command", "diagnostics", "ok", "result"]
            and env["command"] == "managed" and env["ok"] is True and env["diagnostics"] == []):
        return fail(2, "E_USAGE")
    saved = env["result"]
    if not (isinstance(saved, dict) and sorted(saved) == ["commit_id", "ir_hash", "text"]
            and isinstance(saved["text"], str) and len(saved["text"].encode("utf-8")) <= TEXT_LIMIT
            and isinstance(saved["ir_hash"], str) and HEX64.match(saved["ir_hash"]) and is_u64(saved["commit_id"])):
        return fail(2, "E_USAGE")

    # 2. The pristine workspace, before the edit is read.
    rc, ir = zorn(tmp, "ir", before)
    if rc != 0:
        return "failure", failure(rc, ir)
    actual = ir["result"]["ir_hash"]
    if actual != saved["ir_hash"]:
        return fail(1, "E_PATCH_STALE_BASE", expected=saved["ir_hash"], actual=actual)
    if canonical_source(tmp, before) != saved["text"]:
        return fail(2, "E_USAGE")

    # 3. The ordinary offline derivation.
    rc, derived = zorn(tmp, "diff", before, edited, *(["--migrate", opts["--migrate"]] if "--migrate" in opts else []))
    if rc != 0:
        return "failure", failure(rc, derived)
    derived = derived["result"]
    check(derived["base_ir_hash"] == saved["ir_hash"], "diff is anchored to the saved hash", derived["base_ir_hash"])
    if len(derived["text"].encode("utf-8")) > TEXT_LIMIT:
        return fail(2, "E_USAGE")
    params = {"base_commit": saved["commit_id"], "base_ir_hash": saved["ir_hash"], "source": derived["text"]}
    if "--nonce" in opts:
        params["nonce"] = opts["--nonce"]
    return "params", params


def reference_static(tmp):
    four = json.loads(read(frozen("extents_expectations")))["four"]
    check(hash_of("seed") == four["ir_hash"] and DATA["programs"]["seed"]["state_type_hash"] == four["state_type_hash"],
          "seed pins agree with the frozen v0.4 expectations")
    check(program_text("seed") == read(frozen("@seed.zorn")), "seed is four.zorn unchanged")
    for name, pin in DATA["programs"].items():
        path = tmp / f"program_{name}.zorn"
        path.write_text(program_text(name), encoding="utf-8")
        if "invalid" in pin:
            rc, env = zorn(tmp, "check", path)
            check(rc == 1 and env["error"]["code"] == pin["invalid"], f"program {name} is invalid", env.get("error"))
            continue
        ir = ok(*zorn(tmp, "ir", path), f"ir {name}")
        check(ir["cell_name"] == DATA["cell"], f"{name} cell name", ir["cell_name"])
        for key in ("ir_hash", "state_type_hash"):
            check(ir[key] == pin[key], f"pinned {name} {key}", {"actual": ir[key], "pinned": pin[key]})
        canon = canonical_source(tmp, path)
        check(canon == program_text(pin.get("canonical", name)),
              f"{name} canonical source is {pin.get('canonical', name)}")
    check(len({hash_of(n) for n in ("seed", "live", "edited", "stale_edited")}) == 4, "the four FIFO programs differ")
    print("ok: pinned programs, hashes and canonical forms")

    for rel, spec in DATA["inputs"].items():
        if "project" not in spec or "invalid" in DATA["programs"][spec["project"]]:
            continue
        packed = ok(*zorn(tmp, "pack", rel), f"pack {rel}")
        check(packed["text"] == program_text(spec["project"]) and packed["ir_hash"] == hash_of(spec["project"]),
              f"{rel} packs to the {spec['project']} program")
    packed = ok(*zorn(tmp, "pack", frozen("@seed.zornproj")), "pack the frozen project")
    check(packed["text"] == read(frozen("@seed.zorn")), "the frozen project packs to four.zorn")
    print("ok: project forms pack to their single-file programs; member paths stay out of the text")

    for name, pin in DATA["patches"].items():
        text = patch_text(name)
        if text is not None:
            rc, out, _ = run(tmp, ["fmt", "--check", HERE / pin["file"]], json_mode=False)
            check(rc == 0, f"{pin['file']} is canonical")
            check(text.startswith(f"patch {DATA['cell']} base #{hash_of(pin['base'])} {{\n"), f"{pin['file']} base line")
            check(definitions(text) == pin["definitions"], f"{pin['file']} definitions", definitions(text))
    hazard = DATA["hazard"]
    result = ok(*zorn(tmp, "diff", hazard["base"], hazard["edited"]), "diff from the live text to a stale edit")
    check(result["changed"] == hazard["changed"] and result["base_ir_hash"] == hash_of("live"),
          "the stale diff is a valid patch that also reverts the colleague's step", result["changed"])
    print("ok: hand-written patches are canonical; the stale-workspace diff would revert work_queue.step")
    return result["text"]


def reference_diffs(tmp):
    """`diff` emits exactly the pinned patches for every successful case."""
    for case in DATA["cases"]:
        if case["expect"]["exit"] != 0:
            continue
        a = argv(case)
        pos = [x for i, x in enumerate(a) if not x.startswith("--") and (i == 0 or a[i - 1] not in ("--migrate", "--nonce"))]
        migrate = a[a.index("--migrate") + 1:a.index("--migrate") + 2] if "--migrate" in a else []
        result = ok(*zorn(tmp, "diff", pos[1], pos[2], *(["--migrate"] + migrate if migrate else [])), f"diff for {case['name']}")
        pin = DATA["patches"][case["expect"]["params"]["source"]]
        actual = {"base_ir_hash": result["base_ir_hash"], "ir_hash": result["ir_hash"], "changed": result["changed"],
                  "added": result["added"], "removed": result["removed"], "reordered": result["reordered"]}
        expect = {"base_ir_hash": hash_of(pin["base"]), "ir_hash": hash_of(pin["ir_hash"]), "changed": pin["changed"],
                  "added": [], "removed": [], "reordered": False}
        check(actual == expect, f"diff result for {case['name']}", {"actual": actual, "expected": expect})
        params = expected_params(case)
        judge_params(case, {**params, "source": result["text"]}, json.dumps({**params, "source": result["text"]}), tmp)
    print("ok: offline diff emits the pinned patch for every valid case")


def reference_cases(tmp):
    for case in DATA["cases"]:
        try:
            kind, value = emulate(tmp, case)
            exp = case["expect"]
            if exp["exit"] == 0:
                check(kind == "params", "emulation succeeds", value)
                raw = json.dumps(value)
                judge_params(case, strict_loads(raw), raw, tmp)
            else:
                check(kind == "failure", "emulation fails", value)
                judge_failure(case, value)
        except OracleFailure as err:
            raise OracleFailure(f"[{case['name']}] {err}") from None
    print(f"ok: the §10.4 emulation over existing commands gives all {len(DATA['cases'])} pinned outcomes")


# ---- candidate ---------------------------------------------------------------------------------

def candidate_cases(tmp):
    rc, out, _ = run(tmp, ["prepare"], json_mode=True)
    try:
        env = strict_loads(out)
    except ValueError:
        env = {}
    error = env.get("error", {}) if isinstance(env, dict) else {}
    check(env.get("command") == "prepare" and error.get("code") == "E_USAGE"
          and "unknown command" not in error.get("message", "") and "commands" not in error.get("details", {}),
          "`zorn prepare` exists (usage error without operands)", env or out[:200].decode("utf-8", "replace"))
    for case in DATA["cases"]:
        try:
            args = ["prepare", *argv(case)]
            rc, out, _ = run(tmp, args, json_mode=False)
            judge_text(case, rc, out, tmp)
            rc2, out2, _ = run(tmp, args, json_mode=False)
            check(rc2 == rc and out2 == out, "identical inputs give identical output")
            rc3, out3, _ = run(tmp, args, json_mode=True)
            judge_json(case, rc3, out3, tmp)
            if rc == 0:
                check(strict_loads(out3)["result"] == strict_loads(out), "--json wraps the text-mode params once")
        except OracleFailure as err:
            raise OracleFailure(f"[{case['name']}] {err}") from None
        except subprocess.TimeoutExpired:
            raise OracleFailure(f"[{case['name']}] prepare did not finish within 60 s") from None
    print(f"ok: prepare matches all {len(DATA['cases'])} pinned cases in text and --json mode")


# ---- self-check --------------------------------------------------------------------------------

def mutant(case, name, tmp, hazard_patch):
    exp = case["expect"]
    if exp["exit"] != 0:
        good = None
    else:
        good = expected_params(case)
        pin = DATA["patches"][good["source"]]
        check("file" in pin, "self-check cases use file-pinned patches")
        good["source"] = patch_text(good["source"])
    dump = lambda o: (json.dumps(o) + "\n").encode("utf-8")
    if name == "commit_substituted":
        return 0, dump({**good, "base_commit": commit_of("fresh")})
    if name == "commit_rounded":
        return 0, dump({**good, "base_commit": commit_of("rounded")})
    if name == "commit_float_spelling":
        return 0, dump(good).replace(str(good["base_commit"]).encode(), f"{good['base_commit']}.0".encode())
    if name == "reverted_definition":
        return 0, dump({**good, "source": hazard_patch})
    if name == "nonce_in_verify":
        return 0, dump({**good, "nonce": DATA["nonce"]})
    if name == "path_key_in_verify":
        return 0, dump({**good, "path": "relocated_live/workspace.zornproj"})
    if name == "path_in_source":
        member = DATA["layouts"]["relocated"]["files"][0][0]
        return 0, dump({**good, "source": good["source"].replace(" {\n", f" {{\n    // {member}\n", 1)})
    if name == "nonce_replaced":
        return 0, dump({**good, "nonce": "f" * 32})
    if name == "stale_accepted":
        stale = {"base_commit": commit_of("saved"), "base_ir_hash": hash_of("live"), "source": hazard_patch}
        return 0, dump(stale)
    if name == "params_on_failure":
        return exp["exit"], dump({"base_commit": commit_of("saved"), "base_ir_hash": hash_of("live"), "source": hazard_patch})
    raise OracleFailure(f"unknown mutant {name}")


def self_check(tmp, hazard_patch):
    cases = {c["name"]: c for c in DATA["cases"]}
    for name in sorted({m["case"] for m in DATA["self_check"]}):
        case = cases[name]
        if case["expect"]["exit"] == 0:
            params = expected_params(case)
            params["source"] = patch_text(params["source"])
            judge_text(case, 0, (json.dumps(params) + "\n").encode("utf-8"), tmp)
            envelope = {"ok": True, "command": "prepare", "result": params, "diagnostics": []}
            judge_json(case, 0, json.dumps(envelope).encode("utf-8"), tmp)
        else:
            judge_text(case, case["expect"]["exit"], b"", tmp)
    for m in DATA["self_check"]:
        rc, out = mutant(cases[m["case"]], m["mutant"], tmp, hazard_patch)
        try:
            judge_text(cases[m["case"]], rc, out, tmp)
        except OracleFailure as err:
            check(str(err).startswith(m["fails"]), f"self-check {m['mutant']} fails for the right reason",
                  {"expected": m["fails"], "actual": str(err)[:300]})
        else:
            raise OracleFailure(f"self-check: {m['mutant']} ({m['why']}) was not detected")
        print(f"ok: self-check rejects {m['mutant']} ({m['fails']})")


# ---- main --------------------------------------------------------------------------------------

def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--reference", action="store_true", help="prove the fixtures with existing commands only")
    mode.add_argument("--candidate", action="store_true", help="compare `zorn prepare` with the fixtures")
    opts = parser.parse_args()
    if not Path(ZORN).is_file():
        print(f"FAIL: {ZORN} is missing; run `cargo build --locked --manifest-path compiler/Cargo.toml "
              "-p zorn-cli --bin zorn` first", file=sys.stderr)
        return 1
    tmp = Path(tempfile.mkdtemp(prefix="zorn-prepare.")).resolve()
    try:
        build(tmp)
        hazard_patch = reference_static(tmp)
        if opts.reference:
            reference_diffs(tmp)
            reference_cases(tmp)
        else:
            candidate_cases(tmp)
        self_check(tmp, hazard_patch)
    except OracleFailure as err:
        print(f"FAIL: {err}", file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(tmp)
    print(f"ok: managed prepare oracle ({'reference' if opts.reference else 'candidate'})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
