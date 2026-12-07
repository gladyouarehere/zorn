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
#                       evidence, the platform data and the agent skill (skill/agentlang/SKILL.md);
#                       the host implements the installed platform
#   hello               the one-line program runs from a fresh directory outside the checkout with
#                       only PREFIX/bin and the system directories on PATH and no agentlang
#                       variables; with bubblewrap the checkout is hidden while it runs
#   json_envelope       the same run with --json: exactly one envelope on stdout
#   installed_host      a detached cell started by the installed CLI runs PREFIX/bin/agentlang-host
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
./bin/agentlang
./bin/agentlang-host
./bin/agentlang-host.profile
./share
./share/agentlang
./share/agentlang/agentlang-host.evidence.json
./share/agentlang/install-manifest
./share/agentlang/platform
./share/agentlang/platform/base.alplatform.json
./share/agentlang/skill
./share/agentlang/skill/agentlang
./share/agentlang/skill/agentlang/SKILL.md'

# check_layout DIR: DIR holds exactly the installed layout, with the expected modes and contents.
check_layout() {
    found=$(cd "$1" && find . -mindepth 1 | LC_ALL=C sort)
    [ "$found" = "$layout" ] || e2e_fail "installed layout in $1 is: $found"
    for f in bin/agentlang bin/agentlang-host; do
        [ "$(stat -c %a "$1/$f")" = 755 ] || e2e_fail "$f has mode $(stat -c %a "$1/$f")"
    done
    for f in bin/agentlang-host.profile share/agentlang/agentlang-host.evidence.json \
        share/agentlang/platform/base.alplatform.json share/agentlang/skill/agentlang/SKILL.md \
        share/agentlang/install-manifest; do
        [ "$(stat -c %a "$1/$f")" = 644 ] || e2e_fail "$f has mode $(stat -c %a "$1/$f")"
    done
    cmp -s "$1/bin/agentlang" "$root/compiler/target/release/agentlang" || e2e_fail "bin/agentlang differs from the release build"
    cmp -s "$1/bin/agentlang-host" "$root/runtime/build/agentlang-host" || e2e_fail "bin/agentlang-host differs from the build"
    cmp -s "$1/bin/agentlang-host.profile" "$root/runtime/build/agentlang-host.profile" || e2e_fail "the profile differs"
    cmp -s "$1/share/agentlang/platform/base.alplatform.json" "$root/runtime/platform/base.alplatform.json" \
        || e2e_fail "the platform data differs"
    cmp -s "$1/share/agentlang/skill/agentlang/SKILL.md" "$root/skill/agentlang/SKILL.md" || e2e_fail "the skill differs"
}

