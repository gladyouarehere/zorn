#!/bin/sh
# Linux language 1.0 release qualification (DESIGN.md §10.6, A60). Run from the repository root
# of a clean checkout of the candidate:
#
#   sh tests/e2e/linux-language/release.sh
#
# Every gate runs on the checked-out revision; nothing is carried over from an earlier run. The
# application gates use the toolchain installed by the documented `make install` into a fresh
# prefix, so they exercise the candidate as a user receives it:
#
#   preflight          x86-64 Linux/glibc, an unprivileged account and every documented build,
#                      display and provider prerequisite; a missing one fails the release
#   clean_before       `git status --porcelain` is empty before the first gate
#   install            `make install PREFIX=<fresh prefix>` installs the CLI and the qualified host
#   first_program      `println("Hello, world!");` runs in a fresh directory outside the checkout
#                      with a fresh HOME and only PREFIX/bin and system directories on PATH (checkout
#                      hidden with bubblewrap where available); --json prints exactly one envelope
#   guide              tests/e2e/linux-language/guide.sh: the documented walkthrough (install,
#                      diagnostic, packaged word counter outside the checkout, HTTP server, playing
#                      the game and changing its rule with window, player and score intact)
#   package            package.sh with the installed CLI: packaged CLI rebuilt and run from its own
#                      clean recipient prefix with the source fixture deleted and the checkout hidden
#   game               game.sh with the installed toolchain: recorded input, rule change, migration
#   server             server.sh with the installed toolchain: handler change and state migration
#                      under traffic with an established client still connected
#   rejected_edit      rejected-edit.sh with the installed toolchain: an ill-typed edit leaves the
#                      prior service answering; the corrected edit applies in the same process
#   budgets            perf.sh: every application budget of bench/LINUX-APPLICATIONS.md is met;
#                      whether the machine matches the recorded reference machine is reported
#   make_test          `make test` with no failed and no skipped E2E suite
#   make_asan          `make asan` with no failed and no skipped E2E suite
#   evidence           tests/verification/check_evidence.py
#   clean_after        `git status --porcelain` is still empty
#
# Output: one JSON record on stdout (revision, tools, gates, failed criteria, decision); progress on
# stderr; per-gate logs and the record under AGENTLANG_RELEASE_OUT (default build/release-linux-1.0).
# Exit 0 only when every gate passed. A skip is a failed criterion here, not a pass.
#
# tests/e2e/linux-language/run.sh does not run this script: it runs make test itself.
set -u
if [ -n "${AGENTLANG_RELEASE_ACTIVE:-}" ]; then
    echo 'skipped: release qualification runs only as its own top-level command' >&2
    exit 77
fi
AGENTLANG_RELEASE_ACTIVE=1
export AGENTLANG_RELEASE_ACTIVE

root=$(cd "$(dirname "$0")/../../.." && pwd -P)
cd "$root" || exit 1
out=${AGENTLANG_RELEASE_OUT:-$root/build/release-linux-1.0}
mkdir -p -- "$out" || exit 1
exec 9<"$out" || exit 1
flock -n 9 || { echo "release: cannot lock output directory $out" >&2; exit 1; }
[ ! -L "$out/logs" ] || { echo "release: logs must be a directory in $out" >&2; exit 1; }
mkdir -p "$out/logs" || exit 1
# Start fresh evidence under the documented filenames. The destination may also hold
# unrelated files, earlier logs or results from other tools.
rm -f -- "$out/record.json" "$out/tools.json" "$out/perf.json" "$out/gates.jsonl" || exit 1
: >"$out/gates.jsonl" || exit 1
tmp=$(mktemp -d /tmp/al-release.XXXXXX) || exit 1
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT TERM
prefix=$tmp/prefix
unset AGENTLANG AGENTLANG_HOST AGENTLANG_RUNTIME_DIR AGENTLANG_WINDOW_SOCKET AGENTLANG_SOUND_SOCKET \
    AGENTLANG_FILES_ROOT E2E_LIB E2E_TMP

# gate NAME COMMAND...: runs COMMAND with its output in logs/NAME.log and records the outcome.
gate() {
    name=$1
    shift
    log=$out/logs/$name.log
    rm -f -- "$log" || exit 1
    printf 'release: %s ...\n' "$name" >&2
    started=$(date +%s)
    "$@" >"$log" 2>&1
    rc=$?
    seconds=$(($(date +%s) - started))
    case $rc in 0) status=pass ;; 77) status=skip ;; *) status=fail ;; esac
    printf 'release: %s %s (exit %s, %ss)\n' "$name" "$status" "$rc" "$seconds" >&2
    [ "$status" = pass ] || tail -n 15 "$log" | sed 's/^/    /' >&2
    python3 -IB - "$name" "$status" "$rc" "$seconds" "$log" >>"$out/gates.jsonl" <<'PY'
