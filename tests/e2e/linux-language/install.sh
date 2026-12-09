#!/bin/sh
# Local installation of the Linux toolchain (DESIGN.md §10.6, "First program": install into a
# user-owned prefix). Run from the repository root:
#
#   sh tests/e2e/linux-language/install.sh
#
# Each case prints one machine-readable line `{"case": NAME, ...}` on stdout.
#
#   install             `make install PREFIX=...` into a fresh prefix outside the checkout installs
#                       exactly the CLI, the production host with its qualification record, the
#                       evidence, the platform data, the agent skill (skill/zorn/SKILL.md) and
#                       the standard library sources (stdlib/); the host implements the
#                       installed platform
#   hello               the one-line program runs from a fresh directory outside the checkout with
#                       only PREFIX/bin and the system directories on PATH and no zorn
#                       variables; with bubblewrap the checkout is hidden while it runs
#   json_envelope       the same run with --json: exactly one envelope on stdout
#   doc                 in an empty directory with only PREFIX/bin on PATH (and with bubblewrap
#                       the checkout hidden), `zorn doc`, its topic, types, functions and examples
#                       forms, `zorn help doc` and `zorn explain E_HOOK_SIG` answer; a miss exits
#                       2 with a recovery command; every `zorn doc` command of the installed skill
#                       works; a standard-library example copied with its documented command runs
#   installed_host      a detached cell started by the installed CLI runs PREFIX/bin/zorn-host
#   skill_operator      in a fresh HOME with a non-default runtime directory (and with bubblewrap
#                       the checkout hidden), an operator finds the skill next to the installed CLI
#                       and follows its live-edit block on one of two identically named counters:
#                       the bare name is refused (E_TARGET_AMBIGUOUS), the launch reply's socket
#                       selects the right one without the runtime-directory variable, the source
#                       change shows in the next step, a state edit keeps the program hash, and
#                       the sibling keeps its code, tick and state
#   skill_managed       the installed skill's managed section drives only `managed --fd`, never
#                       a socket, runtime directory or standalone command, keeps probation and
#                       covers stale-base reconciliation with a fresh nonce
#   uninstall           `make uninstall` leaves the prefix as it was before the install (gone)
#   shared_prefix       in a prefix with other software, install + uninstall touch nothing else;
#                       a reinstall over an install keeps the record of created directories
#   changed_file_kept   uninstall keeps an installed file that was changed afterwards, and says so
#   destdir             DESTDIR stages the same layout under DESTDIR/PREFIX and removes it again
#   uninstall_empty     uninstall where nothing is installed succeeds and changes nothing
#   unqualified         a host build without its qualification record is refused before any write
#   skill_register      SKILLS_DIR registers the skill as one link in a fresh HOME and uninstall
#                       removes the link and the directories it created; an existing user skill of
#                       that name is refused before any write; a replaced link is kept; DESTDIR
#                       with SKILLS_DIR is refused
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init

root=$(cd "$E2E_LIB/../../.." && pwd -P)
script=$root/packaging/linux/install.sh
command -v sha256sum >/dev/null || e2e_skip "sha256sum not available"

result() {
    name=$1
    shift
    python3 -c '
import json, sys
out = {"case": sys.argv[1]}
for kv in sys.argv[2:]:
    k, _, v = kv.partition("=")
    out[k] = json.loads(v)
print(json.dumps(out, sort_keys=True))
' "$name" "$@"
}

# exact FILE TEXT: FILE holds exactly the bytes of printf TEXT.
exact() {
    printf "$2" >"$E2E_TMP/expected"
    cmp -s "$1" "$E2E_TMP/expected" || e2e_fail "$1 is $(od -c "$1" | head -5), expected $(od -c "$E2E_TMP/expected" | head -5)"
}

json_eval() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)
' "$2" || e2e_fail "not ($2): $1"
}

# snapshot DIR: every entry below DIR with its type, mode and (for files) content hash.
snapshot() {
    (cd "$1" && find . -mindepth 1 | LC_ALL=C sort | while read -r p; do
        if [ -f "$p" ]; then
            echo "$p f $(stat -c %a "$p") $(sha256sum "$p" | cut -d' ' -f1)"
        else
            echo "$p $(stat -c %F "$p") $(stat -c %a "$p")"
        fi
    done)
}

# mk TARGET [PREFIX] [VAR=VALUE...]: `make TARGET PREFIX=...` in the checkout; output in a log.
mk() {
    target=$1
    shift
    make -s -C "$root" "$target" "$@" >"$E2E_TMP/make.out" 2>&1
    MK_RC=$?
}

