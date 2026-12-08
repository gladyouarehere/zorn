#!/usr/bin/env python3
"""Generate and check the A94 vectors. See README.md for CLI verification."""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile


MIB = 1024 * 1024
HELPER = b"fn words(n: u64) -> u64 { return n; }\n"
MAIN = b'if words(2) == 2 { println("two words"); }\n'
CASES = (
    "manifest-bytes",
    "member-count",
    "aggregate-source",
    "direct-libraries",
    "transitive-libraries",
    "version-requirements",
    "package-descriptor",
)


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def json_bytes(value):
    return json.dumps(value, separators=(",", ":")).encode("utf-8")


def pad(data, size):
    require(len(data) <= size, "padding target is smaller than the fixture")
    return data.ljust(size, b" ")


def make_project(root, case):
    root.mkdir()
    members = {"helpers.zorn": HELPER, "main.zorn": MAIN}
    if case == "member-count":
        members.update({f"empty{i}.zorn": b"" for i in range(255)})
    if case == "aggregate-source":
        members["helpers.zorn"] = pad(HELPER, 4 * MIB)
    for name, source in members.items():
        (root / name).write_bytes(source)
    # This file must never be discovered by a project reader.
    (root / "unlisted.zorn").write_bytes(b"@\n")

    manifest = {"format": "zorn.project/v3", "sources": list(members)}
    if case in {"direct-libraries", "transitive-libraries", "version-requirements", "aggregate-source"}:
        libs = root / "libs"
        libs.mkdir()
        count = 2 if case == "aggregate-source" else 65
        names = [f"lib{i:02}" for i in range(count)]
        for i, name in enumerate(names):
            library = {"format": manifest["format"], "name": name, "version": "1.0.0",
                       "sources": [f"{name}.zorn"]}
            if case != "direct-libraries" and i + 1 < count:
                library["libraries"] = [f"{names[i + 1]}.zornproj"]
            (libs / f"{name}.zornproj").write_bytes(json_bytes(library))
            source = b" " * (4 * MIB) if case == "aggregate-source" and i == 1 else b""
            (libs / f"{name}.zorn").write_bytes(source)
        # The second transitive library is also directly listed, exercising shared manifest identity.
        listed = names if case == "direct-libraries" else names[:2]
        if case == "aggregate-source":
            listed = names[:1]
        manifest["libraries"] = [f"libs/{name}.zornproj" for name in listed]
        if case == "version-requirements":
            manifest["requires"] = [{"name": name, "version": "1.0.0"} for name in names]
    data = json_bytes(manifest)
    project = root / "app.zornproj"
    project.write_bytes(pad(data, 65_537) if case == "manifest-bytes" else data)
    return project


class QuotaExceeded(Exception):
    def __init__(self, path, limit, observed, index):
        self.details = {"path": path, "reason": "quota", "kind": "input_bytes",
                        "limit": limit, "observed": observed}
        if index is not None:
            self.details["index"] = index


def project_inputs(project, limit=None):
    """Collect ordered input bytes for these fixtures, with a test-only actual-read quota."""
    snapshot = {}
    by_identity = {}
    observed = 0

    def read(path, stream, index=None):
        nonlocal observed
        data = stream.read() if limit is None else stream.read(limit - observed + 1)
        observed += len(data)
        if limit is not None and observed > limit:
            raise QuotaExceeded(str(path.relative_to(project.parent)), limit, observed, index)
        return data

    def visit(path):
        with path.open("rb") as stream:
            # Fixture paths are trusted. Use the opened file to identify shared manifests.
            identity = os.fstat(stream.fileno())
            key = identity.st_dev, identity.st_ino
            if key in by_identity:
                return by_identity[key]
            data = read(path, stream)
        document = json.loads(data)
        by_identity[key] = path
        sources = []
        for index, name in enumerate(document["sources"]):
            member = path.parent / name
            with member.open("rb") as stream:
                sources.append(read(member, stream, index))
        edges = []
        snapshot[path] = (data, sources, edges)
        edges.extend(visit(path.parent / name) for name in document.get("libraries", []))
        return path

    visit(project)
    return snapshot


def verify_scale(case, snapshot):
    data, sources, libraries = next(iter(snapshot.values()))
    source_sizes = [len(source) for _, members, _ in snapshot.values() for source in members]
    if case == "manifest-bytes":
        require(len(data) == 65_537, case)
    elif case == "member-count":
        require(len(sources) == 257, case)
    elif case == "aggregate-source":
        require(len(snapshot) == 3 and sum(map(len, sources)) < 8 * MIB, case)
        require(max(source_sizes) < 8 * MIB < sum(source_sizes), case)
    elif case == "direct-libraries":
        require(len(libraries) == 65 and len(snapshot) == 66, case)
    elif case in {"transitive-libraries", "version-requirements"}:
        require(len(snapshot) == 66 and max(len(edges) for _, _, edges in snapshot.values()) == 2, case)
        if case == "version-requirements":
            libraries = [json.loads(raw) for raw, _, _ in list(snapshot.values())[1:]]
            versions = {library["name"]: library["version"] for library in libraries}
            requirements = {req["name"]: req["version"] for req in json.loads(data)["requires"]}
            require(len(requirements) == 65 and requirements == versions, case)
    require(b"".join(source.strip() + b"\n" for source in sources if source.strip()) == HELPER + MAIN,
            f"{case}: changed ordered program in fixture")


