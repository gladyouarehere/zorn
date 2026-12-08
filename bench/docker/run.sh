#!/bin/sh
# One container per comparison, not per measured sample.
set -eu
t0=$(date +%s.%N)
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
hash=$(sha256sum "$here/Dockerfile")
image="zorn-bench:${hash%% *}"
usage() { echo 'usage: run.sh [--portable] build | [test|shell] [--cpu N] [--pmu] [--io-dir DIR] [-- COMMAND ARG...] | focus [--cpu N] [--io-dir DIR] -- CASE [--baseline FILE] | focus --prepare [-- CASE] | focus -- --list' >&2; exit 2; }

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
cpu= io= pmu= prepare=
while [ "$#" -gt 0 ]; do
    case $1 in
        --prepare) [ "$mode" = focus ] || usage; prepare=1; shift ;;
        --cpu) [ "$#" -ge 2 ] || usage; cpu=$2; shift 2 ;;
        --pmu) pmu=1; shift ;;
        --io-dir) [ "$#" -ge 2 ] || usage; io=$(cd "$2" && pwd); shift 2 ;;
        --) shift; break ;;
        *) usage ;;
    esac
done
case $mode in
    command) [ "$#" -gt 0 ] || usage ;;
    focus) [ -z "$portable" ] && { [ "$#" -gt 0 ] || [ -n "$prepare" ]; } || usage
        if [ -n "$prepare" ]; then
            set -- --prepare "$@"
        elif [ "$*" = --list ]; then
            # Reads the trusted case files only: no image, build or case import.
            exec python3 -IB "$repo/bench/steady/focus.py" --list
        fi ;;
    shell) [ "$#" = 0 ] || usage; set -- bash ;;
    test) [ "$#" = 0 ] && [ -z "$portable" ] || usage; set -- python3 -IB -c '
import sys, unittest
suite = unittest.TestSuite([unittest.defaultTestLoader.discover("bench/cross-language"), unittest.defaultTestLoader.discover("bench/sandbox")])
result = unittest.TextTestRunner(verbosity=2).run(suite)
sys.exit(not (result.testsRun and result.wasSuccessful() and not result.skipped))' ;;
esac

focus_fail() {  # kind, message: one JSON diagnostic, never a speed result
    hint=
    [ "$1" != not_prepared ] || hint=', "prepare": "bench/docker/run.sh focus --prepare -- CASE"'
    printf '{"error": "%s", "kind": "%s"%s}\n' "$2" "$1" "$hint"
}
if ! docker image inspect "$image" >/dev/null 2>&1; then
    if [ "$mode" = focus ] && [ -z "$prepare" ]; then
        # The timed command never starts a multi-minute image build or download.
        focus_fail not_prepared "benchmark image $image is missing"
        exit 3
    fi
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
    # Only the emitted -O2 cell is timed. Rebuild the emitting compiler incrementally; the
    # timed command builds offline and refuses a cold target, which --prepare builds once.
    profile=debug
    set -- "$image" sh -ec '
        mkdir -p "$HOME"
        offline=--offline
        if [ -n "${BENCH_FOCUS_PREPARE:-}" ]; then
            offline=
        elif [ ! -x "$ZORN" ]; then
            printf "{\"error\": \"the developer compiler of this checkout is not built\", \"kind\": \"not_prepared\", \"prepare\": \"bench/docker/run.sh focus --prepare -- CASE\"}\n"
            exit 3
        fi
        BENCH_FOCUS_T_BUILD0=$(date +%s.%N)
        cargo build $offline --manifest-path compiler/Cargo.toml --locked -p zorn-cli --bin zorn
        BENCH_FOCUS_T_BUILD1=$(date +%s.%N)
        export BENCH_FOCUS_T_BUILD0 BENCH_FOCUS_T_BUILD1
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
set -- --rm --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,exec,nosuid,nodev \
    -v "$repo:$repo:ro" -w "$repo" -v "zorn-bench-cargo-$cache_suffix$(id -u):/cache/cargo" \
    -v "zorn-bench-target-$cache_suffix$(id -u):/cache/target" -e CARGO_TARGET_DIR="$target" \
    -e ZORN="$target/$profile/zorn" -e ZORN_STORAGE_TEST_BIN="$target/$profile/zorn" "$@"
[ "$mode" = focus ] || exec docker run "$@"

# focus: one JSON object from command start to container teardown, within a hard deadline.
id=$(docker image inspect --format '{{.Id}}' "$image")
set -- -e BENCH_IMAGE="$image" -e BENCH_IMAGE_ID="$id" -e BENCH_FOCUS_T0="$t0" "$@"
if [ -n "$prepare" ]; then
    # One-time, untimed: cold compiler build, crate download and case preparation.
    exec docker run -e BENCH_FOCUS_PREPARE=1 "$@"
fi
limit=${BENCH_FOCUS_DEADLINE_S:-50}
deadline=$(awk -v t="$t0" -v l="$limit" 'BEGIN { printf "%.3f", t + l }')
name="zorn-focus-$(id -u)-$$"
pid= out=
cleanup() {  # Bounded: stop the client, kill the container, remove the buffer.
    [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
    [ -z "$name" ] || timeout 3 docker kill "$name" >/dev/null 2>&1 || true
    [ -z "$out" ] || rm -f "$out"
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM
trap 'cleanup; exit 129' HUP
out=$(mktemp "${TMPDIR:-/tmp}/zorn-focus.XXXXXX")
left=$(awk -v d="$deadline" -v n="$(date +%s.%N)" 'BEGIN { l = d - n; printf "%.3f", (l > 0 ? l : 0.001) }')
# The runner stops itself 2 s before the deadline; the watchdog kills the client at it.
timeout -s KILL "$left" docker run --name "$name" \
    -e BENCH_FOCUS_DEADLINE="$(awk -v d="$deadline" 'BEGIN { printf "%.3f", d - 2 }')" "$@" >"$out" &
pid=$!
status=0
wait "$pid" || status=$?
pid=
[ "$status" = 137 ] || name=  # The client returned, so its container has exited.
wall=$(awk -v t="$t0" -v n="$(date +%s.%N)" 'BEGIN { printf "%.3f", n - t }')
if [ "$status" = 137 ] && awk -v w="$wall" -v l="$limit" 'BEGIN { exit !(w >= l - 0.5) }'; then
    focus_fail timeout "deadline of $limit s expired (container startup, compiler build or runner)"
    exit 124
fi
result=$(cat "$out")
case $status:$result in
    0:'{'*'}')
        # Whole-command wall time, including startup, incremental build and teardown.
        printf '%s\n' "${result%\}}, \"command_wall_s\": $wall}" ;;
    *:'{'*'}') printf '%s\n' "$result"; [ "$status" != 0 ] || status=1 ;;
    *) focus_fail error "focus failed with exit status $status; see stderr (after a Cargo.lock change, run focus --prepare)"; [ "$status" != 0 ] || status=1 ;;
esac
exit "$status"
