#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/perf.sh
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
    CARGO_PROFILE_RELEASE_DEBUG CFLAGS CPPFLAGS LDFLAGS
export CC=cc
make -C "$root/runtime" BUILD="$E2E_TMP/runtime" CC=cc CFLAGS=-O2 CPPFLAGS= LDFLAGS= all >&2 || e2e_fail 'build benchmark host'
CARGO_TARGET_DIR="$build/cargo" cargo build --release --locked --manifest-path "$root/compiler/Cargo.toml" \
    -p al-cli --bin agentlang >&2 || e2e_fail 'build benchmark CLI'
AGENTLANG=$build/cargo/release/agentlang
AGENTLANG_HOST=$E2E_TMP/runtime/agentlang-host
export AGENTLANG AGENTLANG_HOST
cc -O2 -std=c17 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags sdl2) \
    "$root/providers/window/window.c" -o "$E2E_TMP/agentlang-window" $(pkg-config --libs sdl2) || e2e_fail 'build window provider'
cc -O2 -std=c17 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags libpulse-simple) \
    "$root/providers/sound/sound.c" -o "$E2E_TMP/agentlang-sound" $(pkg-config --libs libpulse-simple) || e2e_fail 'build sound provider'
cc -O2 -std=c17 -Wall -Wextra -Wpedantic -Werror $(pkg-config --cflags x11 xtst) \
    "$root/tests/e2e/linux-language/game-x11.c" -o "$E2E_TMP/game-x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build game oracle'
python3 -IB "$root/bench/linux_application.py" || e2e_fail 'application benchmark or output oracle'
e2e_assert_clean
