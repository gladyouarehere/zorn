#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/game.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'game requires Linux'
command -v Xvfb >/dev/null || e2e_skip 'game acceptance requires Xvfb'
command -v pkg-config >/dev/null && pkg-config --exists sdl2 x11 xtst libpulse-simple || e2e_skip 'SDL2, X11, XTest and PulseAudio development files required'
e2e_init
xvfb_pid= window_pid= sound_pid=
game_cleanup() {
    saved=$?
    trap - EXIT
    for pid in "$window_pid" "$sound_pid" "$xvfb_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; fi
    done
    (exit "$saved")
    e2e_cleanup
}
trap game_cleanup EXIT

wait_for() {
    pid=$1
    shift
    for n in $(seq 100); do
        "$@" && return 0
        kill -0 "$pid" 2>/dev/null || return 1
        sleep .05
    done
    return 1
}

root=$(cd "$E2E_LIB/../../.." && pwd)
e2e_build_toolchain
e2e_build_provider window
window_provider=$E2E_PROVIDER
e2e_build_provider sound
sound_provider=$E2E_PROVIDER
${CC:-cc} -std=c17 -O2 -Wall -Wextra -Wpedantic -Werror \
    $(pkg-config --cflags x11 xtst) "$root/tests/e2e/linux-language/game-x11.c" \
    -o "$E2E_TMP/game-x11" $(pkg-config --libs x11 xtst) || e2e_fail 'build game input and pixel oracle'

. "$E2E_LIB/xvfb.sh"
xvfb_start "$E2E_TMP" -screen 0 640x480x24 -nolisten tcp -noreset ||
    e2e_fail "Xvfb did not start: $(cat "$E2E_TMP/xvfb.log")"
DISPLAY=$xvfb_display SDL_VIDEODRIVER=x11 XAUTHORITY=$E2E_TMP/Xauthority
AGENTLANG_WINDOW_SOCKET=$E2E_TMP/window.sock
AGENTLANG_SOUND_SOCKET=$E2E_TMP/sound.sock
export DISPLAY SDL_VIDEODRIVER XAUTHORITY AGENTLANG_WINDOW_SOCKET AGENTLANG_SOUND_SOCKET
"$window_provider" >"$E2E_TMP/window.log" 2>&1 &
window_pid=$!
"$sound_provider" --capture "$E2E_TMP/score.pcm" >"$E2E_TMP/sound.log" 2>&1 &
sound_pid=$!
wait_for "$window_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/window.log")"
wait_for "$sound_pid" test -S "$AGENTLANG_SOUND_SOCKET" || e2e_fail "sound provider did not start: $(cat "$E2E_TMP/sound.log")"

