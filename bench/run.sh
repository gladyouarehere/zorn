#!/bin/sh
# Benchmark suite (tk-fe5ae0): steady-state overhead, guard cost, patch latency, pause time,
# snapshot clone, eval and checkpoint cost. See bench/README.md.
#
#   bench/run.sh [--quick] [--json]
#
#   --quick   small run (under 60 s once built) used by `make test`; fails only on errors
#   --json    print one JSON document instead of the table
#
#   ZORN       override the zorn binary (profile is then reported as unknown)
#   ZORN_HOST  the host binary (default: runtime/build/zorn-host)
#   BENCH_BUILD     private build directory (default: build/bench, gitignored)
#   CARGO           cargo (default: cargo)
#
# Timings never fail the run: only build errors, run errors and wrong results do.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)

quick=0 json=0
for arg in "$@"; do
    case $arg in
        --quick) quick=1 ;;
        --json) json=1 ;;
        *) echo "usage: bench/run.sh [--quick] [--json]" >&2; exit 2 ;;
    esac
done

# Keep the latency tool and the default CLI on the same build profile. An overridden
# executable may have been built anywhere, so its profile cannot be inferred safely.
profile=debug
cargo_profile=
if [ "$quick" -eq 0 ]; then
    profile=release
    cargo_profile=--release
fi
cli_profile=unknown
build_cli=0
if [ -z "${ZORN:-}" ]; then
    ZORN=$root/compiler/target/$profile/zorn
    cli_profile=$profile
    [ "$quick" -eq 0 ] && build_cli=1
fi
: "${ZORN_HOST:=$root/runtime/build/zorn-host}"
: "${BENCH_BUILD:=$root/build/bench}"
: "${CARGO:=cargo}"
case $ZORN in /*) ;; *) ZORN=$(pwd)/$ZORN ;; esac
case $ZORN_HOST in /*) ;; *) ZORN_HOST=$(pwd)/$ZORN_HOST ;; esac
case $BENCH_BUILD in /*) ;; *) BENCH_BUILD=$(pwd)/$BENCH_BUILD ;; esac
export ZORN ZORN_HOST BENCH_BUILD

command -v python3 >/dev/null || { echo "bench: python3 is required" >&2; exit 1; }
if [ ! -x "$ZORN_HOST" ]; then
    echo "bench: $ZORN_HOST is not built (run make all)" >&2
    exit 1
fi
if [ "$build_cli" -eq 1 ]; then
    echo "bench: building the zorn CLI ($profile)" >&2
    CARGO_TARGET_DIR=$root/compiler/target "$CARGO" build --offline --locked --quiet --release \
        --manifest-path "$root/compiler/Cargo.toml" -p zorn-cli --bin zorn >&2
fi
if [ ! -x "$ZORN" ]; then
    echo "bench: $ZORN is not built (run make all)" >&2
    exit 1
fi

mkdir -p "$BENCH_BUILD"
out=$(mktemp -d "$BENCH_BUILD/run.XXXXXX")
trap 'rm -rf "$out"' EXIT
trap 'exit 130' INT TERM

mode_flag=
[ "$quick" -eq 1 ] && mode_flag=--quick

# The latency tool links the compiler crates; reuse the compiler's (ignored) target directory.
echo "bench: building the latency tool ($profile)" >&2
CARGO_TARGET_DIR=$root/compiler/target "$CARGO" build --offline --locked --quiet $cargo_profile \
    --manifest-path "$here/latency/Cargo.toml" >&2
latency=$root/compiler/target/$profile/zorn-bench-latency

started=$(date +%s)
echo "bench: steady-state, guard and clone" >&2
python3 -I "$here/steady/steady.py" $mode_flag --zorn "$ZORN" >"$out/steady.json"
echo "bench: patch latency, pause, eval and checkpoint" >&2
"$latency" $mode_flag --zorn "$ZORN" --host "$ZORN_HOST" >"$out/latency.json"
elapsed=$(( $(date +%s) - started ))

format=table
[ "$json" -eq 1 ] && format=json
python3 -I "$here/report.py" --format "$format" --mode "$([ "$quick" -eq 1 ] && echo quick || echo full)" \
    --cli-build-profile "$cli_profile" --elapsed-s "$elapsed" --root "$root" \
    "$out/steady.json" "$out/latency.json"
