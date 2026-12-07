#!/bin/sh
# One container per comparison, not per measured sample.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
hash=$(sha256sum "$here/Dockerfile")
image="agentlang-bench:${hash%% *}"
usage() { echo 'usage: run.sh build | [test|shell] [--cpu N] [--pmu] [--io-dir DIR] [-- COMMAND ARG...]' >&2; exit 2; }

mode=${1:-}
case $mode in
    build) [ "$#" = 1 ] || usage; exec docker build -t "$image" "$here" ;;
    test|shell) shift ;;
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
    shell) [ "$#" = 0 ] || usage; set -- bash ;;
    test) [ "$#" = 0 ] || usage; set -- python3 -IB -c '
import sys, unittest
suite = unittest.defaultTestLoader.discover("bench/cross-language")
result = unittest.TextTestRunner(verbosity=2).run(suite)
sys.exit(not (result.testsRun and result.wasSuccessful() and not result.skipped))' ;;
esac

if ! docker image inspect "$image" >/dev/null 2>&1; then
    docker build -t "$image" "$here" >&2
fi
# Distinct target directories: a concurrent build in another worktree must not
# replace the executable under measurement or reuse compiled-in source paths.
target="/cache/target$repo"
set -- "$image" sh -ec '
    mkdir -p "$HOME"
    for tool in gcc g++ clang rustc zig java javac go node bun deno tsc python3 pypy3 luajit lua ruby; do
        command -v "$tool" >/dev/null || { echo "missing benchmark tool: $tool" >&2; exit 1; }
    done
    [ -x "$GRAALVM_HOME/bin/native-image" ] || { echo "missing GraalVM native-image" >&2; exit 1; }
    cargo build --manifest-path compiler/Cargo.toml --release --locked -p al-cli --bin agentlang
    exec "$@"' sh "$@"
[ "$mode" != shell ] || set -- -it "$@"
[ -z "$cpu" ] || set -- --cpuset-cpus="$cpu" -e BENCH_CPU="$cpu" "$@"
[ -z "$pmu" ] || set -- --cap-add=PERFMON "$@"
[ -z "$io" ] || set -- -v "$io:/io-work" -e BENCH_IO_DIR=/io-work "$@"
common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)
[ "$common" = "$repo/.git" ] || set -- -v "$common:$common:ro" "$@"
exec docker run --rm --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,exec,nosuid,nodev \
    -v "$repo:$repo:ro" -w "$repo" -v "agentlang-bench-cargo-$(id -u):/cache/cargo" \
    -v "agentlang-bench-target-$(id -u):/cache/target" -e CARGO_TARGET_DIR="$target" \
    -e AGENTLANG="$target/release/agentlang" -e AL_STORAGE_TEST_BIN="$target/release/agentlang" "$@"
