"""Isolation preflight; runs inside the blind-authoring sandbox before the agent starts.

Usage (by blind_authoring.py only): python3 -IB sandbox_preflight.py SPEC_JSON

SPEC_JSON names paths that must be hidden, paths that must be visible, directories whose only
entries are known, and roots to scan for stray Zorn files. Prints one JSON object; "ok" is
false as soon as any check fails, and the harness then refuses to start the agent.
"""
import json
import os
import subprocess
import sys


def check_hidden(path):
    visible = os.path.lexists(path)
    return {"expect": "hidden", "path": path, "ok": not visible,
            "detail": "visible inside the sandbox" if visible else "absent"}


def check_visible(path, kind):
    ok = False
    if kind == "file":
        ok = os.path.isfile(path) and os.access(path, os.R_OK)
    elif kind == "exec":
        ok = os.path.isfile(path) and os.access(path, os.X_OK)
    elif kind == "dir":
        ok = os.path.isdir(path)
    elif kind == "socket":
        try:
            import stat
            ok = stat.S_ISSOCK(os.stat(path).st_mode)
        except OSError:
            ok = False
    return {"expect": "visible", "kind": kind, "path": path, "ok": ok,
            "detail": "present" if ok else "missing"}


def check_only(path, allowed):
    try:
        entries = sorted(os.listdir(path))
    except OSError as exc:
        return {"expect": "only", "path": path, "ok": False, "detail": str(exc)}
    extra = [e for e in entries if e not in allowed]
    return {"expect": "only", "path": path, "allowed": sorted(allowed), "ok": not extra,
            "detail": ("unexpected entries: %s" % extra) if extra else "only expected entries"}


def scan(roots, needle, depth):
    hits = []
    for root in roots:
        base = root.rstrip("/").count("/")
        for dirpath, dirnames, filenames in os.walk(root, onerror=lambda _e: None):
            if dirpath.count("/") - base >= depth:
                dirnames[:] = []
            for name in dirnames + filenames:
                if needle in name.lower():
                    hits.append(os.path.join(dirpath, name))
    return hits


def main():
    spec = json.loads(sys.argv[1])
    checks = [check_hidden(p) for p in spec.get("hidden", [])]
    checks += [check_visible(v["path"], v["kind"]) for v in spec.get("visible", [])]
    checks += [check_only(o["path"], set(o["allowed"])) for o in spec.get("only", [])]
    hits = scan(spec.get("scan_roots", []), spec.get("scan_needle", "zorn"), spec.get("scan_depth", 4))
    checks.append({"expect": "no-stray-files", "path": ",".join(spec.get("scan_roots", [])),
                   "ok": not hits, "detail": hits[:20] if hits else "none"})
    help_result = None
    if spec.get("zorn"):
        try:
            proc = subprocess.run([spec["zorn"], "--json", "help"], capture_output=True, timeout=60)
            envelope = json.loads(proc.stdout.decode() or "null")
            ok = proc.returncode == 0 and isinstance(envelope, dict) and envelope.get("ok") is True
            help_result = envelope if ok else None
            checks.append({"expect": "runs", "path": spec["zorn"] + " --json help", "ok": ok,
                           "detail": "exit %d" % proc.returncode})
        except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
            checks.append({"expect": "runs", "path": spec["zorn"] + " --json help", "ok": False,
                           "detail": str(exc)})
    json.dump({"ok": all(c["ok"] for c in checks), "checks": checks, "zorn_help": help_result},
              sys.stdout, sort_keys=True)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
