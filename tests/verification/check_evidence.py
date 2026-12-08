#!/usr/bin/env python3
"""Checks the audit evidence of coverage.md against the repository.

    python3 tests/verification/check_evidence.py [coverage.md]

1. Every backticked reference in the part of coverage.md after the line
   "## Audit evidence" must resolve. The forms are:

    zorn-cli/tests/cli.rs::live_counter_lifecycle     Rust test (compiler/crates/...): `fn NAME` in the file
    zorn-syntax/src/lexer.rs::tests::name              Rust test in a src module (last segment is the fn)
    test_host.c:test_park                            C test (runtime/tests/...): NAME defined in the file
    runtime/qualification/test_check.py:test_x       Python test: `def NAME` in the file
    e2e/store/run.sh  conformance/run/x.zorn           files under tests/ (or any repo-relative path)
    e2e/store/run.sh:kill_after_patch                shell case: NAME appears in the file

2. Every case key of the planned tables (before "## Audit evidence") has exactly
   one evidence row, every evidence row names a planned key, and the status line
   at the top ("N rows covered, M partial, K design review") matches the rows.

3. Every `E_`, `W_` and `TRAP_` name in DESIGN.md appears in at least one test
   source (tests/, compiler/crates/*/tests/, src tests.rs files, runtime/tests/,
   runtime/qualification/test_*.py). A mention is necessary, not sufficient:
   the audit table says which test asserts the outcome.

It prints the number of rows per status, so a reviewer sees what the table
claims, and exits 1 if any check fails. It checks that cited tests exist, not
that they pass: run the suites for that (README.md, "Re-running the audit").
"""
import glob
import os
import re
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
STATUSES = ("covered", "partial", "design review", "open question", "skipped")


def resolve(path):
    if path.startswith("zorn-"):
        return os.path.join("compiler/crates", path)
    if re.fullmatch(r"test_\w+\.c", path):
        return os.path.join("runtime/tests", path)
    if path.startswith(("e2e/", "conformance/", "model/", "verification/")):
        return os.path.join("tests", path)
    return path


# A path has a directory part, or is a runtime test file; `ir.json` or a case key is not a path.
REF = re.compile(r"`((?:[A-Za-z0-9_.-]+/)+[A-Za-z0-9_.-]+\.(?:rs|c|h|py|sh|zorn|json|md)|test_\w+\.c)((?:::|:)[A-Za-z0-9_:]+)?`")
# Planned case keys: "| `host.park` |" in the language and host tables, "| WIRE-1 discovery · §8.1 |" in the
# wire and CLI tables. Evidence rows: "| `host.park` | Partial |".
PLANNED_DOTTED = re.compile(r"^\| `([a-z]+\.[a-z0-9-]+)` \|")
PLANNED_UPPER = re.compile(r"^\| ([A-Z]+-[A-Za-z0-9-]+)\b[^|]*· §")
EVIDENCE_KEY = re.compile(r"^\| `([^`]+)` \|")
HEADER = re.compile(r"(\d+) rows covered, (\d+) partial, (\d+) design review")
NAME = re.compile(r"\b(?:E|W|TRAP)_[A-Z0-9]+(?:_[A-Z0-9]+)*\b")
TEST_SOURCES = ("tests/**/*", "compiler/crates/*/tests/**/*", "compiler/crates/*/src/**/tests.rs",
                "compiler/crates/*/src/**/tests/**/*", "runtime/tests/**/*", "runtime/qualification/test_*.py")


def check(ref_file, member):
    path = resolve(ref_file)
    full = os.path.join(ROOT, path)
    if ref_file.endswith("/") or not os.path.exists(full):
        return f"{path}: no such file"
    if not member:
        return None
    if os.path.isdir(full):
        return f"{path}: is a directory"
    text = open(full, encoding="utf-8", errors="replace").read()
    name = member.lstrip(":").split("::")[-1]
    if path.endswith(".rs"):
        pattern = rf"\bfn\s+{re.escape(name)}\b"
    elif path.endswith(".py"):
        pattern = rf"\bdef\s+{re.escape(name)}\b"
    elif path.endswith(".c"):
        pattern = rf"\b{re.escape(name)}\s*\("
    else:
        pattern = rf"\b{re.escape(name)}\b"
    if not re.search(pattern, text):
        return f"{path}: no {name}"
    return None


