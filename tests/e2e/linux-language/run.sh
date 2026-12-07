#!/bin/sh
# Linux language 1.0 workloads (DESIGN.md §10.6): runs every acceptance script in this directory
# (`hello.sh`, and those later tasks add) in name order. Each script is also runnable on its own
# from the repository root, e.g. `sh tests/e2e/linux-language/hello.sh`.
set -u
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
: >"$tmp/skips"
status=0
for script in "$here"/*.sh; do
    case $(basename "$script") in run.sh|release.sh) continue ;; esac
    sh "$script" >"$tmp/log" 2>&1
    rc=$?
    cat "$tmp/log"
    if [ "$rc" -eq 77 ]; then
        reason=$(grep '^skipped: ' "$tmp/log" | tail -n 1)
        [ -n "$reason" ] || reason=$(tail -n 1 "$tmp/log")
        [ -n "$reason" ] || reason='no reason reported'
        printf 'SKIP %s (%s)\n' "$(basename "$script")" "$reason" >>"$tmp/skips"
        [ "$status" -eq 0 ] && status=77
    elif [ "$rc" -ne 0 ]; then
        status=1
    fi
done
cat "$tmp/skips"
exit "$status"