# A prefix and a working directory outside the checkout, and an environment without any agentlang
# variable or build-tree path.
case $E2E_TMP/ in "$root"/*) e2e_skip "the temporary directory is inside the checkout" ;; esac
prefix=$E2E_TMP/prefix
work=$E2E_TMP/work
home=$E2E_TMP/home
unset SKILLS_DIR
mkdir "$work" "$home" "$E2E_TMP/tmp"
printf 'println("Hello, world!");\n' >"$work/hello.al"
cp "$root/examples/counter/counter.al" "$work/counter.al"

# in_prefix COMMAND...: runs COMMAND in $work with only the installed toolchain reachable.
in_prefix() {
    (cd "$work" && env -i HOME="$home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C AGENTLANG_RUNTIME_DIR="$AGENTLANG_RUNTIME_DIR" \
        PATH="$prefix/bin:/usr/bin:/bin" "$@")
}

# ---- install -----------------------------------------------------------------------------------
mk install PREFIX="$prefix"
[ "$MK_RC" -eq 0 ] || e2e_fail "make install exited $MK_RC: $(cat "$E2E_TMP/make.out")"
check_layout "$prefix"
"$prefix/bin/agentlang-host" --print-platform >"$E2E_TMP/platform.json" || e2e_fail "installed host --print-platform failed"
cmp -s "$E2E_TMP/platform.json" "$prefix/share/agentlang/platform/base.alplatform.json" \
    || e2e_fail "the installed host does not implement the installed platform data"
grep -q '^dir \.$' "$prefix/share/agentlang/install-manifest" || e2e_fail "the manifest does not record the new prefix"
result install files=6 prefix_outside_checkout=true

# ---- hello -------------------------------------------------------------------------------------
in_prefix agentlang run hello.al >"$E2E_TMP/hello.out" 2>"$E2E_TMP/hello.err"
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "installed agentlang run hello.al exited $rc: $(cat "$E2E_TMP/hello.err")"
exact "$E2E_TMP/hello.out" 'Hello, world!\n'
[ ! -s "$E2E_TMP/hello.err" ] || e2e_fail "unexpected stderr: $(cat "$E2E_TMP/hello.err")"
left=$(ls -A "$work")
[ "$left" = "$(printf 'counter.al\nhello.al')" ] || e2e_fail "the run left files in the program directory: $left"
# The same run with the whole checkout hidden behind an empty tmpfs.
hidden=false
if command -v bwrap >/dev/null && bwrap --ro-bind / / --dev /dev true 2>/dev/null; then
    (cd "$work" && bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" --chdir "$work" \
        env -i HOME="$home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C AGENTLANG_RUNTIME_DIR="$AGENTLANG_RUNTIME_DIR" \
        PATH="$prefix/bin:/usr/bin:/bin" sh -c '[ -z "$(ls -A "$1")" ] || exit 99; agentlang run hello.al' sh "$root" \
        >"$E2E_TMP/hello.out" 2>"$E2E_TMP/hello.err")
    rc=$?
    [ "$rc" -ne 99 ] || e2e_fail "the checkout is still visible inside the sandbox"
    [ "$rc" -eq 0 ] || e2e_fail "with the checkout hidden, agentlang run hello.al exited $rc: $(cat "$E2E_TMP/hello.err")"
    exact "$E2E_TMP/hello.out" 'Hello, world!\n'
    hidden=true
fi
e2e_assert_clean
result hello stdout='"Hello, world!\n"' exit=0 env='"PREFIX/bin only"' checkout_hidden="$hidden"

# ---- json_envelope -----------------------------------------------------------------------------
in_prefix agentlang --json run hello.al >"$E2E_TMP/json.out" 2>"$E2E_TMP/json.err"
rc=$?
[ "$rc" -eq 0 ] || e2e_fail "--json run exited $rc: $(cat "$E2E_TMP/json.out" "$E2E_TMP/json.err")"
[ "$(wc -l <"$E2E_TMP/json.out")" -eq 1 ] || e2e_fail "stdout is not one envelope: $(cat "$E2E_TMP/json.out")"
json_eval "$(cat "$E2E_TMP/json.out")" 'v["ok"] is True and v["result"]["run_once"] is True and v["result"]["exit_status"] == 0'
exact "$E2E_TMP/json.err" 'Hello, world!\n'
result json_envelope envelopes=1 ok=true

# ---- installed_host ----------------------------------------------------------------------------
# The exit trap's cleanup uses this CLI while a host from the prefix may be running.
saved_agentlang=$AGENTLANG
AGENTLANG=$prefix/bin/agentlang
out=$(in_prefix agentlang --json run counter.al --paused --detach) || e2e_fail "detached run failed: $out"
pid=$(json_field "$out" result.pid)
id=$(json_field "$out" result.id)
exe=$(readlink "/proc/$pid/exe") || e2e_fail "host $pid is not running"
[ "$exe" = "$prefix/bin/agentlang-host" ] || e2e_fail "the installed CLI started $exe"
out=$(in_prefix agentlang --json stop "$id") || e2e_fail "stop failed: $out"
assert_field "$out" result.stopped true
AGENTLANG=$saved_agentlang
e2e_assert_clean
result installed_host host='"PREFIX/bin/agentlang-host"' stopped=true

# ---- skill_operator ----------------------------------------------------------------------------
# The operator script uses only what the installed skill and CLI provide. It runs in a fresh HOME
# with a runtime directory of its own, and with the checkout hidden when bubblewrap works.
opdir=$E2E_TMP/operator
mkdir "$opdir" "$opdir/home" "$opdir/xdg"
cp "$root/examples/counter/counter.al" "$opdir/counter.al"
cat >"$opdir/operator.sh" <<'OPERATOR'
set -eu
fail() { echo "operator: $*" >&2; exit 1; }
if [ "$HIDDEN" = true ] && [ -n "$(ls -A "$CHECKOUT")" ]; then exit 99; fi
cd "$OPDIR"
al=$(command -v agentlang)
skill=$(dirname "$al")/../share/agentlang/skill/agentlang/SKILL.md
[ -f "$skill" ] || fail "no skill next to $al"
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
"$al" --json help >help.json
check "$(cat help.json)" '{"run", "list", "source", "apply", "verify", "patch", "exec", "state"} <= {c["name"] for c in v["result"]["commands"]}'
mkdir -m 700 "$AGENTLANG_RUNTIME_DIR"
work=$OPDIR/work
mkdir "$work"
sockets=
trap 'for s in $sockets; do "$al" stop "$s" --json >/dev/null 2>&1 || :; done' EXIT
sibling=$("$al" run counter.al --paused --detach --json)
sib=$(printf '%s\n' "$sibling" | field socket)
sockets="$sib"
started=$("$al" run counter.al --paused --detach --json)
mine=$(printf '%s\n' "$started" | field socket)
sockets="$sockets $mine"
id=$(printf '%s\n' "$started" | field id)
launch_hash=$(printf '%s\n' "$started" | field ir_hash)
[ "$(printf '%s\n' "$sibling" | field cell_name)" = counter ] && [ "$(printf '%s\n' "$started" | field cell_name)" = counter ] ||
    fail "the two launches do not share a cell name"

# A bare name selects neither process and changes nothing.
rc=0
"$al" exec counter 'state.count = 0;' --json >ambiguous.json || rc=$?
[ "$rc" -eq 3 ] || fail "the ambiguous exec exited $rc"
check "$(cat ambiguous.json)" 'v["error"]["code"] == "E_TARGET_AMBIGUOUS" and len(v["error"]["details"]["candidates"]) == 2'

block live-edit >live-edit.out 2>&1 || fail "live-edit block: $(cat live-edit.out)"
[ "$cell" = "$mine" ] || fail "the skill selected $cell, not the launched socket $mine"
# The source change shows in the next step: 41 + 2.
"$al" tick "$cell" 1 --json >/dev/null
check "$("$al" state "$cell" --path count --json)" 'v["result"]["value"] == 43'
edited=$("$al" inspect "$cell" --brief --json)
check "$edited" 'v["result"]["generation"] == 2'
[ "$(printf '%s\n' "$edited" | field ir_hash)" != "$launch_hash" ] || fail "the source change kept the program hash"
# A state edit changes a value, not the program.
"$al" exec "$cell" 'state.step_size = 5;' --json >/dev/null
after=$("$al" inspect "$cell" --brief --json)
[ "$(printf '%s\n' "$after" | field ir_hash)" = "$(printf '%s\n' "$edited" | field ir_hash)" ] || fail "a state edit changed the program hash"
check "$("$al" state "$cell" --path step_size --json)" 'v["result"]["value"] == 5'

# The launch reply's socket works from a shell without the runtime-directory variable; the id
# needs that directory.
check "$(env -u AGENTLANG_RUNTIME_DIR XDG_RUNTIME_DIR="$OPDIR/xdg" "$al" state "$mine" --path count --json)" 'v["result"]["value"] == 43'
rc=0
env -u AGENTLANG_RUNTIME_DIR XDG_RUNTIME_DIR="$OPDIR/xdg" "$al" state "$id" --path count --json >lost.json || rc=$?
[ "$rc" -eq 3 ] || fail "the id resolved without its runtime directory (exit $rc)"
check "$(cat lost.json)" 'v["error"]["code"] == "E_TARGET_NOT_FOUND"'

# The sibling kept its code, tick and state.
sib_now=$("$al" inspect "$sib" --brief --json)
check "$sib_now" 'v["result"]["generation"] == 1 and v["result"]["tick"] == 0 and v["result"]["status"] == "paused"'
[ "$(printf '%s\n' "$sib_now" | field ir_hash)" = "$(printf '%s\n' "$sibling" | field ir_hash)" ] || fail "the sibling's program changed"
check "$("$al" state "$sib" --json)" 'v["result"]["value"] == {"count": 41, "step_size": 1}'
for s in $sockets; do
    check "$("$al" stop "$s" --json)" 'v["result"]["stopped"] is True'
done
sockets=
echo operator-done
OPERATOR

# run_operator: runs operator.sh with only PREFIX/bin and the system directories on PATH.
run_operator() {
    set -- env -i HOME="$opdir/home" TMPDIR="$E2E_TMP/tmp" LC_ALL=C PATH="$prefix/bin:/usr/bin:/bin" \
        AGENTLANG_RUNTIME_DIR="$opdir/rt" OPDIR="$opdir" CHECKOUT="$root" HIDDEN="$hidden" sh "$opdir/operator.sh"
    if [ "$hidden" = true ]; then
        (cd "$opdir" && bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" \
            --chdir "$opdir" "$@")
    else
        (cd "$opdir" && "$@")
    fi
}
run_operator >"$opdir/out" 2>"$opdir/err"
rc=$?
[ ! -d "$opdir/rt" ] || python3 -IB "$E2E_LIB/runtime_cleanup.py" "$prefix/bin/agentlang" "$opdir/rt" >/dev/null 2>&1 || :
[ "$rc" -ne 99 ] || e2e_fail "the checkout is still visible inside the sandbox"
[ "$rc" -eq 0 ] || e2e_fail "the operator exited $rc: $(cat "$opdir/out" "$opdir/err")"
[ "$(tail -n 1 "$opdir/out")" = operator-done ] || e2e_fail "the operator did not finish: $(cat "$opdir/out")"
result skill_operator ambiguous_refused=true target='"launch socket"' source_change_visible=true sibling_unchanged=true checkout_hidden="$hidden"

# ---- skill_managed -----------------------------------------------------------------------------
python3 - "$prefix/share/agentlang/skill/agentlang/SKILL.md" <<'CHECK' || e2e_fail "the skill's managed section"
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
managed = text.split("## Managed mode", 1)[1].split("\n## ", 1)[0]
code = "\n".join(re.findall(r"```sh\n(.*?)```", managed, re.S))
calls = [line for line in code.splitlines() if "agentlang" in line]
assert calls, "no managed commands"
for line in calls:
    assert re.search(r"agentlang --json managed --fd \S+ (inspect|source|state|verify|submit|proposal)\b", line), line
for word in ("--socket", "AGENTLANG_RUNTIME_DIR", "--probation-ticks"):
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
manifest_dirs=$(sed -n 's/^dir //p' "$shared/share/agentlang/install-manifest" | tr '\n' ' ')
[ "$manifest_dirs" = "share/agentlang share/agentlang/platform share/agentlang/skill share/agentlang/skill/agentlang " ] || e2e_fail "the reinstall records created directories: $manifest_dirs"
[ "$(cat "$shared/bin/other-tool")" = "$(printf '#!/bin/sh\necho other')" ] || e2e_fail "install changed bin/other-tool"
mk uninstall PREFIX="$shared"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall exited $MK_RC: $(cat "$E2E_TMP/make.out")"
snapshot "$shared" >"$E2E_TMP/after"
cmp -s "$E2E_TMP/before" "$E2E_TMP/after" || e2e_fail "the prefix changed: $(diff "$E2E_TMP/before" "$E2E_TMP/after")"
result shared_prefix unchanged=true reinstall=true

# ---- changed_file_kept -------------------------------------------------------------------------
(cd "$root" && sh "$script" install "$shared") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "install: $(cat "$E2E_TMP/make.out")"
printf 'local note\n' >>"$shared/share/agentlang/agentlang-host.evidence.json"
(cd "$root" && sh "$script" uninstall "$shared") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err" \
    || e2e_fail "uninstall exited $?: $(cat "$E2E_TMP/un.err")"
grep -q "kept $shared/share/agentlang/agentlang-host.evidence.json" "$E2E_TMP/un.err" \
    || e2e_fail "no notice for the kept file: $(cat "$E2E_TMP/un.err")"
left=$(cd "$shared" && find share/agentlang bin -name '*agentlang*' | LC_ALL=C sort | tr '\n' ' ')
[ "$left" = "share/agentlang share/agentlang/agentlang-host.evidence.json " ] || e2e_fail "uninstall left: $left"
rm -r "$shared/share/agentlang"
snapshot "$shared" >"$E2E_TMP/after"
cmp -s "$E2E_TMP/before" "$E2E_TMP/after" || e2e_fail "the prefix changed: $(diff "$E2E_TMP/before" "$E2E_TMP/after")"
result changed_file_kept kept='"share/agentlang/agentlang-host.evidence.json"' notice=true

# ---- destdir -----------------------------------------------------------------------------------
stage=$E2E_TMP/stage
mk install PREFIX=/opt/agentlang DESTDIR="$stage"
[ "$MK_RC" -eq 0 ] || e2e_fail "make install DESTDIR exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ "$(cd "$stage" && find . -maxdepth 2 | LC_ALL=C sort | tr '\n' ' ')" = ". ./opt ./opt/agentlang " ] \
    || e2e_fail "DESTDIR holds: $(cd "$stage" && find . | LC_ALL=C sort)"
check_layout "$stage/opt/agentlang"
mk uninstall PREFIX=/opt/agentlang DESTDIR="$stage"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall DESTDIR exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ "$(cd "$stage" && find . | LC_ALL=C sort | tr '\n' ' ')" = ". ./opt " ] \
    || e2e_fail "uninstall left: $(cd "$stage" && find . | LC_ALL=C sort)"
result destdir staged='"DESTDIR/opt/agentlang"' removed=true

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
cp "$root/runtime/build/agentlang-host" "$root/runtime/build/agentlang-host.evidence.json" "$fake/"
(cd "$root" && AL_RUNTIME="$fake" sh "$script" install "$E2E_TMP/refused") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err"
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
[ -L "$skills/agentlang" ] && [ "$(readlink "$skills/agentlang")" = "$reg/share/agentlang/skill/agentlang" ] \
    || e2e_fail "no skill link: $(ls -la "$skills" 2>&1)"
cmp -s "$skills/agentlang/SKILL.md" "$root/skill/agentlang/SKILL.md" || e2e_fail "the registered skill differs"
# A reinstall without SKILLS_DIR keeps the registration on record.
(cd "$root" && sh "$script" install "$reg") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "reinstall: $(cat "$E2E_TMP/make.out")"
grep -qx "link skill $skills/agentlang" "$reg/share/agentlang/install-manifest" || e2e_fail "the reinstall dropped the link"
mk uninstall PREFIX="$reg"
[ "$MK_RC" -eq 0 ] || e2e_fail "make uninstall exited $MK_RC: $(cat "$E2E_TMP/make.out")"
[ ! -e "$reg" ] && [ -z "$(ls -A "$E2E_TMP/reg-home")" ] \
    || e2e_fail "uninstall left: $(find "$reg" "$E2E_TMP/reg-home" 2>&1)"

# A user's own skill named agentlang, next to another user skill, is never overwritten.
mkdir -p "$skills/agentlang" "$skills/mine"
printf 'my agentlang notes\n' >"$skills/agentlang/SKILL.md"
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
rm -r "$skills/agentlang"
(cd "$root" && SKILLS_DIR="$skills" sh "$script" install "$reg") >"$E2E_TMP/make.out" 2>&1 || e2e_fail "install: $(cat "$E2E_TMP/make.out")"
! grep -q '^linkdir' "$reg/share/agentlang/install-manifest" || e2e_fail "recorded an existing directory as created"
rm "$skills/agentlang"
ln -s "$skills/mine" "$skills/agentlang"
(cd "$root" && sh "$script" uninstall "$reg") >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err" || e2e_fail "uninstall exited $?: $(cat "$E2E_TMP/un.err")"
grep -q "kept $skills/agentlang" "$E2E_TMP/un.err" || e2e_fail "no notice for the replaced link: $(cat "$E2E_TMP/un.err")"
[ "$(readlink "$skills/agentlang")" = "$skills/mine" ] && [ "$(cat "$skills/mine/SKILL.md")" = mine ] && [ ! -e "$reg" ] \
    || e2e_fail "uninstall touched the user's skills: $(ls -la "$skills")"

# SKILLS_DIR registers on this machine, so a staged DESTDIR install refuses it before writing.
(cd "$root" && DESTDIR="$E2E_TMP/reg-stage" SKILLS_DIR="$skills" sh "$script" install /opt/agentlang) >"$E2E_TMP/un.out" 2>"$E2E_TMP/un.err"
rc=$?
[ "$rc" -eq 1 ] && [ ! -e "$E2E_TMP/reg-stage" ] || e2e_fail "DESTDIR with SKILLS_DIR exited $rc: $(cat "$E2E_TMP/un.err")"
result skill_register link='"SKILLS_DIR/agentlang"' user_skill_kept=true replaced_link_kept=true destdir_refused=true

echo "PASS install: 13 cases"