game=$root/examples/grid-runner
e2e_start "$game/game.al" --paused --grant window,sound
al tick "$E2E_ID" 1
assert_exit 0
xid=$(timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" find) || e2e_fail 'game window did not appear'
pixel() {
    timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" "$1" "$2" "$3" || e2e_fail "pixel $1,$2 is not $3"
}
pixel 2 6 green
pixel 5 6 yellow
pixel 0 6 blue
pixel 1 0 black

snapshot() {
    al state "$E2E_ID"
    assert_exit 0
    before_x=$(json_field "$AL_OUT" result.value.player.x)
    before_y=$(json_field "$AL_OUT" result.value.player.y)
    before_score=$(json_field "$AL_OUT" result.value.score)
    before_window=$(json_field "$AL_OUT" result.value.window)
    before_sound=$(json_field "$AL_OUT" result.value.sound)
}
unchanged() {
    kill -0 "$E2E_PID" || e2e_fail 'host process changed'
    current_xid=$(timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" find) || e2e_fail 'game window disappeared'
    [ "$current_xid" = "$xid" ] || e2e_fail 'game window changed'
    al state "$E2E_ID"
    assert_exit 0
    assert_field "$AL_OUT" result.value.player.x "$before_x"
    assert_field "$AL_OUT" result.value.player.y "$before_y"
    assert_field "$AL_OUT" result.value.score "$before_score"
    assert_field "$AL_OUT" result.value.window "$before_window"
    assert_field "$AL_OUT" result.value.sound "$before_sound"
    pixel "$before_x" "$before_y" green
}

inputs=0
previous_x=2 previous_y=6
while read -r action key scan expected_x expected_y expected_score expected_collisions; do
    case $action in
        ''|'#'*) continue ;;
        speed|migrate|broken)
            snapshot
            e2e_template "$game/$action.al" "$E2E_TMP/$action.al" "$E2E_ID"
            if [ "$action" = broken ]; then
                al patch "$E2E_ID" "$E2E_TMP/$action.al" --snapshot full --probation-ticks 1
                assert_exit 4
                assert_field "$AL_OUT" error.code E_PROBATION_TRAP
                assert_field "$AL_OUT" error.details.rolled_back true
            else
                al patch "$E2E_ID" "$E2E_TMP/$action.al" --probation-ticks 0
                assert_exit 0
                if [ "$action" = migrate ]; then assert_field "$AL_OUT" result.migrated true; fi
            fi
            unchanged
            if [ "$action" = migrate ]; then assert_field "$AL_OUT" result.value.player.collisions 0; fi
            ;;
        key)
            inputs=$((inputs + 1))
            timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" key "$xid" "$key" || e2e_fail "cannot inject $key"
            seen=0
            for n in $(seq 100); do
                al tick "$E2E_ID" 1
                assert_exit 0
                al state "$E2E_ID"
                assert_exit 0
                seen=$(json_field "$AL_OUT" result.value.input_count)
                [ "$seen" -eq "$inputs" ] && break
                [ "$seen" -lt "$inputs" ] || e2e_fail 'unexpected extra input'
                sleep .02
            done
            [ "$seen" -eq "$inputs" ] || e2e_fail "game did not observe $key"
            assert_field "$AL_OUT" result.value.last_key "$scan"
            assert_field "$AL_OUT" result.value.player.x "$expected_x"
            assert_field "$AL_OUT" result.value.player.y "$expected_y"
            assert_field "$AL_OUT" result.value.score "$expected_score"
            assert_field "$AL_OUT" result.value.display_error 0
            assert_field "$AL_OUT" result.value.sound_error 0
            if [ "$expected_collisions" != - ]; then
                assert_field "$AL_OUT" result.value.player.collisions "$expected_collisions"
            fi
            pixel "$expected_x" "$expected_y" green
            if [ "$previous_x" != "$expected_x" ] || [ "$previous_y" != "$expected_y" ]; then
                pixel "$previous_x" "$previous_y" black
            fi
            if [ "$expected_score" -eq 0 ]; then
                pixel 5 6 yellow
                pixel 1 0 black
                [ ! -s "$E2E_TMP/score.pcm" ] || e2e_fail 'sound before the first score'
            else
                pixel 12 6 yellow
                pixel 1 0 red
            fi
            previous_x=$expected_x previous_y=$expected_y
            ;;
        *) e2e_fail "unknown recorded action: $action" ;;
    esac
done <"$game/input.txt"

al tick "$E2E_ID" 4
assert_exit 0
al state "$E2E_ID"
assert_exit 0
assert_field "$AL_OUT" result.value.tone_chunks 0
assert_field "$AL_OUT" result.value.sound_error 0
python3 - "$E2E_TMP/score.pcm" <<'PY' || e2e_fail 'scoring PCM differs from the recorded effect'
import pathlib, sys, time
path = pathlib.Path(sys.argv[1])
chunk = b''.join(bytes((0, 8 if i % 109 < 54 else 248, 0, 8 if i % 109 < 54 else 248)) for i in range(1024))
expected = chunk * 4
for _ in range(200):
    actual = path.read_bytes() if path.exists() else b''
    if len(actual) >= len(expected):
        break
    time.sleep(.02)
assert actual == expected, f'expected {len(expected)} PCM bytes, got {len(actual)}'
PY

e2e_stop "$E2E_ID"
e2e_assert_clean
echo 'PASS game: recorded keyboard input, pixels, collision, score and PCM, live movement edit, state migration and rejected patch'
