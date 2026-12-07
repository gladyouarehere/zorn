#!/usr/bin/env python3
"""Exercise the dependency contract on a finite model of a live program."""

import copy
import hashlib
import json
from pathlib import Path


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def digest(payload):
    return hashlib.sha256(payload).hexdigest()


class Job:
    def __init__(self, cache):
        self.cache = cache
        self.completed = {}
        self.misses = {}

    def check(self, kind, subject, inputs, compute):
        preimage = canonical({
            "agentlang": f"incremental-oracle/{kind}/v1", "subject": subject, "inputs": inputs,
        })
        key = digest(preimage)
        entry = self.cache.get(key) if self.cache is not None else None
        if entry is not None:
            provenance, recorded, payload, checksum = entry
            if provenance == "compiler" and recorded == preimage and digest(payload) == checksum:
                try:
                    return json.loads(payload)
                except ValueError:
                    pass
        self.misses.setdefault(kind, []).append(subject)
        result = compute()
        payload = canonical(result)
        self.completed[key] = ("compiler", preimage, payload, digest(payload))
        return result

    def publish(self):
        if self.cache is not None:
            self.cache.update(self.completed)


def edit(program, changes):
    candidate = copy.deepcopy(program)
    for path, value in changes.items():
        parent = candidate
        *parents, field = path.split("/")
        for name in parents:
            parent = parent[name]
        parent[field] = value
    return candidate


def checked_body(function, referenced):
    op, operand = function["body"]
    actual = function["type"] if op == "literal" else referenced["type"]
    if actual is None:
        return {"error": "E_UNKNOWN_NAME", "details": {"name": operand}}
    if actual != function["type"]:
        return {"error": "E_TYPE_MISMATCH", "details": {
            "expected": function["type"], "actual": actual,
        }}
    missing = sorted(set(referenced.get("caps", [])) - set(function.get("caps", [])))
    if missing:
        return {"error": "E_CAP_MISSING", "details": {"missing": missing}}
    return {"type": actual, "warn": function.get("unused", False)}


def references(program, function):
    op, operand = function["body"]
    if op == "call":
        definition = program["functions"].get(operand, {})
        return {"type": definition.get("type"), "caps": definition.get("caps", [])}
    if op == "field":
        return {"type": program["layout"].get(operand)}
    if op == "import":
        return program["imports"].get(operand, {"type": None})
    return {}


def projection(program, checked_types=None):
    # This fixture spelling represents the current canonical source and its offsets.
    header = ["// " + comment for comment in program["comments"]]
    declarations = [f"{name} {canonical(body).decode()}" for name, body in program["functions"].items()]
    source = "\n".join(header + declarations) + "\n"
    if checked_types is None:
        checked_types = {name: fn["type"] for name, fn in program["functions"].items()}
    ir = canonical({**program, "functions": list(program["functions"].items()),
                    "checked_types": checked_types})
    return source, ir


def graph(program):
    # Include unreachable definitions and resolve current edges before any cache read.
    edges = {name: body[1] for name, fn in program["functions"].items()
             if (body := fn["body"])[0] == "call"}
    summaries = {}
    for root in program["functions"]:
        seen = set()
        name = root
        while name in edges and name not in seen:
            seen.add(name)
            name = edges[name]
        summaries[root] = {
            "edges": sorted((name, edges[name]) for name in seen),
            "cycle": name in seen,
        }
    return summaries


def probation_delta(program, state):
    name = "step"
    visited = set()
    while name not in visited:
        visited.add(name)
        op, operand = program["functions"][name]["body"]
        if op == "literal":
            return operand
        if op == "field":
            return state
        if op == "import":
            return 0  # Fixed capability input for the model.
        name = operand
    return None


