# Helpers for E2E sub-suites. Source it first in a sub-suite's run.sh:
#
#   . "$E2E_LIB/common.sh"
#   e2e_init
#   e2e_start counter.al --paused          # sets E2E_ID, E2E_PID, E2E_SOCKET
#   al tick "$E2E_ID" 3; assert_exit 0
#   assert_field "$AL_OUT" result.tick 3
#   e2e_template patch.al patch.out.al "$E2E_ID"
#   e2e_stop "$E2E_ID"
#
# Every test gets a private runtime directory (AGENTLANG_RUNTIME_DIR under a temporary
# directory); an exit trap stops, and if need be kills, every host started in it, and removes it.
# python3 is used to read JSON replies (a test-only dependency).

set -u
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" 2>/dev/null && pwd)}"
: "${AGENTLANG:=$(cd "$E2E_LIB/../../.." && pwd)/compiler/target/debug/agentlang}"

e2e_fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# Skip the sub-suite (run.sh reports it as skipped with this reason).
e2e_skip() {
    echo "skipped: $*" >&2
    exit 77
}

# Select separate provider binaries so a sanitizer run never reuses a release build.
# Sets E2E_PROVIDER; callers can keep the path when building more than one provider.
e2e_build_provider() {
    provider_kind=$1
    case $provider_kind in window|sound) ;; *) e2e_fail "unknown provider: $provider_kind" ;; esac
    provider_root=$(cd "$E2E_LIB/../../.." && pwd)
    provider_build=${E2E_PROVIDER_BUILD_DIR:-$provider_root/providers/$provider_kind/build}
    case ${AGENTLANG_E2E_SANITIZE:-0} in
        0) make -C "$provider_root/providers/$provider_kind" BUILD="$provider_build" || e2e_fail "build $provider_kind provider"
           E2E_PROVIDER=$provider_build/agentlang-$provider_kind ;;
        1) make -C "$provider_root/providers/$provider_kind" BUILD="$provider_build" asan || e2e_fail "build sanitized $provider_kind provider"
           E2E_PROVIDER=$provider_build/asan/agentlang-$provider_kind ;;
        *) e2e_fail 'AGENTLANG_E2E_SANITIZE must be 0 or 1' ;;
    esac
}

# A caller that supplies the host (release.sh with an installed prefix, make asan) supplies a
# complete toolchain. Otherwise build the checkout's debug toolchain: AGENTLANG defaults to the
# debug CLI above, which may be stale in a standalone run.
e2e_build_toolchain() {
    toolchain_root=$(cd "$E2E_LIB/../../.." && pwd)
    if [ ! -x "$AGENTLANG" ] || [ -z "${AGENTLANG_HOST:-}" ] || [ ! -x "$AGENTLANG_HOST" ]; then
        make -C "$toolchain_root" build-compiler || e2e_fail 'build compiler and runtime'
    fi
}

