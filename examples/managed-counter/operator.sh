#!/bin/sh
# The operator's side of the managed-counter demo: decisions over operator.sock.
#
# It runs under the operator's UID with no extra capabilities. The socket lives in the
# operator-owned 0700 runtime directory; the daemon also checks the peer UID.
#
# Usage: operator.sh STEP [PROPOSAL_ID]
#   ZORN the release client, OPERATOR_SOCKET the daemon's operator.sock.
set -eu
zorn=${ZORN:?ZORN names the zorn client}
sock=${OPERATOR_SOCKET:?OPERATOR_SOCKET names the daemon operator socket}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

get() {
    python3 -I -c '
import json, sys
v = json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."):
    v = v.get(k) if isinstance(v, dict) else None
print(v if isinstance(v, str) else json.dumps(v, sort_keys=True))
' "$1" "$2"
}

# op METHOD [PROPOSAL_ID]: one request; prints the envelope (the reviewed source in full).
op() {
    if [ -n "${2-}" ]; then printf '{"proposal_id":"%s"}' "$2"; else printf '{}'; fi > "$tmp/params"
    printf 'operator$ zorn --json operator --socket "$OPERATOR_SOCKET" %s < %s\n' "$1" "$(cat "$tmp/params")"
    rc=0
    "$zorn" --json operator --socket "$sock" "$1" < "$tmp/params" > "$tmp/out" || rc=$?
    python3 -I -c '
import json, sys
env = json.load(open(sys.argv[1]))
res = env.get("result") or {}
source = res.pop("source", None) if isinstance(res, dict) else None
print("  exit %s: %s" % (sys.argv[2], json.dumps(env, sort_keys=True)))
if source is not None:
    print("  --- submitted source (JSON-escaped lines, including line endings) ---")
    for line in source.splitlines(keepends=True): print("  | " + json.dumps(line))
' "$tmp/out" "$rc"
    return "$rc"
}

step=${1:?step}
case $step in
review)
    op review "$2"
    [ "$(get "$tmp/out" result.decision)" = pending ] || { echo "operator: not pending" >&2; exit 1; }
    echo "operator: requested capabilities $(get "$tmp/out" result.added_caps) for candidate $(get "$tmp/out" result.candidate_ir_hash)"
    ;;
deny)
    # A recorded denial renders as the agent will see it: exit 4, E_CAP_NOT_GRANTED.
    rc=0
    op deny "$2" || rc=$?
    [ "$rc" -eq 4 ] && [ "$(get "$tmp/out" error.code)" = E_CAP_NOT_GRANTED ] ||
        { echo "operator: deny was not recorded" >&2; exit 1; }
    echo "operator: denied; nothing was dispatched and the grants are unchanged"
    ;;
approve)
    op approve "$2"
    [ "$(get "$tmp/out" result.status)" = committed ] || { echo "operator: approval did not commit" >&2; exit 1; }
    echo "operator: committed generation $(get "$tmp/out" result.generation) as commit $(get "$tmp/out" result.commit_id)"
    ;;
checkpoint)
    op checkpoint
    ;;
resume)
    # Invariant-checked resume of a parked cell. A committed repair has usually resumed it
    # already (its probation step ran); then there is nothing to resume.
    rc=0
    op resume || rc=$?
    if [ "$rc" -ne 0 ]; then
        [ "$(get "$tmp/out" error.code)" = E_NOT_PARKED ] || exit "$rc"
        echo "operator: not parked: the committed repair already resumed the cell"
    fi
    ;;
*)
    echo "operator.sh: unknown step $step" >&2
    exit 2
    ;;
esac