import json, sys
name, status, rc, seconds, log = sys.argv[1:]
with open(log, errors="replace") as f:
    lines = [line.rstrip("\n") for line in f]
summary = [line for line in lines if line.startswith(("PASS", "FAIL", "SKIP", "skipped:", "e2e:", "release:"))]
print(json.dumps({"gate": name, "status": status, "exit": int(rc), "seconds": int(seconds),
                  "summary": summary[-12:], "tail": lines[-5:]}, sort_keys=True))
PY
    return "$rc"
}

preflight() {
    ok=0
    need() { "$@" >/dev/null 2>&1 || { echo "missing prerequisite: $*"; ok=1; }; }
    [ "$(uname -s)" = Linux ] || { echo 'not Linux'; ok=1; }
    [ "$(uname -m)" = x86_64 ] || { echo 'not x86-64'; ok=1; }
    [ "$(id -u)" -ne 0 ] || { echo 'runs as root; an ordinary account is required'; ok=1; }
    ldd --version 2>&1 | head -n 1 | grep -q 'GNU libc' || { echo 'not glibc'; ok=1; }
    for tool in cargo rustc cc make python3 objdump pkg-config Xvfb sha256sum git timeout \
                dbus-run-session pipewire pipewire-pulse wireplumber pactl parec; do
        need command -v "$tool"
    done
    need pkg-config --exists sdl2 x11 xtst libpulse-simple
    command -v bwrap >/dev/null && bwrap --ro-bind / / --unshare-net true 2>/dev/null &&
        echo 'bubblewrap: checkout hidden during outside-checkout runs' ||
        echo 'bubblewrap: unavailable; outside-checkout runs use a fresh directory and PATH only'
    return "$ok"
}

clean_tree() {
    dirty=$(git -C "$root" status --porcelain --untracked-files=all)
    [ -z "$dirty" ] || { printf 'worktree not clean:\n%s\n' "$dirty"; return 1; }
    echo clean
}

install_candidate() {
    make -C "$root" install PREFIX="$prefix" || return 1
    for file in bin/agentlang bin/agentlang-host; do
        [ -x "$prefix/$file" ] || { echo "not installed: $file"; return 1; }
    done
    sha256sum "$prefix/bin/agentlang" "$prefix/bin/agentlang-host"
}

first_program() {
    [ -x "$prefix/bin/agentlang" ] || { echo 'install gate did not complete'; return 1; }
    dir=$tmp/fresh
    mkdir -p "$dir/home" "$dir/project" "$dir/rt" && chmod 700 "$dir/rt" || return 1
    printf 'println("Hello, world!");\n' >"$dir/project/hello.al"
    outside() {
        set -- env -i HOME="$dir/home" PATH="$prefix/bin:/usr/bin:/bin" TMPDIR="$dir" \
            AGENTLANG_RUNTIME_DIR="$dir/rt" agentlang "$@"
        if command -v bwrap >/dev/null && bwrap --ro-bind / / --unshare-net true 2>/dev/null; then
            bwrap --ro-bind / / --dev /dev --proc /proc --unshare-net --tmpfs "$root" \
                --bind "$dir" "$dir" --chdir "$dir/project" "$@"
        else
            (cd "$dir/project" && "$@")
        fi
    }
    outside run hello.al >"$dir/text.out" 2>"$dir/text.err" || { cat "$dir/text.err"; return 1; }
    printf 'Hello, world!\n' | cmp - "$dir/text.out" || return 1
    outside --json run hello.al >"$dir/json.out" 2>"$dir/json.err" || { cat "$dir/json.out"; return 1; }
    printf 'Hello, world!\n' | cmp - "$dir/json.err" || return 1
    python3 -IB - "$dir/json.out" "$prefix/bin/agentlang-host" <<'PY' || return 1
import json, sys
text = open(sys.argv[1]).read()
assert text.count("\n") == 1 and text.endswith("\n"), text
reply = json.loads(text)
assert reply["ok"] and reply["result"]["exit_status"] == 0, reply
assert reply["result"]["host"] == sys.argv[2], reply
print("first_program: one line, exit 0, one JSON envelope, installed host")
PY
}

# installed SCRIPT: an E2E script run with the installed CLI and host.
installed() {
    [ -x "$prefix/bin/agentlang" ] || { echo 'install gate did not complete'; return 1; }
    AGENTLANG=$prefix/bin/agentlang AGENTLANG_HOST=$prefix/bin/agentlang-host \
        sh "$root/tests/e2e/linux-language/$1"
}

# installed_cli SCRIPT: with the installed CLI only. package.sh installs its own recipient prefix
# from the built runtime directory, which carries the host's qualification evidence.
installed_cli() {
    [ -x "$prefix/bin/agentlang" ] || { echo 'install gate did not complete'; return 1; }
    AGENTLANG=$prefix/bin/agentlang sh "$root/tests/e2e/linux-language/$1"
}

