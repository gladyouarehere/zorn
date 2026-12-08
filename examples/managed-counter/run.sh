#!/bin/sh
# Two-principal managed-counter demo (DESIGN.md §8.5.1). Run as the unprivileged operator
# from the repository root after `make build-compiler`:
#
#     examples/managed-counter/run.sh
#
# It checks the prerequisites, then starts launcher.py in a fresh user + mount namespace in
# which the operator keeps its own UID and the agent gets the first subordinate UID of the
# operator (/etc/subuid). Nothing here is setuid; the only privileged helpers are the
# distribution's newuidmap/newgidmap, which write the namespace's ID map. See README.md.
#
# Environment (all optional):
#   ZORN_BIN_DIR   directory with zorn, zornd, zorn-build-job and
#                       zorn-build-worker (default: compiler/target/debug)
#   ZORN_HOST      production host binary (default: runtime/build/zorn-host)
#   MANAGED_COUNTER_QUOTA  size of the store filesystem (default: 64m)
set -eu

example=$(cd "$(dirname "$0")" && pwd -P)
repo=$(cd "$example/../.." && pwd -P)
bin_dir=${ZORN_BIN_DIR:-$repo/compiler/target/debug}
host=${ZORN_HOST:-$repo/runtime/build/zorn-host}
quota=${MANAGED_COUNTER_QUOTA:-64m}
launcher=$example/launcher.py
case ${1-} in
    --test-managed) launcher=$repo/tests/e2e/managed/qualify.py ;;
    --bench-managed) launcher=$repo/bench/managed_latency.py ;;
    '') ;;
    *) echo "usage: $0 [--test-managed|--bench-managed]" >&2; exit 2 ;;
esac

fail() {
    printf 'managed-counter: preflight failed: %s\n' "$1" >&2
    shift
    for hint in "$@"; do printf '  hint: %s\n' "$hint" >&2; done
    exit 2
}

# --- preflight: every missing privilege or tool stops here with a reason ----------------
[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] ||
    fail "the managed release is qualified only on x86-64 Linux/glibc (found $(uname -sm))"
uid=$(id -u) gid=$(id -g) user=$(id -un)
[ "$uid" -ne 0 ] ||
    fail "run as the unprivileged operator account, not root" \
        "the demo needs no root: the agent identity comes from your subordinate UID range"
for tool in /usr/bin/python3 /usr/bin/unshare /usr/bin/setpriv /usr/bin/mount /usr/bin/umount /usr/bin/bwrap /usr/bin/cc; do
    [ -x "$tool" ] || fail "$tool is missing" \
        "install util-linux (unshare, setpriv, mount), bubblewrap, python3 and a C compiler (cc)"
done
for tool in newuidmap newgidmap; do
    command -v "$tool" > /dev/null 2>&1 || fail "$tool is missing" \
        "install the shadow utilities that provide newuidmap/newgidmap (Debian/Ubuntu: uidmap; Arch/Fedora: shadow/shadow-utils)"
done
python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 9))' ||
    fail "python3 3.9 or newer is required"

# The first subordinate UID/GID of this account becomes the agent.
subid() { # FILE -> START of the first range for this user (by name or numeric UID)
    [ -r "$1" ] || return 0
    awk -F: -v u="$user" -v n="$uid" '($1 == u || $1 == n) && $3 > 0 { print $2; exit }' "$1" 2> /dev/null
}
agent_uid=$(subid /etc/subuid)
agent_gid=$(subid /etc/subgid)
[ -n "$agent_uid" ] && [ -n "$agent_gid" ] ||
    fail "no subordinate UID/GID range for $user in /etc/subuid and /etc/subgid" \
        "an administrator adds one once: usermod --add-subuids 100000-165535 --add-subgids 100000-165535 $user" \
        "the agent runs as the first subordinate ID; it owns no files outside this demo"
[ "$agent_uid" -ne "$uid" ] && [ "$agent_uid" -ne 0 ] ||
    fail "the subordinate UID range of $user overlaps the operator or root"
[ "$agent_gid" -ne "$gid" ] && [ "$agent_gid" -ne 0 ] ||
    fail "the subordinate GID range of $user overlaps the operator or root"

# The agent's UID can read whatever "other" may read; the operator's home must be closed.
home=${HOME:-}
[ -n "$home" ] && [ -d "$home" ] || fail "HOME does not name the operator's home directory"
case $(stat -c %a "$home") in
*0) ;;
*) fail "$home is accessible to other users (mode $(stat -c %a "$home")); the agent's UID could read your files" \
        "chmod o-rwx \"$home\"" ;;
esac

for name in zorn zornd zorn-build-job zorn-build-worker; do
    [ -x "$bin_dir/$name" ] || fail "$bin_dir/$name is not built" "run: make build-compiler"
done
[ -x "$host" ] || fail "$host is not built" "run: make build-compiler (it builds the runtime first)"

maps="--map-users=$uid:$uid:1 --map-users=$agent_uid:$agent_uid:1 --map-groups=$gid:$gid:1 --map-groups=$agent_gid:$agent_gid:1"
# shellcheck disable=SC2086 # $maps is a list of flags
if ! err=$(unshare --user --mount --keep-caps $maps /usr/bin/true 2>&1); then
    if grep -Eq '^NoNewPrivs:[[:space:]]*1$' /proc/self/status; then
        fail "cannot map the subordinate UID/GID: this launcher has NoNewPrivs: 1 ($err)" \
            "run the gate from the normal unprivileged operator session; do not relax the agent's restrictions"
    fi
    fail "cannot create a user namespace with the agent's subordinate UID: $err" \
        "util-linux 2.39 or newer is required for colon-separated UID/GID maps" \
        "unprivileged user namespaces must be enabled (sysctl kernel.unprivileged_userns_clone=1; user.max_user_namespaces > 0)" \
        "on Ubuntu 23.10+, AppArmor may restrict them: kernel.apparmor_restrict_unprivileged_userns" \
        "newuidmap/newgidmap must be setuid root or carry cap_setuid/cap_setgid"
fi

# --- run ------------------------------------------------------------------------------
# A short path keeps operator.sock below UNIX_PATH_MAX (108 bytes).
work=$(mktemp -d /tmp/zorn-managed.XXXXXX)
printf 'managed-counter: temporary workspace: %s\n' "$work" >&2
cleanup() {
    # Files of the agent's UID can only be removed from inside such a namespace.
    # shellcheck disable=SC2086
    [ ! -e "$work" ] || unshare --user --mount --keep-caps $maps rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# shellcheck disable=SC2086
unshare --user --mount --keep-caps $maps -- \
    /usr/bin/python3 -I "$launcher" \
        --example "$example" --work "$work" --bin-dir "$bin_dir" --host "$host" \
        --operator "$uid:$gid" --agent "$agent_uid:$agent_gid" \
        --operator-home "$home" --quota "$quota"
