#!/bin/sh
# The agent's side of the managed-counter demo.
#
# It runs under the agent's own Unix UID. Its only authority is the connected stream on
# AGENT_FD that the operator's launcher delegated; every request goes through the release
# client. It cannot reach the operator socket, the store or the daemon.
#
# Usage: agent.sh STEP [ARGS]   (the launcher runs one step at a time; see README.md)
#   ZORN   the release client, KIT the read-only directory with the patch templates.
set -eu
zorn=${ZORN:?ZORN names the zorn client}
kit=${KIT:?KIT names the demo kit directory}
fd=${AGENT_FD:?AGENT_FD names the delegated stream}
cd "$HOME"

say() { printf '%s\n' "$*"; }

# get FILE PATH: one JSON value by dotted path (strings unquoted, the rest as JSON).
get() {
    python3 -I -c '
import json, sys
v = json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."):
    v = v[int(k)] if isinstance(v, list) else v.get(k) if isinstance(v, dict) else None
print(v if isinstance(v, str) else json.dumps(v, sort_keys=True))
' "$1" "$2"
}

# call METHOD OUT [PARAMS_FILE]: one request on the delegated stream; the CLI envelope goes to
# OUT and is echoed. Returns the client's exit code (0 ok/pending, 1 diagnostics, 3 transport
# or uncertain, 4 refused/denied/rolled back).
call() {
    method=$1 out=$2 rc=0
    if [ -n "${3-}" ]; then
        say "agent\$ zorn --json managed --fd $fd $method < $3"
        "$zorn" --json managed --fd "$fd" "$method" < "$3" > "$out" || rc=$?
    else
        say "agent\$ printf '{}' | zorn --json managed --fd $fd $method"
        printf '{}' | "$zorn" --json managed --fd "$fd" "$method" > "$out" || rc=$?
    fi
    python3 -I -c '
import json, sys
env = json.load(open(sys.argv[1]))
res = env.get("result")
if isinstance(res, dict) and isinstance(res.get("text"), str):
    res["text"] = res["text"][:120] + "...(%d bytes)" % len(res["text"].encode())
print("  exit %s: %s" % (sys.argv[2], json.dumps(env, sort_keys=True)))
' "$out" "$rc"
    return "$rc"
}

expect() { # expect FILE PATH VALUE
    got=$(get "$1" "$2")
    [ "$got" = "$3" ] || { say "agent: expected $2 = $3, got $got" >&2; exit 1; }
}

# params TEMPLATE OUT [nonce]: fill a patch template from ONE inspect reply, so the program
# hash, the commit and the old layout hash all describe the same published generation.
params() {
    call inspect head.json
    python3 -I - "$kit/$1" head.json "$2" "${3-}" <<'EOF'
import json, secrets, sys
template, head, out, nonce = sys.argv[1:5]
h = json.load(open(head))["result"]
text = open(template).read().replace("{{ir_hash}}", h["ir_hash"]) \
    .replace("{{type_hash:CounterState}}", h["state_type_hash"])
p = {"base_commit": h["commit_id"], "base_ir_hash": h["ir_hash"], "source": text}
if nonce:
    p["nonce"] = secrets.token_hex(16)  # a fresh nonce per intent, never per retry
json.dump(p, open(out, "w"))
EOF
}

# verify_only PARAMS OUT: the same request without the nonce.
verify_only() {
    python3 -I -c '
import json, sys
p = json.load(open(sys.argv[1])); p.pop("nonce", None); json.dump(p, open(sys.argv[2], "w"))
' "$1" "$1.verify"
    call verify "$2" "$1.verify"
}

step=${1:?step}
shift
case $step in
whoami)
    say "agent runs as uid $(id -u), gid $(id -g), groups $(id -G); fd $fd: $(readlink "/proc/self/fd/$fd" || echo none)"
    ;;
isolation)
    # The launcher passes the operator's paths so the agent can try them; knowing a path must
    # not grant anything. Each probe must fail.
    sock=$1 store=$2 daemon=$3
    for path in "$store" "$(dirname "$sock")"; do
        if ls "$path" > /dev/null 2>&1; then say "agent: could list $path" >&2; exit 1; fi
        say "agent: listing $path is refused"
    done
    rc=0
    printf '{}' | "$zorn" --json operator --socket "$sock" checkpoint > op.json || rc=$?
    [ "$rc" -eq 3 ] || { say "agent: operator socket answered (exit $rc)" >&2; exit 1; }
    say "agent: operator socket refused: $(get op.json error.message)"
    if ls "/proc/$daemon/fd" > /dev/null 2>&1; then say "agent: could read the daemon's descriptors" >&2; exit 1; fi
    say "agent: the daemon's descriptors are not readable"
    if kill -0 "$daemon" 2> /dev/null; then say "agent: could signal the daemon" >&2; exit 1; fi
    say "agent: signalling the daemon is refused"
    "$zorn" --json list > list.json
    expect list.json result.processes '[]'
    say "agent: standalone discovery finds no cell to control"
    ;;
