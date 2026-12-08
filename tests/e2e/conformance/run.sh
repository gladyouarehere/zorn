#!/bin/sh
# With no arguments, run the corpus; optional fixture paths select individual cases.
set -u
here=$(cd "$(dirname "$0")" && pwd) || exit 1
corpus=$here/../../conformance
: "${E2E_LIB:=$here/../lib}"
. "$E2E_LIB/common.sh"
export ZORN

python3 -B -m unittest discover -s "$here" -p test_check.py || exit 1

run_case() (
    fixture=$1
    e2e_init
    set -- --paused --dt nominal --tick-ms 16
    if [ -f "$fixture" ]; then
        deadline=$(sed -n 's|^//! step-deadline-ms: ||p' "$fixture")
        if [ -n "$deadline" ]; then
            set -- "$@" --step-deadline-ms "$deadline"
        fi
        e2e_start "$fixture" "$@"
    else
        e2e_start "$fixture/base.zorn" "$@"
        e2e_template "$fixture/patch.zorn" "$E2E_TMP/patch.zorn" "$E2E_ID"
    fi
    python3 "$here/check.py" "$fixture" "$E2E_ID" || exit 1
    e2e_stop "$E2E_ID"
    e2e_assert_clean
)
if [ "$#" -eq 0 ]; then
    set -- "$corpus/run/"*.zorn "$corpus/patch/"*/
fi
failed=0
for fixture do
    case $fixture in
        *.zorn) name=run/$(basename "$fixture") ;;
        *)
            fixture=${fixture%/}
            name=patch/$(basename "$fixture") ;;
    esac
    run_case "$fixture"
    case $? in
        0) printf 'PASS %s\n' "$name" ;;
        77) exit 77 ;;
        *) printf 'FAIL %s\n' "$name" >&2; failed=1 ;;
    esac
done
exit "$failed"