e2e_cleanup() {
    status=$?
    if [ -n "${AGENTLANG_RUNTIME_DIR:-}" ] && [ -d "$AGENTLANG_RUNTIME_DIR" ]; then
        if ! python3 -IB "$E2E_LIB/runtime_cleanup.py" "$AGENTLANG" "$AGENTLANG_RUNTIME_DIR"; then
            echo 'e2e: failed to clean up detached hosts' >&2
            [ "$status" -gt 0 ] && [ "$status" -ne 77 ] || status=1
        fi
    fi
    # Background providers write sanitizer reports to their logs. Their exit is often
    # caused by our cleanup signal, so a report must independently fail the suite.
    if [ "${AGENTLANG_E2E_SANITIZE:-0}" = 1 ] && [ -n "${E2E_TMP:-}" ]; then
        for sanitizer_log in "$E2E_TMP"/*.log; do
            [ -f "$sanitizer_log" ] || continue
            if grep -Eq 'ERROR: (AddressSanitizer|LeakSanitizer)|AddressSanitizer:DEADLYSIGNAL|runtime error:' "$sanitizer_log"; then
                echo "e2e: sanitizer report in $sanitizer_log" >&2
                cat "$sanitizer_log" >&2
                status=1
            fi
        done
    fi
    [ -n "${E2E_TMP:-}" ] && rm -rf "$E2E_TMP"
    exit "$status"
}

# Creates the private temporary and runtime directories and installs the exit trap.
e2e_init() {
    E2E_TMP=$(mktemp -d "${TMPDIR:-/tmp}/al-e2e.XXXXXX") || e2e_fail "mktemp"
    E2E_TMP=$(cd "$E2E_TMP" && pwd -P) || e2e_fail "resolve temporary directory"
    # Socket paths must stay below UNIX_PATH_MAX (108 bytes).
    if [ ${#E2E_TMP} -gt 50 ]; then
        rm -rf "$E2E_TMP"
        E2E_TMP=$(mktemp -d /tmp/al-e2e.XXXXXX) || e2e_fail "mktemp"
    fi
    AGENTLANG_RUNTIME_DIR=$E2E_TMP/rt
    export AGENTLANG_RUNTIME_DIR E2E_TMP
    trap e2e_cleanup EXIT
    trap 'exit 130' INT TERM
    mkdir -m 700 "$AGENTLANG_RUNTIME_DIR" || e2e_fail "mkdir runtime directory"
}

# al ARGS...: runs `agentlang --json ARGS`; stdout in AL_OUT, exit code in AL_RC, stderr in AL_ERR.
al() {
    AL_ERR_FILE=$E2E_TMP/al.stderr
    AL_OUT=$("$AGENTLANG" --json "$@" 2>"$AL_ERR_FILE")
    AL_RC=$?
    AL_ERR=$(cat "$AL_ERR_FILE")
    return 0
}

# json_field JSON PATH: prints the value at a dotted path (`result.tick`, `result.processes.0.id`);
# strings unquoted, everything else as JSON. Fails when the path does not exist.
json_field() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
for part in sys.argv[1].split("."):
    if isinstance(v, list):
        v = v[int(part)]
    elif isinstance(v, dict) and part in v:
        v = v[part]
    else:
        sys.exit("no field %s" % sys.argv[1])
print(v if isinstance(v, str) else json.dumps(v))
' "$2"
}

# assert_field JSON PATH EXPECTED
assert_field() {
    actual=$(json_field "$1" "$2") || e2e_fail "missing $2 in: $1"
    [ "$actual" = "$3" ] || e2e_fail "$2 is $actual, expected $3 (reply: $1)"
}

# assert_exit EXPECTED: the exit code of the last `al`.
assert_exit() {
    [ "$AL_RC" -eq "$1" ] || e2e_fail "exit code $AL_RC, expected $1: $AL_OUT $AL_ERR"
}

# e2e_start FILE [run flags...]: starts a detached host. Skips the sub-suite when the host's
# native-service profile is not admitted (E_TARGET_UNSUPPORTED, tk-53b022).
e2e_start() {
    al run "$@" --detach
    if [ "$AL_RC" -ne 0 ]; then
        code=$(json_field "$AL_OUT" error.code 2>/dev/null || true)
        reason=$(json_field "$AL_OUT" error.details.reason 2>/dev/null || true)
        if [ "$code" = E_TARGET_UNSUPPORTED ] && [ "$reason" = native_stack_unqualified ]; then
            e2e_skip "agentlang-host profile not admitted (E_TARGET_UNSUPPORTED, tk-53b022)"
        fi
        e2e_fail "run $*: $AL_OUT $AL_ERR"
    fi
    E2E_ID=$(json_field "$AL_OUT" result.id)
    E2E_PID=$(json_field "$AL_OUT" result.pid)
    E2E_SOCKET=$(json_field "$AL_OUT" result.socket)
}

# e2e_stop TARGET: stops a host and waits until it is gone.
e2e_stop() {
    al stop "$1"
    assert_exit 0
    assert_field "$AL_OUT" result.stopped true
}

# e2e_template IN OUT TARGET: substitutes #{{ir_hash}} and #{{type_hash:Name}} from `inspect`.
e2e_template() {
    al inspect "$3"
    assert_exit 0
    printf '%s' "$AL_OUT" | python3 -c '
import json, re, sys
r = json.load(sys.stdin)["result"]
hashes = {t["name"]: h for h, t in r["manifest"]["types"].items()}
text = open(sys.argv[1]).read().replace("{{ir_hash}}", r["ir_hash"])
text = re.sub(r"\{\{type_hash:([^{}]+)\}\}", lambda m: hashes[m.group(1)], text)
open(sys.argv[2], "w").write(text)
' "$1" "$2" || e2e_fail "cannot fill in $1"
}

# e2e_assert_clean: no socket or sidecar is left in the runtime directory.
e2e_assert_clean() {
    left=$(ls -A "$AGENTLANG_RUNTIME_DIR" | grep -E '\.(sock|json)$' || true)
    [ -z "$left" ] || e2e_fail "left in the runtime directory: $left"
}
