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
make -C "$root" build-compiler || e2e_fail 'build compiler and runtime'
make -C "$root/providers/window" || e2e_fail 'build window provider'
make -C "$root/providers/sound" || e2e_fail 'build sound provider'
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
"$root/providers/window/build/agentlang-window" >"$E2E_TMP/window.log" 2>&1 &
window_pid=$!
"$root/providers/sound/build/agentlang-sound" --capture "$E2E_TMP/score.pcm" >"$E2E_TMP/sound.log" 2>&1 &
sound_pid=$!
wait_for "$window_pid" test -S "$AGENTLANG_WINDOW_SOCKET" || e2e_fail "window provider did not start: $(cat "$E2E_TMP/window.log")"
wait_for "$sound_pid" test -S "$AGENTLANG_SOUND_SOCKET" || e2e_fail "sound provider did not start: $(cat "$E2E_TMP/sound.log")"

game=$root/examples/grid-runner
e2e_start "$game/game.al" --paused --tick-ms 100 --grant window,sound
al tick "$E2E_ID" 1
assert_exit 0
xid=$(timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" find) || e2e_fail 'game window did not appear'
pixel() {
    timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" pixel "$xid" "$1" "$2" "$3" || e2e_fail "pixel $1,$2 is not $3"
}

# The game answers what its last accepted frame shows at a tile with the same
# classification rule it draws with. Role bits: Floor 1 (under every tile), Hud 2,
# Wall 4, Player 8, Pickup 16.
# pick X Y ROLE LAYERS COLOR also checks the native pixel there.
pick() {
    al call "$E2E_ID" pick "$1" "$2"
    assert_exit 0
    assert_field "$AL_OUT" result.value.inside true
    assert_field "$AL_OUT" result.value.role "$3"
    assert_field "$AL_OUT" result.value.layers "$4"
    picked=$(printf '%s' "$AL_OUT" | python3 -c '
import json, sys
c = json.load(sys.stdin)["result"]["value"]["color"]
names = {(0, 0, 0): "black", (255, 0, 0): "red", (0, 255, 0): "green", (0, 0, 255): "blue", (255, 255, 0): "yellow"}
print(names.get((c["r"], c["g"], c["b"]), "#%02x%02x%02x" % (c["r"], c["g"], c["b"])))')
    [ "$picked" = "$5" ] || e2e_fail "pick $1,$2 reports $picked, expected $5"
    pixel "$1" "$2" "$5"
}
# The number of frames the window accepted; pick reports it as the frame it answers for.
shown_frame() {
    al state "$E2E_ID" --path frames
    assert_exit 0
    json_field "$AL_OUT" result.value
}
ir_hash() {
    al inspect "$E2E_ID" --brief
    assert_exit 0
    json_field "$AL_OUT" result.ir_hash
}
# whole_frame X Y SCORE WALL: every tile of the shown frame has the role the map and state imply,
# walls have color WALL, and the native window shows exactly the colors the game reports.
whole_frame() {
    al call "$E2E_ID" tiles
    assert_exit 0
    colors=$(printf '%s' "$AL_OUT" | python3 -c '
import json, sys
px, py, score = map(int, sys.argv[1:4])
wall = int(sys.argv[4].lstrip("#"), 16)
v = json.load(sys.stdin)["result"]["value"]
assert v["frame"] > 0, v["frame"]
target = 5 if score % 2 == 0 else 12
for y in range(12):
    for x in range(16):
        if y == 0: role = "Hud"
        elif y in (1, 11) or x in (0, 15) or (x == 8 and 3 <= y <= 8 and y != 6): role = "Wall"
        elif (x, y) == (px, py): role = "Player"
        elif (x, y) == (target, 6) and score < 14: role = "Pickup"
        else: role = "Floor"
        assert v["roles"][y][x] == role, (x, y, v["roles"][y][x], role)
        assert role != "Wall" or v["rgb"][y][x] == wall, (x, y, hex(v["rgb"][y][x]))
print(" ".join("#%06x" % c for row in v["rgb"] for c in row))
' "$1" "$2" "$3" "$4") || e2e_fail "shown roles differ: $AL_OUT"
    # shellcheck disable=SC2086
    timeout 8s "$E2E_TMP/game-x11" "$DISPLAY" "$xvfb_pid" frame "$xid" $colors ||
        e2e_fail 'native frame differs from the reported tiles'
}

pick 2 6 Player 9 green
pick 5 6 Pickup 17 yellow
pick 0 6 Wall 5 blue
pick 8 4 Wall 5 blue
pick 8 6 Floor 1 black
pick 0 0 Hud 7 black
pick 1 0 Hud 7 black
for outside in '-1 0' '16 0' '0 12'; do
    # shellcheck disable=SC2086
    al call "$E2E_ID" pick $outside
    assert_exit 0
    assert_field "$AL_OUT" result.value.inside false
    assert_field "$AL_OUT" result.value.layers 0
done
[ "$(shown_frame)" -eq 1 ] || e2e_fail 'first frame was not counted once'
al call "$E2E_ID" pick 2 6
assert_field "$AL_OUT" result.value.frame 1
whole_frame 2 6 0 '#0000ff'
wall=blue

snapshot() {
    al state "$E2E_ID"
    assert_exit 0
    before_x=$(json_field "$AL_OUT" result.value.player.x)
    before_y=$(json_field "$AL_OUT" result.value.player.y)
    before_score=$(json_field "$AL_OUT" result.value.score)
    before_window=$(json_field "$AL_OUT" result.value.window)
    before_sound=$(json_field "$AL_OUT" result.value.sound)
    before_ir=$(ir_hash)
    before_frame=$(shown_frame)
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
    [ "$(ir_hash)" = "$before_ir" ] || [ "$1" = patched ] || e2e_fail 'state edit changed the program'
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
            unchanged patched
            if [ "$action" = migrate ]; then assert_field "$AL_OUT" result.value.player.collisions 0; fi
            [ "$(ir_hash)" != "$before_ir" ] || [ "$action" = broken ] || e2e_fail "$action did not change the program"
            ;;
        recolor)
            # One named property of the running game: the wall appearance. The idle game redraws
            # it on the next step without input; collision, position, score and handles stay.
            snapshot
            al exec "$E2E_ID" 'state.look.wall = Color { r: 139, g: 69, b: 19 };'
            assert_exit 0
            wall='#8b4513'
            al tick "$E2E_ID" 1
            assert_exit 0
            unchanged
            [ "$(shown_frame)" -eq $((before_frame + 1)) ] || e2e_fail 'recolor did not redraw once'
            whole_frame "$before_x" "$before_y" "$before_score" "$wall"
            pick 0 6 Wall 5 "$wall"
            pick 8 4 Wall 5 "$wall"
            pick 0 0 Hud 7 black
            pick 1 0 Hud 7 red
            al tick "$E2E_ID" 3
            assert_exit 0
            [ "$(shown_frame)" -eq $((before_frame + 1)) ] || e2e_fail 'idle game redrew an unchanged frame'
            ;;
        blink)
            # Alternation is new behavior and state: a state edit cannot add it ...
            snapshot
            al exec "$E2E_ID" 'state.look.blink_ms = 300;'
            [ "$AL_RC" -ne 0 ] || e2e_fail 'state edit introduced a new property'
            assert_field "$AL_OUT" error.code E_UNKNOWN_FIELD
            # ... so a verified patch migrates the look and advances a game clock.
            e2e_template "$game/blink.al" "$E2E_TMP/blink.al" "$E2E_ID"
            al patch "$E2E_ID" "$E2E_TMP/blink.al" --probation-ticks 0
            assert_exit 0
            assert_field "$AL_OUT" result.migrated true
            unchanged patched
            [ "$(ir_hash)" != "$before_ir" ] || e2e_fail 'blink did not change the program'
            al state "$E2E_ID"
            assert_field "$AL_OUT" result.value.look.blink_ms 300
            assert_field "$AL_OUT" result.value.look.clock_ms 0
            # Each explicit tick advances 100 ms: walls turn white after 300 ms and back after 600 ms,
            # and only those two transitions present a frame.
            for k in 1 2 3 4 5 6 7; do
                al tick "$E2E_ID" 1
                assert_exit 0
                if [ $((k * 100 / 300 % 2)) -eq 1 ]; then color='#ffffff'; else color=$wall; fi
                redraws=$(( (k >= 3) + (k >= 6) ))
                pick 8 4 Wall 5 "$color"
                [ "$(shown_frame)" -eq $((before_frame + redraws)) ] ||
                    e2e_fail "tick $k presented $(($(shown_frame) - before_frame)) frames, expected $redraws"
            done
            al state "$E2E_ID"
            assert_field "$AL_OUT" result.value.look.clock_ms 700
            whole_frame "$before_x" "$before_y" "$before_score" "$wall"
            # Scheduled steps keep the same bounds in real time.
            al inspect "$E2E_ID" --brief
            first_tick=$(json_field "$AL_OUT" result.tick)
            al resume "$E2E_ID"
            assert_exit 0
            sleep 1.2
            al pause "$E2E_ID"
            assert_exit 0
            al inspect "$E2E_ID" --brief
            ran=$(($(json_field "$AL_OUT" result.tick) - first_tick))
            [ "$ran" -ge 3 ] || e2e_fail "only $ran scheduled ticks ran"
            al state "$E2E_ID"
            clock=$(json_field "$AL_OUT" result.value.look.clock_ms)
            [ "$clock" -eq $((700 + ran * 100)) ] || e2e_fail "clock $clock after $ran scheduled ticks"
            if [ $((clock / 300 % 2)) -eq 1 ]; then color='#ffffff'; else color=$wall; fi
            pick 0 6 Wall 5 "$color"
            unchanged patched
            ;;
        stop)
            # Stopping is again a single property: wait for a white phase, then set blink_ms to 0.
            for _ in 1 2 3 4; do
                al call "$E2E_ID" pick 8 4
                [ "$(json_field "$AL_OUT" result.value.color.g)" = 255 ] && break
                al tick "$E2E_ID" 1
                assert_exit 0
            done
            pick 8 4 Wall 5 '#ffffff'
            snapshot
            al exec "$E2E_ID" 'state.look.blink_ms = 0;'
            assert_exit 0
            al tick "$E2E_ID" 1
            assert_exit 0
            unchanged
            pick 8 4 Wall 5 "$wall"
            [ "$(shown_frame)" -eq $((before_frame + 1)) ] || e2e_fail 'stop did not redraw once'
            al tick "$E2E_ID" 6
            assert_exit 0
            [ "$(shown_frame)" -eq $((before_frame + 1)) ] || e2e_fail 'stopped walls still alternate'
            whole_frame "$before_x" "$before_y" "$before_score" "$wall"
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
            pick "$expected_x" "$expected_y" Player 9 green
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

# Overlap and the shown frame: a state-only move onto the pickup is not shown until the game
# redraws, and then the player covers the pickup.
al exec "$E2E_ID" 'state.player.x = 12; state.player.y = 6;'
assert_exit 0
al tick "$E2E_ID" 1
assert_exit 0
pick 12 6 Pickup 17 yellow
pick 9 2 Player 9 green
al exec "$E2E_ID" 'state.dirty = true;'
assert_exit 0
al tick "$E2E_ID" 1
assert_exit 0
pick 12 6 Player 25 green
pick 9 2 Floor 1 black
whole_frame 12 6 1 "$wall"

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
echo 'PASS game: recorded keyboard input, pixels, collision, score and PCM, picked roles and overlap, idle wall recolor, timed wall alternation and stop, live movement edit, state migrations and rejected patch'