def activate(program, manifest, live, case):
    # These are simulated host decisions for a qualified candidate.
    def refused(code, rolled_back=False):
        return {"code": code, "rolled_back": rolled_back, **live}

    if case.get("advance"):
        return {**refused("E_PATCH_STALE_BASE"), "commit": live["commit"] + 1}
    gate = case.get("gate")
    if gate:
        return refused(gate)
    caps = set(manifest["caps"])
    if caps - set(live["grants"]) and not case.get("approved"):
        return refused("E_CAP_NOT_GRANTED")
    migration = manifest["migration"]
    value = live["state"] + (migration["add"] if migration else 0)
    if value > program["invariant"]:
        return refused("E_INVARIANT_VIOLATION")
    delta = probation_delta(program, value)
    if delta is None:
        return {**refused("E_PROBATION_TRAP", rolled_back=True), "fault": "TRAP_STACK_OVERFLOW"}
    probation = value + delta
    if probation > program["invariant"]:
        return refused("E_INVARIANT_VIOLATION", rolled_back=True)
    return {
        "commit": live["commit"] + 1, "ir_hash": manifest["ir_hash"],
        "state": probation, "grants": sorted(set(live["grants"]) | caps),
    }


def run(base, program, profile, case, cache=None):
    job = Job(cache)
    _, base_ir = projection(base)
    base_hash = digest(base_ir)
    live = {"commit": 7, "ir_hash": base_hash, "state": 3, "grants": []}
    supplied_commit = case.get("base_commit", live["commit"])
    if supplied_commit != live["commit"] or case.get("base_ir_hash", base_hash) != base_hash:
        return {"outcome": {"code": "E_PATCH_STALE_BASE", "rolled_back": False, **live}}, job.misses

    migration = case.get("migration")
    if program == base and migration is None and not case.get("seed"):
        return {"outcome": {"code": "E_PATCH_NOOP", "rolled_back": False, **live}}, job.misses

    diagnostics = []
    summaries = graph(program)
    checked = {}
    for name, function in program["functions"].items():
        inputs = [function, references(program, function), profile["abi"], profile["verifier"]]
        result = job.check("body", name, inputs, lambda: checked_body(*inputs[:2]))
        checked[name] = result
        if "error" in result or result["warn"]:
            inherited = (name not in case.get("authored", [])
                         and function == base["functions"].get(name))
            origin = base if inherited else program
            line = list(origin["functions"]).index(name) + 1 + len(origin["comments"])
            diagnostics.append({
                "code": result.get("error", "W_UNUSED_VARIABLE"),
                "details": result.get("details", {"name": "unused"}),
                "span": {"file": "base.al" if inherited else case.get("path", "candidate.al"),
                         "line": line, "col": 1, "end_line": line, "end_col": 7},
                "severity": "warning" if "warn" in result else "error",
                "message": "unused binding" if "warn" in result else "invalid body",
            })
            if "warn" in result:
                diagnostics[-1]["fixes"] = [{
                    "span": diagnostics[-1]["span"], "replacement": "_unused",
                    "description": "mark the binding unused",
                }]

    observation = {"diagnostics": diagnostics}
    if any(d["code"].startswith("E_") for d in diagnostics):
        return observation, job.misses

    source, ir = projection(program, {name: result["type"] for name, result in checked.items()})
    for name, summary in summaries.items():
        summaries[name] = job.check("graph", name, summary, lambda: summary)
    invariant = [program["invariant"], program["layout"], program["caps"]]
    job.check("invariant", "state", invariant, lambda: invariant)

    if migration is not None:
        migration = {"old": base["layout"], "new": program["layout"], **migration}
        job.check("migration", "state", migration, lambda: migration)
    compile_profile = {key: value for key, value in profile.items() if key != "linker"}
    for name, function in program["functions"].items():
        fragment = [name, function, checked[name], references(program, function), summaries[name]]
        code = job.check("generated", name, fragment, lambda: digest(canonical(fragment)))
        native = [code, compile_profile]
        job.check("object", name, native, lambda: digest(canonical(native)))

    manifest = {
        "ir_hash": digest(ir), "base_ir_hash": base_hash, "abi": profile["abi"],
        "layout": program["layout"], "imports": program["imports"], "caps": program["caps"],
        "invariant": program["invariant"], "migration": migration, "profile": profile,
    }
    # Link and final qualification are whole-candidate work on every verified trial.
    job.misses["link"] = ["generation"]
    job.misses["qualify"] = ["generation"]
    if case.get("qualification_failure"):
        observation.update(outcome={"code": "E_CC_FAILED", "rolled_back": False, **live})
        return observation, job.misses
    job.publish()
    observation.update(ir=ir, source=source, manifest=manifest)
    if not case.get("seed"):
        observation["outcome"] = activate(program, manifest, live, case)
    return observation, job.misses


