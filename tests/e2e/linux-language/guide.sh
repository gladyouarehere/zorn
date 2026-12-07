#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/guide.sh
set -eu

# A missing prerequisite skips the guide (exit 77, as tests/e2e/linux-language/run.sh expects).
skip() { echo "skipped: $*" >&2; exit 77; }
[ "$(uname -s)" = Linux ] && [ "$(id -u)" -ne 0 ] || skip 'guide acceptance requires an unprivileged Linux account'
command -v Xvfb >/dev/null || skip 'guide acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst libpulse-simple ||
    skip 'SDL2, X11, XTest and PulseAudio development files required'

# The README blocks run from the checkout root, wherever this script was started:
# tests/e2e/run.sh starts it from tests/e2e/linux-language.
root=$(cd "$(dirname "$0")/../../.." && pwd -P)
cd "$root"
tmp=$(mktemp -d /tmp/al-guide-test.XXXXXX)
work= server_id= game_id= window_pid= sound_pid= xvfb_pid=
cleanup() {
    status=$?
    trap - EXIT INT TERM
    if [ -n "${AGENTLANG_RUNTIME_DIR:-}" ] && [ -d "$AGENTLANG_RUNTIME_DIR" ] && [ -x "${prefix:-}/bin/agentlang" ]; then
        [ -z "$game_id" ] || "$prefix/bin/agentlang" --json stop "$game_id" >/dev/null 2>&1 || :
        [ -z "$server_id" ] || "$prefix/bin/agentlang" --json stop "$server_id" >/dev/null 2>&1 || :
    fi
    for pid in "$window_pid" "$sound_pid" "$xvfb_pid"; do
        [ -z "$pid" ] || kill "$pid" 2>/dev/null || :
    done
    for pid in "$window_pid" "$sound_pid" "$xvfb_pid"; do
        [ -z "$pid" ] || wait "$pid" 2>/dev/null || :
    done
    [ -z "$work" ] || rm -rf "$work"
    rm -rf "$tmp"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Source the published blocks in one shell, just as a reader follows the guide.
block() {
    awk -v marker="<!-- guide: $1 -->" '
        $0 == marker { found = 1; next }
        found && /^```sh$/ { inside = 1; next }
        inside && /^```$/ { done = 1; exit }
        inside { print }
        END { if (!done) exit 1 }
    ' "$root/README.md" > "$tmp/block.sh"
    . "$tmp/block.sh"
}

wait_for() {
    pid=$1
    shift
    n=0
    until "$@"; do
        kill -0 "$pid" 2>/dev/null || return 1
        n=$((n + 1))
        [ "$n" -lt 200 ] || return 1
        sleep .05
    done
}

# A fresh home and prefix, while retaining the operator's installed Rust toolchain.
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
HOME=$tmp/home
PREFIX=$HOME/.local
export HOME PREFIX
mkdir "$HOME"
unset AGENTLANG_HOST AGENTLANG_RUNTIME_DIR AGENTLANG_WINDOW_SOCKET AGENTLANG_SOUND_SOCKET AGENTLANG_FILES_ROOT

block linux-setup
[ "$(command -v agentlang)" = "$prefix/bin/agentlang" ]
[ "$PWD" = "$work/project" ]
block linux-error
[ "$error_status" -eq 1 ]
grep -Fq 'error[E_UNKNOWN_NAME]: Unknown function printn' "$work/error.txt"
grep -Fq 'hello.al:1:1' "$work/error.txt"
[ ! -s "$work/broken.out" ]
printf 'Hello, world!\n' > "$tmp/expected"
cmp "$tmp/expected" "$work/hello.out"

block linux-count
[ "$missing_status" -eq 1 ]
printf 'apple\t1\ncaf\303\251\t2\n' > "$tmp/expected"
cmp "$tmp/expected" "$work/stdin-count.txt"
cmp "$tmp/expected" "$work/file-count.txt"
[ ! -s "$work/missing.out" ]
grep -Fq 'word-count: cannot open file' "$work/missing.err"

block linux-server
server_pid=$(field pid < "$work/server.json")
kill -0 "$server_pid"
[ "$(readlink -f "/proc/$server_pid/exe")" = "$prefix/bin/agentlang-host" ]
printf '200\nok\n' > "$tmp/expected"
cmp "$tmp/expected" "$work/http.txt"
[ "$(field value < "$work/server-requests.json")" = 1 ]
block linux-server-stop
server_id=

${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags x11 xtst) "$root/tests/e2e/linux-language/game-x11.c" \
    -o "$tmp/game-x11" $(pkg-config --libs x11 xtst)
. "$root/tests/e2e/lib/xvfb.sh"
xvfb_start "$tmp" -screen 0 640x480x24 -nolisten tcp -noreset || { cat "$tmp/xvfb.log" >&2; exit 1; }
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$tmp/Xauthority
export DISPLAY SDL_VIDEODRIVER XAUTHORITY

block linux-game
game_pid=$(field pid < "$work/game.json")
kill -0 "$game_pid"
[ "$(readlink -f "/proc/$game_pid/exe")" = "$prefix/bin/agentlang-host" ]
xid=$("$tmp/game-x11" "$DISPLAY" "$xvfb_pid" find)
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 2 6 green

# Deliver one physical key event at a time, waiting for the game to consume it.
key_right() {
    expected=$1
    "$tmp/game-x11" "$DISPLAY" "$xvfb_pid" key "$xid" Right
    n=0
    while :; do
        count=$(agentlang --json state "$game_id" --path input_count | field value)
        [ "$count" = "$expected" ] && break
        n=$((n + 1))
        [ "$n" -lt 200 ] || { echo "game did not consume key $expected" >&2; exit 1; }
        sleep .05
    done
}
key_right 1
key_right 2
key_right 3
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 5 6 green
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 1 0 red

block linux-game-edit
kill -0 "$game_pid"
[ "$("$tmp/game-x11" "$DISPLAY" "$xvfb_pid" find)" = "$xid" ]
python3 - "$work/game-before.json" "$work/game-after.json" "$work/patch.json" <<'PY'
import json, sys
before, after, patch = (json.load(open(path)) for path in sys.argv[1:])
a, b = before['result']['value'], after['result']['value']
assert patch['ok'] and a['player'] == {'x': 5, 'y': 6} and a['score'] == 1
assert all(a[key] == b[key] for key in ('player', 'score', 'window', 'sound'))
assert b['display_error'] == 0 and b['sound_error'] == 0
PY
key_right 4
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 7 6 green
python3 - "$work/score.pcm" <<'PY'
import pathlib, sys, time
path = pathlib.Path(sys.argv[1])
for _ in range(100):
    if path.exists() and path.stat().st_size >= 16384:
        break
    time.sleep(.05)
chunk = b''.join(bytes((0, 8 if i % 109 < 54 else 248, 0, 8 if i % 109 < 54 else 248)) for i in range(1024))
assert path.read_bytes() == chunk * 4
PY

# The installed skill's state-edit example on the running game, addressed by the socket from its
# launch reply: moving the player in state leaves the old frame on screen while steps keep
# running, and asking for a redraw presents the new position.
skill_block() {
    awk -v marker="<!-- guide: $1 -->" '
        $0 == marker { found = 1; next }
        found && /^```sh$/ { inside = 1; next }
        inside && /^```$/ { done = 1; exit }
        inside { print }
        END { if (!done) exit 1 }
    ' "$prefix/share/agentlang/skill/agentlang/SKILL.md" > "$tmp/block.sh"
    . "$tmp/block.sh"
}
al=agentlang
cell=$(field socket < "$work/game.json")
game_tick() { agentlang --json inspect "$cell" --brief | field tick; }
skill_block state-edit > "$tmp/state-edit.out"
grep -Fq '"value":false' "$tmp/state-edit.out"
first=$(game_tick)
n=0
until [ $(($(game_tick) - first)) -ge 3 ]; do
    n=$((n + 1))
    [ "$n" -lt 200 ] || { echo 'the game stopped stepping' >&2; exit 1; }
    sleep .05
done
[ "$(agentlang --json state "$cell" --path player | python3 -c 'import json, sys; print(json.load(sys.stdin)["result"]["value"])')" = "{'x': 3, 'y': 6}" ]
[ "$(agentlang --json state "$cell" --path dirty | field value)" = False ]
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 7 6 green
skill_block redraw > "$tmp/redraw.out"
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 3 6 green
"$tmp/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" 7 6 black

block linux-cleanup
[ ! -e "$work" ]
window_pid= sound_pid= game_id=
echo 'PASS guide: installed hello, diagnostic, word count, HTTP, live game edit and skill redraw'