def write_input_image(out, snapshot, case):
    """Publish only the descriptor and content-addressed input part of a reference package."""
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        staged = Path(temp) / "image"
        inputs = staged / "inputs"
        inputs.mkdir(parents=True)

        def record(data):
            digest = sha256(data).hexdigest()
            (inputs / digest).write_bytes(data)
            return digest

        indexes = {path: i for i, path in enumerate(snapshot)}
        units = [{"manifest": record(data), "members": [record(source) for source in sources],
                  "libraries": [indexes[edge] for edge in edges]}
                 for data, sources, edges in snapshot.values()]
        descriptor = json_bytes({"units": units})
        if case == "package-descriptor":
            descriptor = pad(descriptor, 2 * MIB + 1)
        (staged / "package.json").write_bytes(descriptor)
        staged.rename(out)


def verify_input_image(image, snapshot, case):
    descriptor = (image / "package.json").read_bytes()
    if case == "package-descriptor":
        require(len(descriptor) == 2 * MIB + 1, case)
    units = json.loads(descriptor)["units"]
    require(len(units) == len(snapshot), f"{case}: unit count")
    by_name = {}
    for unit in units:
        raw = (image / "inputs" / unit["manifest"]).read_bytes()
        name = json.loads(raw).get("name")
        require(name not in by_name, f"{case}: repeated package unit")
        by_name[name] = unit

    def name_at(index):
        raw = (image / "inputs" / units[index]["manifest"]).read_bytes()
        return json.loads(raw).get("name")

    require(name_at(0) is None, f"{case}: root unit must be unit zero")
    for data, sources, edges in snapshot.values():
        unit = by_name[json.loads(data).get("name")]
        expected = [data, *sources]
        hashes = [unit["manifest"], *unit["members"]]
        require(len(hashes) == len(expected), f"{case}: member count")
        for digest, blob in zip(hashes, expected):
            require(digest == sha256(blob).hexdigest()
                    and (image / "inputs" / digest).read_bytes() == blob, f"{case}: recorded bytes")
        require([name_at(index) for index in unit["libraries"]]
                == [json.loads(snapshot[edge][0])["name"] for edge in edges], f"{case}: library edges")


def check_quota(project, out):
    limit = 6 * MIB
    expected = {"path": "libs/lib01.zorn", "reason": "quota", "kind": "input_bytes",
                "limit": limit, "observed": limit + 1, "index": 0}
    for existing in (False, True):
        if existing:
            out.mkdir()
            (out / "previous").write_bytes(b"keep")
        before = set(out.parent.iterdir())
        try:
            write_input_image(out, project_inputs(project, limit), "aggregate-source")
        except QuotaExceeded as error:
            require(error.details == expected, f"incorrect quota failure {error.details}")
        else:
            raise AssertionError("constrained input unexpectedly succeeded")
        require(set(out.parent.iterdir()) == before, "quota failure left an output or staging directory")
        if existing:
            require(list(out.iterdir()) == [out / "previous"] and (out / "previous").read_bytes() == b"keep",
                    "quota failure changed the existing output")


def run_cli(cli, cwd, *args):
    proc = subprocess.run([cli, "--json", *map(str, args)], cwd=cwd, capture_output=True, timeout=120)
    require(proc.returncode == 0, f"{args}: exit {proc.returncode}, {proc.stdout!r} {proc.stderr!r}")
    reply = json.loads(proc.stdout)
    require(reply["ok"] is True and reply["command"] == args[0], f"{args}: {reply}")
    return reply["result"]


def check_cli(cli, root, project, snapshot, seed, case):
    run_cli(cli, root, "check", project)
    packed = run_cli(cli, root, "pack", project)
    require(all(packed[key] == seed[key] for key in ("text", "ir_hash")), f"{case}: packed identity")
    package = root / "result.zornpkg"
    original = run_cli(cli, root, "package", project, "-o", package)
    require(original["ir_hash"] == seed["ir_hash"], f"{case}: package identity")
    descriptor = package / "package.json"
    if case == "package-descriptor":
        descriptor.write_bytes(pad(descriptor.read_bytes(), 2 * MIB + 1))
    project.parent.rename(root / "hidden-checkout")
    verify_input_image(package, snapshot, case)
    rebuilt = root / "rebuilt.zornbundle"
    result = run_cli(cli, root, "build", package, "-o", rebuilt)
    require(all(result[key] == original[key] for key in ("ir_hash", "bundle_hash")), f"{case}: rebuild hashes")
    for name in ("source.zorn", "ir.json", "generated.c"):
        require((rebuilt / name).read_bytes() == (package / name).read_bytes(), f"{case}: rebuilt {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", type=Path, help="also check a CLI implementing A94")
    args = parser.parse_args()
    cli = args.candidate.resolve(strict=True) if args.candidate else None
    with tempfile.TemporaryDirectory(prefix="zorn-large-input-") as temp:
        root = Path(temp)
        seed = None
        if cli:
            baseline = root / "baseline"
            baseline.mkdir()
            (baseline / "all.zorn").write_bytes(HELPER + MAIN)
            (baseline / "app.zornproj").write_bytes(json_bytes(
                {"format": "zorn.project/v1", "sources": ["all.zorn"]}))
            seed = run_cli(cli, baseline, "pack", "app.zornproj")
        for case in CASES:
            case_root = root / case
            case_root.mkdir()
            project = make_project(case_root / "checkout", case)
            snapshot = project_inputs(project)
            verify_scale(case, snapshot)
            image = case_root / "reference-inputs"
            write_input_image(image, snapshot, case)
            if case == "aggregate-source":
                check_quota(project, case_root / "quota-output")
            if cli:
                check_cli(cli, case_root, project, snapshot, seed, case)
            else:
                project.parent.rename(case_root / "hidden-checkout")
            verify_input_image(image, snapshot, case)
            print(f"PASS {case}" + (" (reference inputs and CLI)" if cli else " (reference inputs)"))
    print("PASS constrained actual-read vector: no new or changed output")


if __name__ == "__main__":
    main()