def seed_cache(base, profile, variants, seeds, cases):
    cache = {}
    run(base, base, profile, {"seed": True}, cache)
    for name in seeds:
        run(base, variants[name], profile, {"seed": True, "migration": cases[name].get("migration")}, cache)
    return cache


def verify_vectors():
    vectors = json.loads(Path(__file__).with_name("vectors.json").read_text())
    base = vectors["base"]
    for index in range(vectors["fanout"]):
        base["functions"][f"caller_{index}"] = {"type": "u64", "body": ["call", "rule"]}

    profile = vectors["profile"]
    cases = vectors["cases"]
    variants = {case["name"]: edit(base, case.get("changes", {})) for case in cases}
    by_name = {case["name"]: case for case in cases}
    assert len(by_name) == len(cases), "duplicate case name"
    for case in cases:
        name = case["name"]
        before = variants[case["base"]] if "base" in case else base
        after = variants[case["candidate"]] if "candidate" in case else variants[name]
        build = {**profile, **case.get("profile", {})}
        cache = seed_cache(base, profile, variants, case.get("seeds", []), by_name)
        damage = case.get("damage")
        if damage:
            if damage == "missing":
                cache.clear()
            else:
                position, value = {"digest": (3, "bad checksum"), "owner": (0, "client")}[damage]
                cache = {key: entry[:position] + (value,) + entry[position + 1:]
                                 for key, entry in cache.items()}
        old_entries = cache.copy()
        cold, cold_misses = run(before, after, build, case)
        warm, misses = run(before, after, build, case, cache)
        assert cold == warm, name
        if damage:
            assert misses == cold_misses, name
        expected = case["expect"]
        for kind, wanted in expected.get("misses", {}).items():
            actual = misses.get(kind, [])
            assert (len(actual) if isinstance(wanted, int) else actual) == wanted, (name, kind, actual)
        codes = sorted({row["code"] for row in warm.get("diagnostics", [])})
        default_codes = ["W_UNUSED_VARIABLE"] if "diagnostics" in warm else []
        assert codes == expected.get("codes", default_codes), (name, codes)
        if "diagnostic" in expected:
            diagnostic = next(row for row in warm["diagnostics"]
                              if row["code"] == expected["diagnostic"]["code"])
            assert all(diagnostic[key] == value for key, value in expected["diagnostic"].items()), name
            if "fixes" in diagnostic:
                assert diagnostic["fixes"][0]["span"] == diagnostic["span"], name
        if "error_count" in expected:
            assert sum(row["code"].startswith("E_") for row in warm["diagnostics"]) == expected["error_count"], name
        outcome = warm.get("outcome", {})
        for key in ("code", "rolled_back", "state", "commit", "grants", "fault"):
            if key in expected:
                assert outcome[key] == expected[key], (name, key, outcome)
        if "link" in misses:
            assert misses["link"] == misses["qualify"] == ["generation"], name
        if "manifest" in warm:
            manifest = warm["manifest"]
            assert manifest["ir_hash"] == digest(warm["ir"]), name
            assert manifest["base_ir_hash"] == digest(projection(before)[1]), name
            assert manifest["ir_hash"] == digest(projection(after)[1]), name
            if "returns_to_seed" in expected:
                assert (manifest["ir_hash"] == digest(projection(base)[1])) == expected["returns_to_seed"], name
            assert manifest["migration"] == (
                {"old": before["layout"], "new": after["layout"], **case["migration"]}
                if "migration" in case else None
            ), name
        else:
            assert "ir" not in warm and "source" not in warm, name
            assert cache == old_entries, name
    print(f"{len(cases)} incremental verification and build vectors passed")


if __name__ == "__main__":
    verify_vectors()
