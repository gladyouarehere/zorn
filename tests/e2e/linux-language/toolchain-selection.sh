#!/bin/sh
# Check executable selection without rebuilding the compiler or running the benchmark.
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
fake=$E2E_TMP/fake
mkdir "$fake" || e2e_fail 'create tool stubs'
ln -s /bin/true "$fake/cli"
ln -s /bin/true "$fake/host"
ln -s /bin/true "$fake/Xvfb"
ln -s /bin/true "$fake/pkg-config"
ln -s /bin/true "$fake/cc"
cat >"$fake/make" <<'SH'
#!/bin/sh
printf 'make %s\n' "$*" >>"$TEST_BUILD_LOG"
SH
cat >"$fake/cargo" <<'SH'
#!/bin/sh
printf 'cargo %s\n' "$*" >>"$TEST_BUILD_LOG"
SH
cat >"$fake/python3" <<'SH'
#!/bin/sh
case "$*" in
    *bench/linux_application.py*)
        printf '%s|%s|%s|%s|%s\n' "$AGENTLANG" "$AGENTLANG_HOST" "$AGENTLANG_PERF_BUILD" \
            "$(readlink "$E2E_TMP/agentlang-window")" "$(readlink "$E2E_TMP/agentlang-sound")" ;;
esac
SH
chmod +x "$fake/make" "$fake/cargo" "$fake/python3"
TEST_BUILD_LOG=$E2E_TMP/builds
export TEST_BUILD_LOG
: >"$TEST_BUILD_LOG"
AGENTLANG=$fake/cli AGENTLANG_HOST=$fake/host
export AGENTLANG AGENTLANG_HOST
PATH=$fake:$PATH e2e_build_toolchain
[ ! -s "$TEST_BUILD_LOG" ] || e2e_fail 'installed toolchain caused a rebuild'

# Without a supplied host, an existing CLI may be a stale default build: rebuild the toolchain.
: >"$TEST_BUILD_LOG"
(unset AGENTLANG_HOST; PATH=$fake:$PATH e2e_build_toolchain) || e2e_fail 'standalone toolchain build'
grep -q 'build-compiler' "$TEST_BUILD_LOG" || e2e_fail 'standalone run reused existing binaries without building'

PATH=$fake:$PATH AGENTLANG_E2E_SANITIZE=0 e2e_build_provider window >/dev/null
[ "$E2E_PROVIDER" = "$root/providers/window/build/agentlang-window" ] || e2e_fail 'normal provider selection'
PATH=$fake:$PATH AGENTLANG_E2E_SANITIZE=1 e2e_build_provider sound >/dev/null
[ "$E2E_PROVIDER" = "$root/providers/sound/build/asan/agentlang-sound" ] || e2e_fail 'sanitized provider selection'

: >"$TEST_BUILD_LOG"
result=$(env PATH="$fake:$PATH" AGENTLANG_E2E_SANITIZE=1 sh "$root/tests/e2e/linux-language/perf.sh") || e2e_fail 'benchmark override setup'
case $result in
    "$fake/cli|$fake/host|supplied CLI; supplied host; providers C17 ASan/UBSan; generated C17 -O2"'|'*/window-build/asan/agentlang-window'|'*/sound-build/asan/agentlang-sound) ;;
    *) e2e_fail "benchmark ignored its toolchain or providers: $result" ;;
esac
if grep -Eq 'cargo |build-compiler|/runtime ' "$TEST_BUILD_LOG"; then
    e2e_fail 'benchmark rebuilt a supplied toolchain'
fi

: >"$TEST_BUILD_LOG"
result=$(env -u AGENTLANG -u AGENTLANG_HOST PATH="$fake:$PATH" AGENTLANG_E2E_SANITIZE=0 \
    sh "$root/tests/e2e/linux-language/perf.sh") || e2e_fail 'benchmark default setup'
case $result in
    "$root/build/linux-application-perf/cargo/release/agentlang"'|'*/runtime/agentlang-host'|Cargo --release; runtime/providers C17 -O2; generated C17 -O2|'*/window-build/agentlang-window'|'*/sound-build/agentlang-sound) ;;
    *) e2e_fail "benchmark default build was not reported: $result" ;;
esac
grep -q '^cargo build --release ' "$TEST_BUILD_LOG" || e2e_fail 'default benchmark CLI was not built'
grep -q "/runtime BUILD=" "$TEST_BUILD_LOG" || e2e_fail 'default benchmark host was not built'

# A provider can report an error just before cleanup terminates it; that must fail the test.
if AGENTLANG_E2E_SANITIZE=1 sh -c '. "$1/common.sh"; e2e_init; printf "ERROR: AddressSanitizer: example\n" >"$E2E_TMP/provider.log"' \
    sh "$E2E_LIB" >"$E2E_TMP/sanitizer-check.txt" 2>&1; then
    e2e_fail 'background sanitizer report was ignored'
fi
grep -q 'sanitizer report' "$E2E_TMP/sanitizer-check.txt" || e2e_fail 'sanitizer report was not surfaced'
echo 'PASS toolchain and provider selection'