layout='./bin
./bin/zorn
./bin/zorn-host
./bin/zorn-host.profile
./share
./share/zorn
./share/zorn/install-manifest
./share/zorn/platform
./share/zorn/platform/base.zornplatform.json
./share/zorn/skill
./share/zorn/skill/zorn
./share/zorn/skill/zorn/SKILL.md
./share/zorn/zorn-host.evidence.json'
# The standard library is installed file by file, as it is in the checkout.
layout=$({ printf '%s\n' "$layout" ./share/zorn/stdlib; (cd "$root/stdlib" && find . -mindepth 1 ! -name '.*') |
    sed 's|^\./|./share/zorn/stdlib/|'; } | LC_ALL=C sort)
stdlib_files=$(cd "$root/stdlib" && find . -type f ! -name '.*' | wc -l)
stdlib_dirs=$(cd "$root/stdlib" && find . -mindepth 1 -type d | LC_ALL=C sort | sed 's|^\./|share/zorn/stdlib/|' | tr '\n' ' ')

# check_layout DIR: DIR holds exactly the installed layout, with the expected modes and contents.
check_layout() {
    found=$(cd "$1" && find . -mindepth 1 | LC_ALL=C sort)
    [ "$found" = "$layout" ] || e2e_fail "installed layout in $1 is: $found"
    for f in bin/zorn bin/zorn-host; do
        [ "$(stat -c %a "$1/$f")" = 755 ] || e2e_fail "$f has mode $(stat -c %a "$1/$f")"
    done
    for f in bin/zorn-host.profile share/zorn/zorn-host.evidence.json \
        share/zorn/platform/base.zornplatform.json share/zorn/skill/zorn/SKILL.md \
        share/zorn/install-manifest; do
        [ "$(stat -c %a "$1/$f")" = 644 ] || e2e_fail "$f has mode $(stat -c %a "$1/$f")"
    done
    cmp -s "$1/bin/zorn" "$root/compiler/target/release/zorn" || e2e_fail "bin/zorn differs from the release build"
    cmp -s "$1/bin/zorn-host" "$root/runtime/build/zorn-host" || e2e_fail "bin/zorn-host differs from the build"
    cmp -s "$1/bin/zorn-host.profile" "$root/runtime/build/zorn-host.profile" || e2e_fail "the profile differs"
    cmp -s "$1/share/zorn/platform/base.zornplatform.json" "$root/runtime/platform/base.zornplatform.json" \
        || e2e_fail "the platform data differs"
    cmp -s "$1/share/zorn/skill/zorn/SKILL.md" "$root/skill/zorn/SKILL.md" || e2e_fail "the skill differs"
    diff -r "$1/share/zorn/stdlib" "$root/stdlib" >/dev/null || e2e_fail "the standard library differs from stdlib/"
    bad=$(find "$1/share/zorn/stdlib" -type f ! -perm 0644)
    [ -z "$bad" ] || e2e_fail "standard library files without mode 644: $bad"
}

