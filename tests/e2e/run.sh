#!/bin/sh
# Runs every sub-suite tests/e2e/*/run.sh in name order and fails if any sub-suite failed.
# A sub-suite that exits 77 is reported as skipped, including any named sub-script skips.
#
#   E2E_SUITES_DIR  directory holding the sub-suites (default: this directory)
#   ZORN       the zorn binary (default: compiler/target/debug/zorn)
#   ZORN_HOST  the host binary the CLI starts (make asan points it at the sanitizer build)
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
suites=${E2E_SUITES_DIR:-$here}
: "${ZORN:=$root/compiler/target/debug/zorn}"
case $ZORN in /*) ;; *) ZORN=$(pwd)/$ZORN ;; esac
if [ -n "${ZORN_HOST:-}" ]; then
    case $ZORN_HOST in /*) ;; *) ZORN_HOST=$(pwd)/$ZORN_HOST ;; esac
    export ZORN_HOST
fi
export ZORN E2E_LIB="$here/lib"
if [ ! -x "$ZORN" ]; then
    echo "e2e: $ZORN is not built (run make build-compiler)" >&2
    exit 1
fi

passed=0 failed=0 skipped=0
for script in "$suites"/*/run.sh; do
    [ -f "$script" ] || continue
    dir=$(dirname "$script")
    name=$(basename "$dir")
    [ "$name" = lib ] && continue
    log=$(mktemp)
    (cd "$dir" && sh ./run.sh) >"$log" 2>&1
    status=$?
    if [ "$status" -eq 0 ]; then
        grep -i '^PASS proof ' "$log" || :
        echo "PASS $name"
        passed=$((passed + 1))
    elif [ "$status" -eq 77 ]; then
        details=$(awk -v suite="$name" '
            /^SKIP / { lines = lines "SKIP " suite "/" substr($0, 6) "\n"; next }
            { lines = "" }
            END { printf "%s", lines }
        ' "$log")
        if [ -n "$details" ]; then
            printf '%s\n' "$details"
        else
            echo "SKIP $name ($(tail -n 1 "$log"))"
        fi
        skipped=$((skipped + 1))
    else
        echo "FAIL $name (exit $status)"
        sed 's/^/    /' "$log"
        failed=$((failed + 1))
    fi
    rm -f "$log"
done
echo "e2e: $passed passed, $failed failed, $skipped skipped"
[ "$failed" -eq 0 ]
