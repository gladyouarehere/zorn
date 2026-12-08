#!/bin/sh
# Independent double-precision references and GCC/Clang binary32 agreement.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_toolchain
command -v gcc >/dev/null 2>&1 || e2e_fail 'gcc is required'
command -v clang >/dev/null 2>&1 || e2e_fail 'clang is required'
python3 "$root/tests/e2e/linux-language/math3d/generate.py" --check || e2e_fail 'reference vectors are stale'
project=$root/tests/e2e/linux-language/math3d/test.zornproj

CC=gcc zr run "$project"
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
gcc_info=$(json_field "$ZORN_OUT" result.cc) || e2e_fail 'missing gcc version'
case "$gcc_info" in *gcc*|*GCC*) ;; *) e2e_fail "expected gcc, got $gcc_info" ;; esac
gcc_checksum=$ZORN_ERR
case "$gcc_checksum" in
    checksum=[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
    *) e2e_fail "invalid gcc checksum: $gcc_checksum" ;;
esac

CC=clang zr run "$project"
assert_exit 0
assert_field "$ZORN_OUT" result.exit_status 0
clang_info=$(json_field "$ZORN_OUT" result.cc) || e2e_fail 'missing clang version'
case "$clang_info" in *clang*|*Clang*) ;; *) e2e_fail "expected clang, got $clang_info" ;; esac
[ "$ZORN_ERR" = "$gcc_checksum" ] || e2e_fail "compiler checksum mismatch: $gcc_checksum vs $ZORN_ERR"
e2e_assert_clean
printf 'PASS math3d: %s (%s; %s)\n' "$gcc_checksum" "$gcc_info" "$clang_info"