def keys(lines, start, doc):
    """Compares the planned case keys with the keys of the evidence rows."""
    errors = []
    planned = []
    for line in lines[:start]:
        match = PLANNED_DOTTED.match(line) or PLANNED_UPPER.match(line)
        if match:
            planned.append(match.group(1))
    evidence = {}
    for number, line in enumerate(lines[start:], start + 1):
        match = EVIDENCE_KEY.match(line)
        if match:
            key = match.group(1)
            if key in evidence:
                errors.append(f"{doc}:{number}: second evidence row for {key} (first at line {evidence[key]})")
            evidence.setdefault(key, number)
    for key in planned:
        if key not in evidence:
            errors.append(f"{doc}: planned key {key} has no evidence row")
    for key, number in evidence.items():
        if key not in planned:
            errors.append(f"{doc}:{number}: evidence row {key} is not a planned key")
    duplicates = sorted({k for k in planned if planned.count(k) > 1})
    for key in duplicates:
        errors.append(f"{doc}: planned key {key} appears more than once")
    return errors, len(planned)


def names():
    """Returns the code names of DESIGN.md by prefix and those no test source mentions."""
    found = set(NAME.findall(open(os.path.join(ROOT, "DESIGN.md"), encoding="utf-8").read()))
    by_prefix = {p: sum(1 for n in found if n.startswith(p + "_")) for p in ("E", "W", "TRAP")}
    mentioned = set()
    for pattern in TEST_SOURCES:
        for path in glob.glob(os.path.join(ROOT, pattern), recursive=True):
            if not os.path.isfile(path) or os.path.relpath(path, ROOT).startswith("tests/verification/"):
                continue
            mentioned.update(NAME.findall(open(path, encoding="utf-8", errors="replace").read()))
    return by_prefix, sorted(found - mentioned)


def main():
    doc = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "tests/verification/coverage.md")
    shown = os.path.relpath(doc, ROOT)
    lines = open(doc, encoding="utf-8").read().splitlines()
    try:
        start = next(i for i, line in enumerate(lines) if line.startswith("## Audit evidence"))
    except StopIteration:
        print(f"{doc}: no '## Audit evidence' section", file=sys.stderr)
        return 1
    errors, refs, counts = [], 0, {s: 0 for s in STATUSES}
    for number, line in enumerate(lines[start:], start + 1):
        cells = [c.strip() for c in line.split("|")]
        if line.startswith("| `") and len(cells) > 2:
            status = cells[2].lower()
            for s in STATUSES:
                if status.startswith(s):
                    counts[s] += 1
        for match in REF.finditer(line):
            refs += 1
            problem = check(match.group(1), match.group(2))
            if problem:
                errors.append(f"{shown}:{number}: {problem}")
    unresolved = len(errors)
    key_errors, planned = keys(lines, start, shown)
    errors += key_errors
    for number, line in enumerate(lines[:start], 1):
        claim = HEADER.search(line)
        if claim:
            stated = tuple(int(n) for n in claim.groups())
            actual = (counts["covered"], counts["partial"], counts["design review"])
            if stated != actual:
                errors.append(f"{shown}:{number}: status line says {stated[0]} covered, {stated[1]} partial, "
                              f"{stated[2]} design review; the evidence rows say {actual[0]}, {actual[1]}, {actual[2]}")
    by_prefix, unmentioned = names()
    errors += [f"DESIGN.md: {n} appears in no test source" for n in unmentioned]
    for error in errors:
        print(error, file=sys.stderr)
    summary = ", ".join(f"{n} {s}" for s, n in counts.items() if n)
    print(f"evidence: {refs} references checked, {unresolved} unresolved; rows: {summary}")
    print(f"keys: {planned} planned, {len(key_errors)} mismatches")
    print("names: " + " + ".join(f"{n} {p}_" for p, n in by_prefix.items())
          + f" in DESIGN.md, {len(unmentioned)} without a test mention")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
