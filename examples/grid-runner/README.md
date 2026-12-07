# Grid runner

A small live-editable game written in agentlang. Tap the arrow keys to move the green player to the yellow square. Blue squares are walls. Each pickup adds a red square to the score strip and plays a short sound; filling the strip wins. The window can be resized or closed normally.

## Play on a Linux desktop

Build the toolchain and the two separate providers. A running PulseAudio-compatible server and SDL2 display are required.

```sh
make build-compiler
make -C providers/window
make -C providers/sound
work=$(mktemp -d /tmp/al-game.XXXXXX)
export AGENTLANG_RUNTIME_DIR="$work/rt"
export AGENTLANG_WINDOW_SOCKET="$work/window.sock"
export AGENTLANG_SOUND_SOCKET="$work/sound.sock"
mkdir -m 700 "$AGENTLANG_RUNTIME_DIR"
providers/window/build/agentlang-window & window_pid=$!
providers/sound/build/agentlang-sound & sound_pid=$!
for _ in $(seq 100); do
    [ -S "$AGENTLANG_WINDOW_SOCKET" ] && [ -S "$AGENTLANG_SOUND_SOCKET" ] && break
    sleep .05
done
if [ -S "$AGENTLANG_WINDOW_SOCKET" ] && [ -S "$AGENTLANG_SOUND_SOCKET" ]; then
    ./compiler/target/debug/agentlang run examples/grid-runner/game.al --tick-ms 100 --grant window,sound --detach
else
    echo "A game provider did not start" >&2
fi
```

The game state and provider errors are visible with `./compiler/target/debug/agentlang state game --json`. Closing the window closes both game resources; stop the cell and providers when finished:

```sh
./compiler/target/debug/agentlang stop game
kill "$window_pid" "$sound_pid"
wait "$window_pid" "$sound_pid" 2>/dev/null || :
```

## Inspect what is shown

The game draws every tile from one classification rule: `layers_at` lists the roles covering a tile (`Floor` under every tile, then `Hud`, `Wall`, `Player` and `Pickup`), `top_role` picks the one drawn (the HUD row covers the top wall row, the player covers the pickup) and `role_color` takes its color from the named appearance in `state.look`. The same functions answer queries about the last frame the window accepted, which the game keeps in `state.shown`:

```sh
./compiler/target/debug/agentlang call game pick 8 4 --json   # {"frame": .., "inside": true, "role": "Wall", "layers": 5, "color": ..}
./compiler/target/debug/agentlang call game tiles --json      # the role and 0xRRGGBB color of every tile
```

`layers` has bit `1 << role` set for each covering role, so the HUD square at `0 0` reports `Hud` with layers `7` (floor, HUD and wall). `frame` counts accepted frames and equals `state.frames`. A state edit that the game has not drawn yet does not change the answer: picks describe the shown frame, not the current state. A frame is accepted when the window provider queues it; the test confirms each answer against the native pixels.

The wall color is one property of the running game. Changing it redraws the idle game on its next step, without input, and leaves collisions, position, score and handles unchanged:

```sh
./compiler/target/debug/agentlang exec game 'state.look.wall = Color { r: 139, g: 69, b: 19 };'
```

Moving the player through state alone still needs `state.dirty = true;` before the next step draws it.

## Live edit and replay

`speed.al` changes movement from one square per keypress to two, checking every intermediate square for walls and pickups. `migrate.al` adds a collision counter to the existing player. `blink.al` adds new behavior and state: it migrates the look with an alternate wall color, a period `blink_ms` of 300 and a game clock that each step advances by its `dt`, so the walls alternate every 300 ms of game time. Before this patch `state.look.blink_ms` does not exist and a state edit cannot add it; afterwards `exec game 'state.look.blink_ms = 0;'` stops the alternation as a single property change. `broken.al` traps during probation and is rolled back. Each is a patch template: fill its `{{ir_hash}}` and, for migration, `{{type_hash:Player}}` or `{{type_hash:Look}}` from the same live `inspect` result before applying it with `agentlang patch game <file>`. Use `--probation-ticks 0` for the patches that should succeed, to compare the exact player position and score before and after.

`input.txt` records the key names, observed SDL scancodes and expected positions and scores for one playthrough, including a wall collision, a pickup, the wall recolor, the successful patches, stopping the alternation and the rejected edit. From the repository root, run:

```sh
sh tests/e2e/linux-language/game.sh
```

The test uses a private Xvfb window, injects those keys through X11, checks the displayed pixels and retained window and process, and compares captured scoring PCM byte for byte. It compares `pick` and `tiles` answers with the native pixels of the whole frame, including overlaps and a state edit that is not yet shown. It also checks that the walls change color exactly at the 300 ms and 600 ms tick bounds, under explicit 100 ms ticks, that only those changes present frames, and that scheduled steps follow the same rule. Its capture sink is silent; playing on the desktop uses the real sound provider instead.
