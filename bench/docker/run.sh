#!/bin/sh
# One container per comparison, not per measured sample.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
hash=$(sha256sum "$here/Dockerfile")
image="zorn-bench:${hash%% *}"
usage() { echo 'usage: run.sh [--portable] build | [test|shell] [--cpu N] [--pmu] [--io-dir DIR] [-- COMMAND ARG...] | focus [--cpu N] [--io-dir DIR] -- WORKLOAD [--baseline FILE]' >&2; exit 2; }

portable=
if [ "${1:-}" = --portable ]; then
    portable=1
    shift
    image="$image-portable"
fi
build_image() {
    if [ -n "$portable" ]; then
        docker build --target portable -t "$image" "$here"
    else
        docker build -t "$image" "$here"
    fi
}

mode=${1:-}
case $mode in
    build) [ "$#" = 1 ] || usage; build_image; exit ;;
    test|shell|focus) shift ;;
    *) mode=command ;;
esac
cpu= io= pmu=
while [ "$#" -gt 0 ]; do
    case $1 in
        --cpu) [ "$#" -ge 2 ] || usage; cpu=$2; shift 2 ;;
        --pmu) pmu=1; shift ;;
        --io-dir) [ "$#" -ge 2 ] || usage; io=$(cd "$2" && pwd); shift 2 ;;
        --) shift; break ;;
        *) usage ;;
    esac
done
case $mode in
    command) [ "$#" -gt 0 ] || usage ;;
    focus) [ "$#" -gt 0 ] && [ -z "$portable" ] || usage ;;
    shell) [ "$#" = 0 ] || usage; set -- bash ;;
    test) [ "$#" = 0 ] && [ -z "$portable" ] || usage; set -- python3 -IB -c '
import sys, unittest
suite = unittest.TestSuite([unittest.defaultTestLoader.discover("bench/cross-language"), unittest.defaultTestLoader.discover("bench/sandbox")])
result = unittest.TextTestRunner(verbosity=2).run(suite)
sys.exit(not (result.testsRun and result.wasSuccessful() and not result.skipped))' ;;
esac

if ! docker image inspect "$image" >/dev/null 2>&1; then
    build_image >&2
fi
# Distinct target directories: a concurrent build in another worktree must not
# replace the executable under measurement or reuse compiled-in source paths.
target="/cache/target$repo"
profile=release
cache_suffix=
if [ -n "$portable" ]; then
    arch=$(docker image inspect --format '{{.Architecture}}' "$image")
    cache_suffix="portable-$arch-"
    native=$(docker info --format '{{.Architecture}}')
    case "$native/$arch" in
        x86_64/amd64|aarch64/arm64) ;;
        *) echo "Portability measurements require native hardware ($native host, $arch image)" >&2; exit 1 ;;
    esac
    set -- "$image" sh -ec '
        mkdir -p "$HOME"
        for tool in gcc g++ clang rustc zig java javac go node tsc python3; do
            command -v "$tool" >/dev/null || { echo "missing benchmark tool: $tool" >&2; exit 1; }
        done
        cargo build --manifest-path bench/latency/Cargo.toml --release --locked --bin zorn-bench-fixture
        export BENCH_FIXTURE_CODEGEN="$CARGO_TARGET_DIR/release/zorn-bench-fixture"
        exec "$@"' sh "$@"
elif [ "$mode" = focus ]; then
    # Only the emitted -O2 cell is timed. Rebuild the emitting compiler incrementally.
    profile=debug
    set -- "$image" sh -ec '
        mkdir -p "$HOME"
        cargo build --manifest-path compiler/Cargo.toml --locked -p zorn-cli --bin zorn
        exec python3 -IB bench/steady/focus.py "$@"' sh "$@"
else
    set -- "$image" sh -ec '
    mkdir -p "$HOME"
    for tool in gcc g++ clang rustc zig java javac go node bun deno tsc python3 pypy3 luajit lua ruby dotnet sbcl ocamlopt; do
        command -v "$tool" >/dev/null || { echo "missing benchmark tool: $tool" >&2; exit 1; }
    done
    [ -x "$GRAALVM_HOME/bin/native-image" ] || { echo "missing GraalVM native-image" >&2; exit 1; }
    cargo build --manifest-path compiler/Cargo.toml --release --locked -p zorn-cli --bin zorn
    exec "$@"' sh "$@"
fi
[ "$mode" != shell ] || set -- -it "$@"
if [ -n "$cpu" ]; then
    set -- -e BENCH_CPU="$cpu" "$@"
    # focus.py pins the measured children after the parallel build.
    [ "$mode" = focus ] || set -- --cpuset-cpus="$cpu" "$@"
fi
[ -z "$pmu" ] || set -- --cap-add=PERFMON "$@"
[ -z "$io" ] || set -- -v "$io:/io-work" -e BENCH_IO_DIR=/io-work "$@"
common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)
[ "$common" = "$repo/.git" ] || set -- -v "$common:$common:ro" "$@"
exec docker run --rm --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,exec,nosuid,nodev \
    -v "$repo:$repo:ro" -w "$repo" -v "zorn-bench-cargo-$cache_suffix$(id -u):/cache/cargo" \
    -v "zorn-bench-target-$cache_suffix$(id -u):/cache/target" -e CARGO_TARGET_DIR="$target" \
    -e ZORN="$target/$profile/zorn" -e ZORN_STORAGE_TEST_BIN="$target/$profile/zorn" "$@"