observe)
    call inspect inspect.json
    expect inspect.json result.status ready
    call source source.json
    call state state.json
    ;;
migrate)
    params patch_migrate.zorn migrate.json nonce
    verify_only migrate.json verified.json
    expect verified.json result.added_caps '[]'
    call submit receipt.json migrate.json
    expect receipt.json result.status committed
    say "agent: committed generation $(get receipt.json result.generation) as commit $(get receipt.json result.commit_id)"
    call state state.json
    expect state.json result.value.multiplier 2
    ;;
request)
    # request TEMPLATE: a proposal that needs a new capability stays pending; pending is not
    # installation. The agent hands the proposal ID to the operator out of band.
    params "$1" "request-$1.json" nonce
    call submit receipt.json "request-$1.json"
    expect receipt.json result.status pending
    say "proposal_id=$(get receipt.json result.proposal_id)"
    ;;
receipt)
    printf '{"proposal_id":"%s"}' "$1" > query.json
    call proposal receipt.json query.json
    expect receipt.json result.status "$2"
    ;;
scope)
    # The approval granted exactly one capability for one proposal: clock is still not granted.
    call inspect inspect.json
    expect inspect.json result.granted '["log"]'
    params patch_clock.zorn clock-again.json
    verify_only clock-again.json verified.json
    expect verified.json result.added_caps '["clock"]'
    ;;
count)
    call state state.json
    say "agent: count is $(get state.json result.value.count) and still ticking"
    ;;
restarted)
    # Read the restored tick; later uncheckpointed ticks need not survive.
    call inspect inspect.json
    expect inspect.json result.status ready
    call state state.json
    say "agent: restored tick $(get inspect.json result.restored_tick) (skipped exec: $(get inspect.json result.skipped_exec)); current count $(get state.json result.value.count)"
    ;;
uncertain)
    # Submit and keep the exact params: if the reply is lost, the ID in error.details is the
    # receipt to query, and the identical params (same nonce) are the only safe resend.
    params patch_speed.zorn speed.json nonce
    rc=0
    call submit uncertain.json speed.json || rc=$?
    case $rc in
    3)  expect uncertain.json error.code E_TRANSPORT
        get uncertain.json error.details.proposal_id > lost-id
        say "agent: outcome unknown; receipt ID $(cat lost-id) saved" ;;
    0)  expect uncertain.json result.status committed
        get uncertain.json result.proposal_id > lost-id
        say "agent: the commit reply arrived before the daemon stopped" ;;
    *)  exit "$rc" ;;
    esac
    grep -Eq '^[0-9a-f]{64}$' lost-id || { say "agent: no valid proposal ID" >&2; exit 1; }
    ;;
reconcile)
    # On a fresh channel: look up the saved ID before doing anything else.
    id=$(cat lost-id)
    printf '{"proposal_id":"%s"}' "$id" > query.json
    rc=0
    call proposal found.json query.json || rc=$?
    if [ "$rc" -eq 4 ] && [ "$(get found.json error.details.reason)" = unknown_proposal ]; then
        say "agent: the supervisor never recorded it; resend the IDENTICAL params (same nonce)"
        call submit found.json speed.json
    elif [ "$rc" -ne 0 ]; then
        exit "$rc"
    fi
    if [ "$(get found.json result.status)" = not_committed ]; then
        expect found.json result.proposal_id "$id"
        say "agent: receipt $id proves no commit; the recorded intent will not be sent again"
        exit 0
    fi
    expect found.json result.status committed
    expect found.json result.proposal_id "$id"
    call proposal again.json query.json
    expect again.json result.commit_id "$(get found.json result.commit_id)"
    say "agent: receipt $id is committed at generation $(get again.json result.generation)"
    call state state.json
    ;;
fault)
    # Deliberately park the cell (demo only), then read the fault.
    params patch_overflow.zorn overflow.json nonce
    call submit receipt.json overflow.json
    expect receipt.json result.status committed
    i=0
    while :; do
        call inspect inspect.json > /dev/null
        [ "$(get inspect.json result.host_status)" = parked ] && break
        i=$((i + 1))
        [ "$i" -lt 100 ] || { say "agent: the cell did not park" >&2; exit 1; }
        sleep 0.1
    done
    call inspect inspect.json
    say "agent: parked by $(get inspect.json result.last_fault.trap) in $(get inspect.json result.last_fault.function) at line $(get inspect.json result.last_fault.line)"
    call state state.json
    ;;
repair)
    # A source repair: a patch whose migrate rewrites the bad state (a code fix works the
    # same way). It passes probation like any patch; only the operator can resume a cell
    # that is still parked afterwards.
    params patch_repair.zorn repair.json nonce
    call submit receipt.json repair.json
    expect receipt.json result.status committed
    call inspect inspect.json
    call state state.json
    say "agent: host status after the repair: $(get inspect.json result.host_status); ask the operator to resume if it is still parked"
    ;;
*)
    say "agent.sh: unknown step $step" >&2
    exit 2
    ;;
esac