# A prefix and a working directory outside the checkout, and an environment without any zorn
# variable or build-tree path.
case $E2E_TMP/ in "$root"/*) e2e_skip "the temporary directory is inside the checkout" ;; esac
prefix=$E2E_TMP/prefix
work=$E2E_TMP/work
home=$E2E_TMP/home
unset SKILLS_DIR
mkdir "$work" "$home" "$E2E_TMP/tmp"
printf 'println("Hello, world!");\n' >"$work/hello.zorn"
cp "$root/examples/counter/counter.zorn" "$work/counter.zorn"

# in_prefix COMMAND...: runs COMMAND in $work with only the installed toolchain reachable.
in_prefix() {
    (cd "$work" && env -i HOME="$home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C ZORN_RUNTIME_DIR="$ZORN_RUNTIME_DIR" \
        PATH="$prefix/bin:/usr/bin:/bin" "$@")
}

# ---- install -----------------------------------------------------------------------------------
mk install PREFIX="$prefix"
[ "$MK_RC" -eq 0 ] || e2e_fail "make install exited $MK_RC: $(cat "$E2E_TMP/make.out")"
check_layout "$prefix"
"$prefix/bin/zorn-host" --print-platform >"$E2E_TMP/platform.json" || e2e_fail "installed host --print-platform failed"
cmp -s "$E2E_TMP/platform.json" "$prefix/share/zorn/platform/base.zornplatform.json" \
    || e2e_fail "the installed host does not implement the installed platform data"
grep -q '^dir \.$' "$prefix/share/zorn/install-manifest" || e2e_fail "the manifest does not record the new prefix"
result install files=6 stdlib_files="$stdlib_files" prefix_outside_checkout=true

# ---- hello -------------------------------------------------------------------------------------
in_prefix zorn run hello.zorn >"$E2E_TMP/hello.out" 2>"$E2E_TMP/hello.err"
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "installed zorn run hello.zorn exited $rc: $(cat "$E2E_TMP/hello.err")"
exact "$E2E_TMP/hello.out" 'Hello, world!\n'
[ ! -s "$E2E_TMP/hello.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/hello.err")"
left=$(ls -A "$work")
[ "$left" = "$(printf 'counter.zorn\nhello.zorn')" ] || e2e_fail "the run left files in the program directory: $left"
# The same run with the whole checkout hidden behind an empty tmpfs.
hidden=false
if command -v bwrap >/dev/null && bwrap --ro-bind / / --dev /dev true 2>/dev/null; then
    (cd "$work" && bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" --chdir "$work" \
        env -i HOME="$home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C ZORN_RUNTIME_DIR="$ZORN_RUNTIME_DIR" \
        PATH="$prefix/bin:/usr/bin:/bin" sh -c '[ -z "$(ls -A "$1")" ] || exit 99; zorn run hello.zorn' sh "$root" \
        >"$E2E_TMP/hello.out" 2>"$E2E_TMP/hello.err")
    rc=$?
    [ "$rc" -ne 99 ] || e2e_fail "the checkout is still visible inside the sandbox"
    [ "$rc" -eq 0 ] || e2e_fail "with the checkout hidden, zorn run hello.zorn exited $rc: $(cat "$E2E_TMP/hello.err")"
    exact "$E2E_TMP/hello.out" 'Hello, world!\n'
    hidden=true
fi
e2e_assert_clean
result hello stdout='"Hello, world!\n"' exit=0 env='"PREFIX/bin only"' checkout_hidden="$hidden"

# ---- json_envelope -----------------------------------------------------------------------------
in_prefix zorn --json run hello.zorn >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err"
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "--json run exited $rc: $(cat "$E2E_TMP/json.out" "$E2E_TMP/json.err")"
[ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
json_eval "$(cat "$E2E_TMP/json.out")" 'v["ok"] is True and v["result"]["run_once"] is True and v["result"]["exit_status"] == 0'
exact "$E2E_TMP/json.err" 'Hello, world!\n'
result json_envelope envelopes=1 ok=true

# ---- doc ---------------------------------------------------------------------------------------
docdir=$E2E_TMP/doc
mkdir "$docdir" "$docdir/home" "$docdir/work"
cat >"$docdir/doc.sh" <<'DOC'
set -eu
fail() { echo "doc: $*" >&2; exit 1; }
if [ "$HIDDEN" = true ] && [ -n "$(ls -A "$CHECKOUT")" ]; then exit 99; fi
cd "$DOCDIR/work"
[ -z "$(ls -A .)" ] || fail "the working directory is not empty"
zorn=$(command -v zorn)
check() { # check JSON PYTHON-EXPRESSION-ON-v
    printf '%s' "$1" | python3 -c 'import json, sys; v = json.load(sys.stdin); sys.exit(0 if eval(sys.argv[1]) else 1)' "$2" ||
        fail "not ($2): $(printf '%s' "$1" | head -c 600)"
}
zorn doc >../guide.txt || fail "zorn doc exited $?"
bytes=$(wc -c <../guide.txt)
[ "$bytes" -gt 20000 ] || fail "the guide has only $bytes bytes"
check "$(zorn --json doc)" 'v["ok"] and v["result"]["kind"] == "guide" and v["result"]["size"]["bytes"] == '"$bytes"
for word in let variable loop borrow ffi callback pointer cell patch project native; do
    zorn doc "$word" >../topic.txt || fail "zorn doc $word exited $?"
    grep -q '^## `' ../topic.txt || fail "zorn doc $word shows no topic: $(head -n 3 ../topic.txt)"
done
check "$(zorn --json doc types)" 'v["result"]["kind"] == "types" and any(e["spelling"] == "i32" for g in v["result"]["groups"] for e in g["entries"])'
check "$(zorn --json doc functions seq_get)" 'v["result"]["entries"][0]["name"] == "seq_get"'
zorn doc examples for | grep -q 'for-range' || fail "zorn doc examples for shows no for-range example"
zorn help doc | grep -q 'zorn doc functions' || fail "zorn help doc"
zorn explain E_HOOK_SIG | grep -qx 'doc:     zorn doc cell' || fail "zorn explain E_HOOK_SIG has no doc line"
rc=0
zorn doc no-such-topic-anywhere >/dev/null 2>../miss.err || rc=$?
[ "$rc" -eq 2 ] || fail "a miss exited $rc"
grep -q 'zorn doc topics' ../miss.err || fail "a miss names no recovery command: $(cat ../miss.err)"
# Every `zorn doc` command the installed skill shows, in a code span or a code block, works.
skill=$(dirname "$zorn")/../share/zorn/skill/zorn/SKILL.md
awk '
    /^[[:space:]]*```/ { fenced = !fenced; next }
    fenced { sub(/[[:space:]]+#.*/, ""); print; next }
    { line = $0; while (match(line, /`[^`]*`/)) { print substr(line, RSTART + 1, RLENGTH - 2); line = substr(line, RSTART + RLENGTH) } }
' "$skill" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//' | grep -E '^zorn (--json )?doc( |$)' | LC_ALL=C sort -u >../skill-commands
n=0
while IFS= read -r c; do
    case $c in *'<'*) continue ;; esac
    sh -c "$c" >/dev/null 2>&1 </dev/null || fail "the skill's \`$c\` failed"
    n=$((n + 1))
done <../skill-commands
[ "$n" -ge 8 ] || fail "the installed skill shows only $n runnable zorn doc commands"
# A standard-library example, reproduced from its JSON entry: the files, then its commands, the
# first of which copies the library out of the installed prefix.
zorn --json doc examples map >../map.json
python3 - ../map.json <<'EXAMPLE' || fail "the textmap example did not reproduce"
import json, os, subprocess, sys
v = json.load(open(sys.argv[1]))
e = next(e for e in v["result"]["examples"] if e["stdlib"])
for f in e["files"]:
    os.makedirs(os.path.dirname(f["name"]) or ".", exist_ok=True)
    with open(f["name"], "w") as out:
        out.write(f["text"])
assert e["expect"]["type"] == "output", e["expect"]
for c in e["commands"]:
    r = subprocess.run(c["command"], shell=True, capture_output=True, text=True)
    if c["output"] is None:
        assert r.returncode == 0, (c["command"], r.returncode, r.stderr)
    else:
        assert (r.stdout, r.returncode) == (e["expect"]["stdout"], e["expect"]["status"]), (c["command"], r.stdout, r.returncode, r.stderr)
print(e["id"])
EXAMPLE
echo "skill_commands=$n"
echo doc-done
DOC
set -- env -i HOME="$docdir/home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C PATH="$prefix/bin:/usr/bin:/bin" \
    ZORN_RUNTIME_DIR="$ZORN_RUNTIME_DIR" DOCDIR="$docdir" CHECKOUT="$root" HIDDEN="$hidden" sh "$docdir/doc.sh"
if [ "$hidden" = true ]; then
    (cd "$docdir" && bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" \
        --chdir "$docdir" "$@") >"$docdir/out" 2>"$docdir/err"
else
    (cd "$docdir" && "$@") >"$docdir/out" 2>"$docdir/err"
fi
rc=$?
[ "$rc" -ne 99 ] || e2e_fail "the checkout is still visible inside the sandbox"
[ "$rc" -eq 0 ] || e2e_fail "the doc checks exited $rc: $(cat "$docdir/out" "$docdir/err")"
[ "$(tail -n 1 "$docdir/out")" = doc-done ] || e2e_fail "the doc checks did not finish: $(cat "$docdir/out")"
skill_commands=$(sed -n 's/^skill_commands=//p' "$docdir/out")
e2e_assert_clean
result doc guide_bytes="$(wc -c <"$docdir/guide.txt")" skill_commands="$skill_commands" stdlib_example=true checkout_hidden="$hidden"

# ---- installed_host ----------------------------------------------------------------------------
# The exit trap's cleanup uses this CLI while a host from the prefix may be running.
saved_zorn=$ZORN
ZORN=$prefix/bin/zorn
out=$(in_prefix zorn --json run counter.zorn --paused --detach) || e2e_fail "detached run failed: $out"
pid=$(json_field "$out" result.pid)
id=$(json_field "$out" result.id)
exe=$(readlink "/proc/$pid/exe") || e2e_fail "host $pid is not running"
[ "$exe" = "$prefix/bin/zorn-host" ] || e2e_fail "the installed CLI started $exe"
out=$(in_prefix zorn --json stop "$id") || e2e_fail "stop failed: $out"
assert_field "$out" result.stopped true
ZORN=$saved_zorn
e2e_assert_clean
result installed_host host='"PREFIX/bin/zorn-host"' stopped=true

# ---- skill_operator ----------------------------------------------------------------------------
# The operator script uses only what the installed skill and CLI provide. It runs in a fresh HOME
# with a runtime directory of its own, and with the checkout hidden when bubblewrap works.
opdir=$E2E_TMP/operator
mkdir "$opdir" "$opdir/home" "$opdir/xdg"
cp "$root/examples/counter/counter.zorn" "$opdir/counter.zorn"
cat >"$opdir/operator.sh" <<'OPERATOR'
set -eu
fail() { echo "operator: $*" >&2; exit 1; }
if [ "$HIDDEN" = true ] && [ -n "$(ls -A "$CHECKOUT")" ]; then exit 99; fi
cd "$OPDIR"
zorn=$(command -v zorn)
skill=$(dirname "$zorn")/../share/zorn/skill/zorn/SKILL.md
[ -f "$skill" ] || fail "no skill next to $zorn"
block() {
    awk -v marker="<!-- guide: $1 -->" '
        $0 == marker { found = 1; next }
        found && /^```sh$/ { inside = 1; next }
        inside && /^```$/ { done = 1; exit }
        inside { print }
        END { if (!done) exit 1 }
    ' "$skill" >"$OPDIR/block.sh" || fail "no $1 block in the installed skill"
    . "$OPDIR/block.sh"
}
field() {
    python3 -c 'import json, sys; print(json.load(sys.stdin)["result"][sys.argv[1]])' "$1"
}
check() { # check JSON PYTHON-EXPRESSION-ON-v
    printf '%s' "$1" | python3 -c 'import json, sys; v = json.load(sys.stdin); sys.exit(0 if eval(sys.argv[1]) else 1)' "$2" ||
        fail "not ($2): $1"
}
"$zorn" --json help >help.json
check "$(cat help.json)" '{"run", "list", "source", "apply", "verify", "patch", "exec", "state"} <= {c["name"] for c in v["result"]["commands"]}'
mkdir -m 700 "$ZORN_RUNTIME_DIR"
work=$OPDIR/work
mkdir "$work"
sockets=
trap 'for s in $sockets; do "$zorn" stop "$s" --json >/dev/null 2>&1 || :; done' EXIT
sibling=$("$zorn" run counter.zorn --paused --detach --json)
sib=$(printf '%s\n' "$sibling" | field socket)
sockets="$sib"
started=$("$zorn" run counter.zorn --paused --detach --json)
mine=$(printf '%s\n' "$started" | field socket)
sockets="$sockets $mine"
id=$(printf '%s\n' "$started" | field id)
launch_hash=$(printf '%s\n' "$started" | field ir_hash)
[ "$(printf '%s\n' "$sibling" | field cell_name)" = counter ] && [ "$(printf '%s\n' "$started" | field cell_name)" = counter ] ||
    fail "the two launches do not share a cell name"

# A bare name selects neither process and changes nothing.
rc=0
"$zorn" exec counter 'state.count = 0;' --json >ambiguous.json || rc=$?
[ "$rc" -eq 3 ] || fail "the ambiguous exec exited $rc"
check "$(cat ambiguous.json)" 'v["error"]["code"] == "E_TARGET_AMBIGUOUS" and len(v["error"]["details"]["candidates"]) == 2'

block live-edit >live-edit.out 2>&1 || fail "live-edit block: $(cat live-edit.out)"
[ "$cell" = "$mine" ] || fail "the skill selected $cell, not the launched socket $mine"
# The source change shows in the next step: 41 + 2.
"$zorn" tick "$cell" 1 --json >/dev/null
check "$("$zorn" state "$cell" --path count --json)" 'v["result"]["value"] == 43'
edited=$("$zorn" inspect "$cell" --brief --json)
check "$edited" 'v["result"]["generation"] == 2'
[ "$(printf '%s\n' "$edited" | field ir_hash)" != "$launch_hash" ] || fail "the source change kept the program hash"
# A state edit changes a value, not the program.
"$zorn" exec "$cell" 'state.step_size = 5;' --json >/dev/null
after=$("$zorn" inspect "$cell" --brief --json)
[ "$(printf '%s\n' "$after" | field ir_hash)" = "$(printf '%s\n' "$edited" | field ir_hash)" ] || fail "a state edit changed the program hash"
check "$("$zorn" state "$cell" --path step_size --json)" 'v["result"]["value"] == 5'

# The launch reply's socket works from a shell without the runtime-directory variable; the id
# needs that directory.
check "$(env -u ZORN_RUNTIME_DIR XDG_RUNTIME_DIR="$OPDIR/xdg" "$zorn" state "$mine" --path count --json)" 'v["result"]["value"] == 43'
rc=0
env -u ZORN_RUNTIME_DIR XDG_RUNTIME_DIR="$OPDIR/xdg" "$zorn" state "$id" --path count --json >lost.json || rc=$?
[ "$rc" -eq 3 ] || fail "the id resolved without its runtime directory (exit $rc)"
check "$(cat lost.json)" 'v["error"]["code"] == "E_TARGET_NOT_FOUND"'

# The sibling kept its code, tick and state.
sib_now=$("$zorn" inspect "$sib" --brief --json)
check "$sib_now" 'v["result"]["generation"] == 1 and v["result"]["tick"] == 0 and v["result"]["status"] == "paused"'
[ "$(printf '%s\n' "$sib_now" | field ir_hash)" = "$(printf '%s\n' "$sibling" | field ir_hash)" ] || fail "the sibling's program changed"
check "$("$zorn" state "$sib" --json)" 'v["result"]["value"] == {"count": 41, "step_size": 1}'
for s in $sockets; do
    check "$("$zorn" stop "$s" --json)" 'v["result"]["stopped"] is True'
done
sockets=
echo operator-done
OPERATOR

# run_operator: runs operator.sh with only PREFIX/bin and the system directories on PATH.
run_operator() {
    set -- env -i HOME="$opdir/home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C PATH="$prefix/bin:/usr/bin:/bin" \
        ZORN_RUNTIME_DIR="$opdir/rt" OPDIR="$opdir" CHECKOUT="$root" HIDDEN="$hidden" sh "$opdir/operator.sh"
    if [ "$hidden" = true ]; then
        (cd "$opdir" && bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" \
            --chdir "$opdir" "$@")
    else
        (cd "$opdir" && "$@")
    fi
}
run_operator >"$opdir/out" 2>"$opdir/err"
rc=$?
[ ! -d "$opdir/rt" ] || python3 -IB "$E2E_LIB/runtime_cleanup.py" "$prefix/bin/zorn" "$opdir/rt" >/dev/null 2>&1 || :
[ "$rc" -ne 99 ] || e2e_fail "the checkout is still visible inside the sandbox"
[ "$rc" -eq 0 ] || e2e_fail "the operator exited $rc: $(cat "$opdir/out" "$opdir/err")"
[ "$(tail -n 1 "$opdir/out")" = operator-done ] || e2e_fail "the operator did not finish: $(cat "$opdir/out")"
result skill_operator ambiguous_refused=true target='"launch socket"' source_change_visible=true sibling_unchanged=true checkout_hidden="$hidden"

# ---- skill_managed -----------------------------------------------------------------------------
python3 - "$prefix/share/zorn/skill/zorn/SKILL.md" <<'CHECK' || e2e_fail "the skill's managed section"
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
managed = text.split("## Managed mode", 1)[1].split("\n## ", 1)[0]
code = "\n".join(re.findall(r"```sh\n(.*?)```", managed, re.S))
calls = [line for line in code.splitlines() if "zorn" in line]
assert calls, "no managed commands"
for line in calls:
    assert re.search(r"zorn --json managed --fd \S+ (inspect|source|state|verify|submit|proposal)\b", line), line
for word in ("--socket", "ZORN_RUNTIME_DIR", "--probation-ticks"):
    assert word not in code, word
for needle in ("E_PATCH_STALE_BASE", "**fresh** nonce", "Probation is fixed", "credentials", "added_caps"):
    assert needle in managed, needle
CHECK
result skill_managed commands='"managed --fd only"' stale_base=true

# ---- uninstall ---------------------------------------------------------------------------------
mk uninstall PREFIX="$prefix"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ ! -e "$prefix" ] || e2e_fail "uninstall left: $(cd "$prefix" && find . | LC_ALL=C sort)"
result uninstall prefix_removed=true

# ---- shared_prefix -----------------------------------------------------------------------------
shared=$E2E_TMP/shared
mkdir -p "$shared/bin" "$shared/share/doc/other" "$shared/lib"
printf '#!/bin/sh\necho other\n' >"$shared/bin/other-tool"
chmod 755 "$shared/bin/other-tool"
printf 'notes\n' >"$shared/share/doc/other/README"
snapshot "$shared" >"$E2E_TMP/before"
(cd "$root" && sh "$script" install "$shared") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "install: $(cat "$E2E_TMP/make.out")"
(cd "$root" && sh "$script" install "$shared") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "reinstall: $(cat "$E2E_TMP/make.out")"
manifest_dirs=$(sed -n 's/^dir //p' "$shared/share/zorn/install-manifest" | tr '\n' ' ')
[ "$manifest_dirs" = "share/zorn share/zorn/platform share/zorn/skill share/zorn/skill/zorn share/zorn/stdlib $stdlib_dirs" ] || e2e_fail "the reinstall records created directories: $manifest_dirs"
[ "$(cat "$shared/bin/other-tool")" = "$(printf '#!/bin/sh\necho other')" ] || e2e_fail "install changed bin/other-tool"
mk uninstall PREFIX="$shared"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall exited $MK_RC: $(cat "$E2E_TMP/make.out")"
snapshot "$shared" >"$E2E_TMP/after"
cmp -s "$E2E_TMP/before" "$E2E_TMP/after" || e2e_fail "the prefix changed: $(diff "$E2E_TMP/before" "$E2E_TMP/after")"
result shared_prefix unchanged=true reinstall=true

# ---- changed_file_kept -------------------------------------------------------------------------
(cd "$root" && sh "$script" install "$shared") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "install: $(cat "$E2E_TMP/make.out")"
printf 'local note\n' >>"$shared/share/zorn/zorn-host.evidence.json"
(cd "$root" && sh "$script" uninstall "$shared") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err" \
    || e2e_fail "uninstall exited $?: $(cat "$E2E_TMP/un.err")"
grep -q "kept $shared/share/zorn/zorn-host.evidence.json" "$E2E_TMP/un.err" \
    || e2e_fail "no notice for the kept file: $(cat "$E2E_TMP/un.err")"
left=$(cd "$shared" && find share/zorn bin -name '*zorn*' | LC_ALL=C sort | tr '\n' ' ')
[ "$left" = "share/zorn share/zorn/zorn-host.evidence.json " ] || e2e_fail "uninstall left: $left"
rm -r "$shared/share/zorn"
snapshot "$shared" >"$E2E_TMP/after"
cmp -s "$E2E_TMP/before" "$E2E_TMP/after" || e2e_fail "the prefix changed: $(diff "$E2E_TMP/before" "$E2E_TMP/after")"
result changed_file_kept kept='"share/zorn/zorn-host.evidence.json"' notice=true

# ---- destdir -----------------------------------------------------------------------------------
stage=$E2E_TMP/stage
mk install PREFIX=/opt/zorn DESTDIR="$stage"
[ "$MK_RC" -eq 0 ] || e2e_fail "make install DESTDIR exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ "$(cd "$stage" && find . -maxdepth 2 | LC_ALL=C sort | tr '\n' ' ')" = ". ./opt ./opt/zorn " ] \
    || e2e_fail "DESTDIR holds: $(cd "$stage" && find . | LC_ALL=C sort)"
check_layout "$stage/opt/zorn"
mk uninstall PREFIX=/opt/zorn DESTDIR="$stage"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall DESTDIR exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ "$(cd "$stage" && find . | LC_ALL=C sort | tr '\n' ' ')" = ". ./opt " ] \
    || e2e_fail "uninstall left: $(cd "$stage" && find . | LC_ALL=C sort)"
result destdir staged='"DESTDIR/opt/zorn"' removed=true

# ---- uninstall_empty ---------------------------------------------------------------------------
mk uninstall PREFIX="$shared"
[ "$MK_RC" -eq 0 ] || e2e_fail "uninstall of nothing exited $MK_RC: $(cat "$E2E_TMP/make.out")"
grep -q 'nothing installed' "$E2E_TMP/make.out" || e2e_fail "no notice: $(cat "$E2E_TMP/make.out")"
snapshot "$shared" >"$E2E_TMP/after"
cmp -s "$E2E_TMP/before" "$E2E_TMP/after" || e2e_fail "the prefix changed: $(diff "$E2E_TMP/before" "$E2E_TMP/after")"
result uninstall_empty exit=0 unchanged=true

# ---- unqualified -------------------------------------------------------------------------------
fake=$E2E_TMP/fake-runtime
mkdir "$fake"
cp "$root/runtime/build/zorn-host" "$root/runtime/build/zorn-host.evidence.json" "$fake/"
(cd "$root" && ZORN_RUNTIME="$fake" sh "$script" install "$E2E_TMP/refused") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err"
rc=$?
[ "$rc" -eq 1 ] || e2e_fail "installing an unqualified host exited $rc"
grep -q 'is not qualified' "$E2E_TMP/un.err" || e2e_fail "no reason given: $(cat "$E2E_TMP/un.err")"
[ ! -e "$E2E_TMP/refused" ] || e2e_fail "a refused install wrote $(find "$E2E_TMP/refused")"
result unqualified exit=1 written=false

# ---- skill_register ----------------------------------------------------------------------------
reg=$E2E_TMP/reg
skills=$E2E_TMP/reg-home/.claude/skills
mkdir "$E2E_TMP/reg-home"
mk install PREFIX="$reg" SKILLS_DIR="$skills"
[ "$MK_RC" -eq 0 ] || e2e_fail "make install SKILLS_DIR exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ -L "$skills/zorn" ] && [ "$(readlink "$skills/zorn")" = "$reg/share/zorn/skill/zorn" ] \
    || e2e_fail "no skill link: $(ls -la "$skills" 2>&1)"
cmp -s "$skills/zorn/SKILL.md" "$root/skill/zorn/SKILL.md" || e2e_fail "the registered skill differs"
# A reinstall without SKILLS_DIR keeps the registration on record.
(cd "$root" && sh "$script" install "$reg") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "reinstall: $(cat "$E2E_TMP/make.out")"
grep -qx "link skill $skills/zorn" "$reg/share/zorn/install-manifest" || e2e_fail "the reinstall dropped the link"
mk uninstall PREFIX="$reg"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ ! -e "$reg" ] && [ -z "$(ls -A "$E2E_TMP/reg-home")" ] \
    || e2e_fail "uninstall left: $(find "$reg" "$E2E_TMP/reg-home" 2>&1)"

# A user's own skill named zorn, next to another user skill, is never overwritten.
mkdir -p "$skills/zorn" "$skills/mine"
printf 'my zorn notes\n' >"$skills/zorn/SKILL.md"
printf 'mine\n' >"$skills/mine/SKILL.md"
snapshot "$E2E_TMP/reg-home" >"$E2E_TMP/before-reg"
(cd "$root" && SKILLS_DIR="$skills" sh "$script" install "$reg") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err"
rc=$?
[ "$rc" -eq 1 ] || e2e_fail "registering over a user skill exited $rc"
grep -q 'already exists' "$E2E_TMP/un.err" || e2e_fail "no reason given: $(cat "$E2E_TMP/un.err")"
[ ! -e "$reg" ] || e2e_fail "a refused install wrote $(find "$reg")"
snapshot "$E2E_TMP/reg-home" >"$E2E_TMP/after-reg"
cmp -s "$E2E_TMP/before-reg" "$E2E_TMP/after-reg" || e2e_fail "the user skills changed: $(diff "$E2E_TMP/before-reg" "$E2E_TMP/after-reg")"

# A link the user replaced after the install is kept by uninstall, with a notice; the existing
# skills directory and the user's other skill stay.
rm -r "$skills/zorn"
(cd "$root" && SKILLS_DIR="$skills" sh "$script" install "$reg") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "install: $(cat "$E2E_TMP/make.out")"
! grep -q '^linkdir' "$reg/share/zorn/install-manifest" || e2e_fail "recorded an existing directory as created"
rm "$skills/zorn"
ln -s "$skills/mine" "$skills/zorn"
(cd "$root" && sh "$script" uninstall "$reg") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err" || e2e_fail "uninstall exited $?: $(cat "$E2E_TMP/un.err")"
grep -q "kept $skills/zorn" "$E2E_TMP/un.err" || e2e_fail "no notice for the replaced link: $(cat "$E2E_TMP/un.err")"
[ "$(readlink "$skills/zorn")" = "$skills/mine" ] && [ "$(cat "$skills/mine/SKILL.md")" = mine ] && [ ! -e "$reg" ] \
    || e2e_fail "uninstall touched the user's skills: $(ls -la "$skills")"

# SKILLS_DIR registers on this machine, so a staged DESTDIR install refuses it before writing.
(cd "$root" && DESTDIR="$E2E_TMP/reg-stage" SKILLS_DIR="$skills" sh "$script" install /opt/zorn) >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err"
rc=$?
[ "$rc" -eq 1 ] && [ ! -e "$E2E_TMP/reg-stage" ] || e2e_fail "DESTDIR with SKILLS_DIR exited $rc: $(cat "$E2E_TMP/un.err")"
result skill_register link='"SKILLS_DIR/zorn"' user_skill_kept=true replaced_link_kept=true destdir_refused=true

echo "PASS install: 13 cases"
