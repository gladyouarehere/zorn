#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/perf.sh
perf_cli=${AGENTLANG:-}
perf_host=${AGENTLANG_HOST:-}
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
# The game pipeline attribution logic is checked even where the measurement itself is skipped.
python3 -IB "$E2E_LIB/../../../bench/test_linux_application.py" >&2 || e2e_fail 'game pipeline attribution tests'
[ "$(uname -s)" = Linux ] || e2e_skip 'application benchmarks require Linux'
command -v Xvfb >/dev/null || e2e_skip 'application benchmarks require Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst libpulse-simple || \
    e2e_skip 'application benchmarks require SDL2, X11, XTest and PulseAudio development files'
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
build=$root/build/linux-application-perf
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_PROFILE_RELEASE_OPT_LEVEL \
    CARGO_PROFILE_RELEASE_DEBUG CFLAGS CPPFLAGS LDFLAGS SANITIZE
export CC=cc
if [ -n "$perf_cli" ]; then
    case $perf_cli in /*) AGENTLANG=$perf_cli ;; *) AGENTLANG=$PWD/$perf_cli ;; esac
    [ -x "$AGENTLANG" ] || e2e_fail "benchmark CLI is not executable: $AGENTLANG"
    cli_build='supplied CLI'
else
    CARGO_TARGET_DIR="$build/cargo" cargo build --release --locked --manifest-path "$root/compiler/Cargo.toml" \
        -p al-cli --bin agentlang >&2 || e2e_fail 'build benchmark CLI'
    AGENTLANG=$build/cargo/release/agentlang
    cli_build='Cargo --release'
fi
if [ -n "$perf_host" ]; then
    case $perf_host in /*) AGENTLANG_HOST=$perf_host ;; *) AGENTLANG_HOST=$PWD/$perf_host ;; esac
    [ -x "$AGENTLANG_HOST" ] || e2e_fail "benchmark host is not executable: $AGENTLANG_HOST"
    host_build='supplied host'
else
    make -C "$root/runtime" BUILD="$E2E_TMP/runtime" CC=cc CFLAGS=-O2 CPPFLAGS= LDFLAGS= all >&2 || e2e_fail 'build benchmark host'
    AGENTLANG_HOST=$E2E_TMP/runtime/agentlang-host
    host_build='runtime C17 -O2'
fi
E2E_PROVIDER_BUILD_DIR=$E2E_TMP/window-build e2e_build_provider window >&2
ln -s "$E2E_PROVIDER" "$E2E_TMP/agentlang-window" || e2e_fail 'select window provider'
E2E_PROVIDER_BUILD_DIR=$E2E_TMP/sound-build e2e_build_provider sound >&2
ln -s "$E2E_PROVIDER" "$E2E_TMP/agentlang-sound" || e2e_fail 'select sound provider'
if [ "${AGENTLANG_E2E_SANITIZE:-0}" = 1 ]; then
    provider_build='providers C17 ASan/UBSan'
else
    provider_build='providers C17 -O2'
fi
if [ -z "$perf_cli$perf_host" ] && [ "${AGENTLANG_E2E_SANITIZE:-0}" = 0 ]; then
    AGENTLANG_PERF_BUILD='Cargo --release; runtime/providers C17 -O2; generated C17 -O2'
else
    AGENTLANG_PERF_BUILD="$cli_build; $host_build; $provider_build; generated C17 -O2"
fi
export AGENTLANG AGENTLANG_HOST AGENTLANG_PERF_BUILD
cc -O2 -std=c17 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/tests/e2e/linux-language/game-x11.c" -o "$E2E_TMP/game-x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build game oracle'
python3 -IB "$root/bench/linux_application.py" || e2e_fail 'application benchmark or output oracle'
e2e_assert_clean