budgets() {
    sh "$root/tests/e2e/linux-language/perf.sh" >"$out/perf.json" || return $?
    python3 -IB - "$out/perf.json" "$root/bench/linux-application-reference.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    run = json.load(f)
with open(sys.argv[2]) as f:
    reference = json.load(f)
conditions = ("system", "cpu_model", "cpu", "original_affinity", "cc", "rustc", "python", "build")
same = [key for key in conditions if run["machine"].get(key) == reference["machine"].get(key)]
metrics = {k: v for k, v in run.items() if k not in ("budgets", "dataset", "machine", "observed", "within_budget")}
print(json.dumps({"metrics": metrics, "within_budget": run["within_budget"],
                  "reference_machine": len(same) == len(conditions),
                  "differs_from_reference": [k for k in conditions if k not in same]}, sort_keys=True))
assert run["budgets"] == reference["budgets"], "budgets differ from the published reference"
missed = [key for key, passed in run["within_budget"].items() if not passed]
assert not missed, f"missed budgets: {missed}"
print("budgets: all", len(run["within_budget"]), "within budget")
PY
}

# e2e_summary_clean GATE: the last E2E summary in GATE's log reports no failed and no skipped suite.
e2e_summary_clean() {
    line=$(grep '^e2e: ' "$out/logs/$1.log" | tail -n 1)
    echo "$line"
    case $line in *' 0 failed, 0 skipped') return 0 ;; *) return 1 ;; esac
}
make_gate() {
    make -C "$root" "$1" || return 1
}

tools() {
    python3 -IB - "$root" <<'PY'
import json, platform, shutil, subprocess, sys
root = sys.argv[1]
def first(*cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
        text = (out.stdout or out.stderr).strip().splitlines()
        return text[0] if text else None
    except (OSError, subprocess.TimeoutExpired):
        return None
cpu = None
try:
    for line in open("/proc/cpuinfo"):
        if line.startswith("model name"):
            cpu = line.split(":", 1)[1].strip()
            break
except OSError:
    pass
def pc(name):
    return first("pkg-config", "--modversion", name)
print(json.dumps({
    "kernel": platform.release(), "machine": platform.machine(), "cpu_model": cpu,
    "logical_cpus": __import__("os").cpu_count(),
    "glibc": first("ldd", "--version"), "cc": first("cc", "--version"),
    "gcc": first("gcc", "--version"), "clang": first("clang", "--version"),
    "rustc": first("rustc", "--version"), "cargo": first("cargo", "--version"),
    "python": platform.python_version(), "make": first("make", "--version"),
    "xvfb": shutil.which("Xvfb"), "bwrap": first("bwrap", "--version"),
    "sdl2": pc("sdl2"), "x11": pc("x11"), "xtst": pc("xtst"), "libpulse_simple": pc("libpulse-simple"),
}, sort_keys=True))
PY
}

# The whole sequence is one function, parsed before it starts: editing this file during a run
# cannot change the gates that are running.
main() {
    revision=$(git -C "$root" rev-parse HEAD)
    started_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    printf 'release: candidate %s\n' "$revision" >&2
    tools >"$out/tools.json"

    if gate preflight preflight; then
        gate clean_before clean_tree
        gate install install_candidate
        gate first_program first_program
        gate guide sh "$root/tests/e2e/linux-language/guide.sh"
        gate package installed_cli package.sh
        gate game installed game.sh
        gate server installed server.sh
        gate rejected_edit installed rejected-edit.sh
        gate budgets budgets
        gate make_test make_gate test
        gate make_test_summary e2e_summary_clean make_test
        gate make_asan make_gate asan
        gate make_asan_summary e2e_summary_clean make_asan
        gate evidence python3 -B "$root/tests/verification/check_evidence.py"
        gate clean_after clean_tree
    fi

    python3 -IB - "$out" "$revision" "$started_at" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" <<'PY'
import json, pathlib, sys
out, revision, started, finished = sys.argv[1:]
out = pathlib.Path(out)
gates = [json.loads(line) for line in (out / "gates.jsonl").read_text().splitlines()]
failed = [g["gate"] for g in gates if g["status"] != "pass"]
record = {
    "release": "linux-language-1.0",
    "revision": revision,
    "started": started,
    "finished": finished,
    "tools": json.loads((out / "tools.json").read_text()),
    "gates": gates,
    "failed": failed,
    "decision": "qualified" if not failed else "not qualified",
}
(out / "record.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
print(json.dumps(record, sort_keys=True))
sys.exit(1 if failed else 0)
PY
}

main "$@" 9<&-
exit $?
