# `zorn`

**A statically verified, zero-GC programming language where agents change programs while they run.**

A running Zorn program carries its verified code, its source and its state layout. You or an agent can connect to it, read its state, evaluate expressions, replace functions and migrate live data. The verifier checks every change before it runs, and a failed change rolls back.

**Status:** Linux language 1.0 (product version 1.0.0) on x86-64 Linux/glibc, [qualified on one recorded workstation](tests/verification/README.md#linux-language-10-release--qualified). Earlier releases are listed in [HISTORY.md](HISTORY.md).

## Core ideas

- **All state in one place.** A `cell` keeps its persistent state in one root `state` type and declares the capabilities it may use (`caps: [clock, log]`). There are no globals and no pointers in state, so state can always be cloned, serialized, migrated and checkpointed.
- **Memory safety without GC or lifetimes.** Single ownership, borrows (`in` / `inout`) that last for one call, and generational `Arena<T>` / `Handle<T>` for graphs. Code is swapped only between entry calls, so no borrow or stack frame outlives a patch.
- **No undefined behavior.** Overflow, division by zero, out-of-bounds access and stale handles trap. If a patch traps during its probation period, it rolls back. Otherwise the cell is parked with its state intact.
- **The process is the source of truth.** `zorn source <cell>` returns the code that is actually running, comments included, along with hashes and layouts for every type.
- **Typed live editing.** `eval` runs a pure expression against live state. `exec` runs a verified transaction that is undone if it fails. A type change needs a `migrate` that is checked against the running layout, and the old state stays as the rollback snapshot.
- **No ambient authority.** Native code is reached only through capabilities granted by the host. A patch cannot add capabilities without an explicit grant.

## Install

Supported target: x86-64 Linux/glibc. You need Rust, a C17 compiler, make, Python 3 and binutils. The game example also needs `pkg-config`, SDL2 and PulseAudio development files, plus a display.

The walkthrough below installs into `$PREFIX` (default `~/.local`) and works in a temporary directory. Run the blocks in order in one shell, starting from the checkout root.

<!-- guide: linux-setup -->
```sh
root=$(pwd -P)
prefix=${PREFIX:-"$HOME/.local"}
make install PREFIX="$prefix"
PATH="$prefix/bin:$PATH"
export PATH
work=$(mktemp -d /tmp/zorn-guide.XXXXXX)
ZORN_RUNTIME_DIR="$work/rt"
export ZORN_RUNTIME_DIR
mkdir -m 700 "$ZORN_RUNTIME_DIR"
mkdir "$work/project"
cd "$work/project"
field() {
    python3 -c 'import json, sys; print(json.load(sys.stdin)["result"][sys.argv[1]])' "$1"
}
```

`make install` also installs the standard library and the [agent skill](skill/zorn/SKILL.md). To register the skill with an agent, add `SKILLS_DIR="$HOME/.claude/skills"` or another folder that holds skill directories.

`zorn doc` is the language reference: `zorn doc <topic>`, `zorn doc types` and `zorn doc functions <filter>`. Every diagnostic names the topic that explains it.

### First program

`printn` is a deliberate typo. The error reports `E_UNKNOWN_NAME` at `hello.zorn:1:1`. After the fix, the program prints `Hello, world!`.

<!-- guide: linux-error -->
```sh
printf 'printn("Hello, world!");\n' > hello.zorn
error_status=0
if zorn run hello.zorn >"$work/broken.out" 2>"$work/error.txt"; then
    echo 'Expected a source error' >&2
else
    error_status=$?
    cat "$work/error.txt"
fi
printf 'println("Hello, world!");\n' > hello.zorn
zorn run hello.zorn >"$work/hello.out"
cat "$work/hello.out"
```

`zorn fmt` prints the canonical source. Add `--write` to update the file or `--check` to test it.

### A command-line tool

Package the [word counter](examples/word-count/) and run it outside the checkout:

<!-- guide: linux-count -->
```sh
cd "$root"
sh examples/word-count/install.sh "$prefix"
cd "$work/project"
printf 'café apple café\n' | word-count >"$work/stdin-count.txt"
cat "$work/stdin-count.txt"
mkdir notes
printf 'café apple café\n' > notes/input.txt
ZORN_FILES_ROOT="$PWD" word-count notes/input.txt >"$work/file-count.txt"
cat "$work/file-count.txt"
missing_status=0
if ZORN_FILES_ROOT="$PWD" word-count notes/missing.txt >"$work/missing.out" 2>"$work/missing.err"; then
    echo 'Expected a missing-file error' >&2
else
    missing_status=$?
    cat "$work/missing.err"
fi
```

### A live HTTP server

Start the [server](examples/http-server.zorn), read its port from live state and send a request:

<!-- guide: linux-server -->
```sh
cd "$root"
zorn --json run examples/http-server.zornproj --grant tcp,poll --detach >"$work/server.json"
server_id=$(field id <"$work/server.json")
port=$(zorn --json state "$server_id" --path port | field value)
python3 - "$port" <<'PY' >"$work/http.txt"
import http.client, sys
connection = http.client.HTTPConnection("127.0.0.1", int(sys.argv[1]), timeout=5)
connection.request("GET", "/", headers={"Host": "localhost"})
response = connection.getresponse()
print(response.status)
print(response.read().decode("ascii"), end="")
connection.close()
PY
cat "$work/http.txt"
zorn --json state "$server_id" --path requests >"$work/server-requests.json"
```

<!-- guide: linux-server-stop -->
```sh
zorn --json stop "$server_id" >"$work/server-stopped.json"
```

### Change a running game

The [grid runner](examples/grid-runner/) keeps its player, score and window across a live edit. This walkthrough captures the sound to a file. For audible playback, remove `--capture …`.

<!-- guide: linux-game -->
```sh
cd "$root"
make -C providers/window
make -C providers/sound
ZORN_WINDOW_SOCKET="$work/window.sock"
ZORN_SOUND_SOCKET="$work/sound.sock"
export ZORN_WINDOW_SOCKET ZORN_SOUND_SOCKET
providers/window/build/zorn-window >"$work/window.log" 2>&1 & window_pid=$!
providers/sound/build/zorn-sound --capture "$work/score.pcm" >"$work/sound.log" 2>&1 & sound_pid=$!
i=0
while [ ! -S "$ZORN_WINDOW_SOCKET" ] || [ ! -S "$ZORN_SOUND_SOCKET" ]; do
    i=$((i + 1))
    [ "$i" -lt 100 ] || break
    sleep .05
done
if [ -S "$ZORN_WINDOW_SOCKET" ] && [ -S "$ZORN_SOUND_SOCKET" ]; then
    zorn --json run examples/grid-runner/game.zorn --tick-ms 100 --grant window,sound --detach >"$work/game.json"
    game_id=$(field id <"$work/game.json")
    printf 'Game: %s\n' "$game_id"
else
    cat "$work/window.log" "$work/sound.log" >&2
fi
```

In the window, press Right three times to score a point. Then pause the game, apply the speed patch and resume. The player and score are unchanged, and each key press now moves two squares.

<!-- guide: linux-game-edit -->
```sh
zorn --json pause "$game_id" >"$work/game-paused.json"
zorn --json state "$game_id" >"$work/game-before.json"
zorn --json inspect "$game_id" --brief >"$work/game-inspect.json"
base=$(field ir_hash <"$work/game-inspect.json")
sed "s/{{ir_hash}}/$base/g" "$root/examples/grid-runner/speed.zorn" >"$work/speed.zorn"
zorn --json patch "$game_id" "$work/speed.zorn" --probation-ticks 0 >"$work/patch.json"
zorn --json state "$game_id" >"$work/game-after.json"
python3 - "$work/game-before.json" "$work/game-after.json" <<'PY'
import json, sys
for path in sys.argv[1:]:
    state = json.load(open(path))["result"]["value"]
    print("player:", state["player"], "score:", state["score"])
PY
zorn --json resume "$game_id" >"$work/game-resumed.json"
```

<!-- guide: linux-cleanup -->
```sh
zorn --json stop "$game_id"
kill "$window_pid" "$sound_pid" 2>/dev/null || :
wait "$window_pid" "$sound_pid" 2>/dev/null || :
cd "$root"
rm -rf "$work"
unset ZORN_RUNTIME_DIR ZORN_WINDOW_SOCKET ZORN_SOUND_SOCKET
```

### Call C libraries

A project can link installed C libraries through trusted binding modules. You don't need to write C:

```sh
zorn check examples/native-math/math.zornproj
zorn run examples/native-math/math.zornproj --allow-native
```

Native code runs with the operator's privileges, so `build` and `run` require `--allow-native`. The verifier cannot undo native effects. For complete projects, see [native math](examples/native-math/) and the [SQLite callback test](tests/e2e/native-callback/).

## Quickstart

Patch, roll back and migrate a running counter. This uses a build from the checkout (`make build-compiler`), a temporary store and a private socket directory. Start the [counter](examples/counter/) paused at 41:

<!-- guide: launch -->
```sh
zorn=${ZORN:-./compiler/target/debug/zorn}
work=$(mktemp -d)
export ZORN_RUNTIME_DIR="$work/rt"
mkdir -m 700 "$ZORN_RUNTIME_DIR"

field() {
    python3 -c 'import json, sys; print(json.load(sys.stdin)["result"][sys.argv[1]])' "$1"
}

started=$("$zorn" run examples/counter/counter.zorn --paused --detach --store "$work/store" --json)
printf '%s\n' "$started"
```

Read and edit state, then change the code and apply it against the base hash of the running program:

<!-- guide: apply -->
```sh
query=$("$zorn" eval counter 'state.count * 2' --json)
printf '%s\n' "$query"                 # value: 82
"$zorn" exec counter 'state.step_size = 3;' --json
"$zorn" source counter --json > "$work/base.json"
base=$(field ir_hash < "$work/base.json")
field text < "$work/base.json" | sed 's/s\.count + s\.step_size/s.count + 2 * s.step_size/' > "$work/edited.zorn"
"$zorn" apply counter "$work/edited.zorn" --base "$base" --dry-run --json
"$zorn" apply counter "$work/edited.zorn" --base "$base" --probation-ticks 0 --json
"$zorn" tick counter 1 --json
"$zorn" state counter --path count --json # value: 47
```

Roll back to the earlier code. The state stays the same:

<!-- guide: code-rollback -->
```sh
"$zorn" rollback counter --probation-ticks 0 --json
"$zorn" tick counter 1 --json
"$zorn" state counter --path count --json # value: 50
```

Change the state type with a migration. `..old` keeps the existing fields:

<!-- guide: migrate -->
```sh
"$zorn" inspect counter --brief --json > "$work/live.json"
base=$(field ir_hash < "$work/live.json")
old=$(field state_type_hash < "$work/live.json")
sed -e "s/{{ir_hash}}/$base/g" -e "s/{{type_hash:CounterState}}/$old/g" \
    examples/counter/patch_v2_migrate.zorn > "$work/migrate.zorn"
"$zorn" verify counter "$work/migrate.zorn" --json
"$zorn" patch counter "$work/migrate.zorn" --probation-ticks 0 --json
"$zorn" tick counter 1 --json
"$zorn" state counter --json             # count: 56, step_size: 3, multiplier: 2
```

Code rollback now refuses because the layouts differ. Snapshot rollback restores the older state and discards the newer one:

<!-- guide: snapshot-rollback -->
```sh
rc=0
"$zorn" rollback counter --json > "$work/refused.json" || rc=$?
test "$rc" -eq 4
cat "$work/refused.json"
snapshot=$("$zorn" rollback counter --mode snapshot --probation-ticks 0 --json)
printf '%s\n' "$snapshot"
"$zorn" state counter --path count --json # value: 50
```

Checkpoint, stop, and restore from the store:

<!-- guide: restart -->
```sh
"$zorn" checkpoint counter --json
stopped=$("$zorn" stop counter --json)
printf '%s\n' "$stopped"
restored=$("$zorn" run counter --store "$work/store" --restore --paused --detach --json)
printf '%s\n' "$restored"
"$zorn" state counter --path count --json # value: 50
```

Clean up:

<!-- guide: cleanup -->
```sh
stopped=$("$zorn" stop counter --json)
printf '%s\n' "$stopped"
test "$(printf '%s\n' "$stopped" | field stopped)" = True &&
    rm -rf "$work" &&
    unset ZORN_RUNTIME_DIR
```

## Managed mode: an agent under another UID

To hand a live cell to an agent running as a different Unix user, the operator runs the `zornd` supervisor. The agent can only submit source. Builds run in a sandbox, and only the operator can grant capabilities.

```sh
make build-compiler
examples/managed-counter/run.sh
```

Prerequisites, protocol and recovery are covered in the [managed counter runbook](examples/managed-counter/README.md).

## Repository

- `compiler/`: Rust workspace with the parser, IR, verifier, C code generator and CLI.
- `runtime/`: dependency-free C17 runtime with arenas, trap guard, state walker, swap state machine, control socket and durable store.
- `stdlib/`, `providers/`, `examples/`, `tests/`: standard library, window and sound providers, examples, and the conformance and end-to-end suites.
- [DESIGN.md](DESIGN.md): the language and architecture specification.
- [AGENTS.md](AGENTS.md): rules for agents working on this repository.
- [HISTORY.md](HISTORY.md): releases and past implementation queues.

`sh tests/e2e/linux-language/guide.sh` and `tests/e2e/proofs/guide.sh` run the code blocks in this README.

## License

[MIT](LICENSE)
