# `zorn`

**A statically verified, zero-GC, agent-native systems language for living software.**

Each Zorn program carries its verified code and state layout. You can connect to a running process, inspect its state, evaluate an expression, replace a function and migrate live data. The verifier checks each change before it runs.

The 1.0 target is a general-purpose Linux language. Write a command-line tool, a server and a playable game in Zorn, then change the running server or game while its state survives. [Acceptance criteria](DESIGN.md#106-linux-language-10-acceptance).

> **Status:** v0.2.0 was qualified for **one supervised cell** on the [recorded x86-64 Linux/glibc revision and profile](tests/verification/README.md). A separate agent UID can read and submit source; only the operator can grant capabilities. Start with the [managed counter](examples/managed-counter/).
> The standalone interface still accepts **trusted native clients**. It is not a fallback for a managed agent.
> **v0.3.0** adds [multi-file projects](examples/work-queue/) for one cell: `pack` reproduces the single-file program and `diff` derives an ordinary source patch offline, qualified on the [same profile](tests/verification/README.md#v030-release--qualified). The [v0.3 post-release audit](tests/verification/README.md#v03-post-release-audit) is separate from that release decision.
> **v0.4.0** makes an array declaration its [only capacity literal](examples/work-queue/README.md#one-capacity-literal-with-extents): `p.len` reads a fixed-array place and `[e; _]` takes its count from the expected type, so the live FIFO grows from four to eight slots by editing one line plus its migration. [Qualified on the same profile](tests/verification/README.md#v040-release--qualified).
> **v0.5.0** adds offline [`zorn prepare`](examples/work-queue/README.md#prepared-handoff-zorn-prepare): from one saved `source` reply and the unedited project copy it refuses a stale workspace and prints the exact managed `verify` or `submit` params, commit number included. [Qualified revision and platform](tests/verification/README.md#v050-release--qualified); [post-release fixes](tests/verification/README.md#v05-post-release-audit).
> **v0.6.0** reopens the managed store on its original ext4 disk after an orderly guest shutdown and after an external stop of the whole Linux guest: acknowledged commits, operator approvals and checkpoints survive, a pending proposal grants nothing, and a repair whose reply was lost appears once. No new language feature, wire method or disk format. [Qualified for one recorded QEMU guest, ext4 and virtual-disk combination](tests/verification/README.md#v060-release--qualified), not physical power loss. Linux language 1.0 followed.
> **Linux language 1.0** is a general-purpose, live-editable Linux language: a one-line program, a packaged command-line tool, an HTTP server whose handler and state change under traffic, and a playable game whose rules change with its window and score intact. An ill-typed edit is refused while the running program keeps answering. [Qualified on one recorded x86-64 Linux/glibc workstation](tests/verification/README.md#linux-language-10-release--qualified) with the published application budgets; the record lists two earlier runs that missed a budget and the limits. The product version is 1.0.0 ([what the number changes](tests/verification/README.md#product-version-100)).

---

## Core Ideas at a Glance

1. **Cells with no state spill (*Theseus OS*).** Every `cell` owns its entire persistent state in one root `state` type and declares its capability ceiling (`caps: [clock, log]`). No hidden globals, no pointers or code addresses in state — so state can always be cloned, serialized, migrated, and checkpointed.
2. **Zero-GC safety without lifetime annotations (*second-class values*, *Hylo*).** Single ownership, borrows (`in` / `inout`) that exist only for the duration of a call, and generational `Arena<T>` / `Handle<T>` for graphs. Code is swapped only between entry invocations, when no cell code is on the stack, so no borrow and no old stack frame can survive a patch.
3. **No undefined behavior.** Every operation yields a value or a **trap** — overflow, division by zero, out-of-bounds, stale handle. A trap is contained: during a patch's probation it rolls the patch back; in steady state it **parks** the cell with its state intact for inspection and repair.
4. **The process is its own source of truth.** A running cell carries its canonical IR, its source (comments included), and a **Live Schema IDL** with content hashes, sizes, and offsets of every type. `zorn source <cell>` returns the code that is actually running.
5. **Typed live evaluation.** `eval` runs a type-checked, pure expression against live state; `exec` runs a verified one-shot transaction that is undone if it traps or breaks an invariant.
6. **Typed, non-destructive state migration.** Changing a live type requires a `migrate` that is checked against the exact running `type_hash`. It reads the old state and builds the new one; the untouched old state is the rollback snapshot. Unchanged fields are derived (`..old`), including the elements of arenas, with handles preserved.
7. **Patches name their base.** Standalone checks the current program's `ir_hash`; a same-IR state repair cannot be distinguished by that hash alone. Managed updates also bind the store commit and return a durable receipt. With a store configured, the host journals committed generations and can restore checkpointed state on restart.
8. **No ambient authority.** A cell reaches native code only through capabilities resolved by the host. A patch cannot bind arbitrary C symbols or widen its capabilities without an explicit grant.

---

## Install

This walkthrough starts in a checkout and uses a private, short-lived working directory. It installs into a user-owned prefix, runs a program outside the checkout, packages a CLI, connects to a server and changes a running game. Run the blocks in order in the same shell.

The supported target is x86-64 Linux/glibc. Building from source needs Rust and Cargo, a C17 compiler, make, Python 3 and binutils; running source still needs the C compiler. The host must pass its native-stack qualification for the installed compiler and libraries: an unsupported profile is refused, not bypassed. The game also needs `pkg-config`, SDL2 and PulseAudio development files, and a working SDL display. The optional audible playback requires a running PulseAudio-compatible server. See the [provider contracts](DESIGN.md#10613-linux-pcm-sound-a74) and [installation layout](DESIGN.md#1061-first-program-the-main-block-a61).

From the checkout root, install the toolchain. `PREFIX` must be an absolute path; it defaults to `~/.local`. A local standalone launch grants the program's requested capabilities by default. The private runtime directory keeps this walkthrough's cell names separate from other processes.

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

`make install` also installs the [agent skill](skill/zorn/SKILL.md) for this CLI at `$prefix/share/zorn/skill/zorn/SKILL.md`. Registering it with an agent is explicit: `make install PREFIX="$prefix" SKILLS_DIR="$HOME/.claude/skills"` adds the single link `zorn` there for Claude Code, or for another agent that loads `SKILL.md` directories from a folder. An existing `zorn` skill in that folder is refused before anything is written, and `make uninstall` removes the link only while it still points at this prefix. The skill tells an operator to address a process by the `socket` from its own launch reply, so a second process with the same cell name, or a shell without `ZORN_RUNTIME_DIR`, cannot redirect an edit.

### Look up the language

`zorn doc` prints the language guide by example from the installed CLI: every topic with its rules and examples, each checked against this toolchain. `zorn doc <topic>` shows one topic and also accepts common terms such as `zorn doc loop` or `zorn doc borrow`. `zorn doc types` and `zorn doc functions <filter>` list the types and the built-in, standard-library and platform functions with their exact signatures and restrictions. `zorn doc examples <topic>` gives the commands that reproduce each example. With `--json` the same catalog comes back as one envelope. A diagnostic names the topic that explains it (`= doc: zorn doc inout`). `make install` also installs the standard library sources under `$prefix/share/zorn/stdlib`.

### Call C libraries from Zorn

A standalone project can use an installed library without writing a `.c` file. Put verified application code in `sources`, and trusted Zorn binding modules in `native.sources`. Link by library name, e.g. `"libraries": ["sqlite3"]` for `-lsqlite3`. A binary library alone need not describe its parameter types or record layouts: use the matching development header. The [SQLite callback test](tests/e2e/native-callback/) is a complete project; the [native math example](examples/native-math/) shows how to include existing C sources instead.

```sh
zorn check examples/native-math/math.zornproj
zorn run examples/native-math/math.zornproj --allow-native
```

`check` verifies the Zorn declarations without executing C. `build` and `run` require explicit trust: `--allow-native` compiles or loads an adapter with the operator's privileges. The ordinary `--grant` check still applies. `build` puts the adapter beside the cell binary; pass the **bundle directory** to `run` on the same ABI with the shared libraries installed. Native inputs are not portable Zorn packages and cannot be introduced through managed submissions or loaded from the durable store.

For a direct ABI match, use an `extern "C" fn` with `caps [native]`. Scalars pass by value, `inout` scalars as output pointers, and `Handle<T>` as an opaque `struct T *`. A borrowed `in str`, `in Bytes` or `inout Bytes` passes a pointer **and** a `size_t` byte count, not a NUL-terminated string. Do not retain pointers to Zorn storage.

For any conversion, define the matching function in a trusted `.zorn` binding module. `header("stdlib.h");` brings in C declarations. For example, `let qr: div_t = div(a, b); return qr.rem;` reads the result of a C function that returns a struct by value. `c_zero()` initializes a native record, `c_addr(x)` takes an output address, and `c_null()` supplies a null pointer. Header types and field access belong in the binding; decisions about the application's behavior belong in the verified source. When freeing opaque resources, clear or replace the caller's `inout Handle<T>` so aliases cannot outlive the object.

For a callback that must survive a patch, give C the adapter entry, **not** the address of the implementation. The SQLite project registers a progress handler once. Editing its verified `poll` function changes whether the next query completes; rollback restores the original behavior without reopening the database. The native adapter itself stays fixed at launch. Native calls are trusted: the verifier cannot undo their effects or turn a bug in the external library into a recoverable Zorn trap.

### Diagnose and run a first program

`printn` is deliberately misspelled. The error identifies `E_UNKNOWN_NAME` at `hello.zorn:1:1`; replacing it with `println` prints exactly `Hello, world!`. With `--json`, the CLI reserves stdout for its envelope and sends the program's output to stderr.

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

`zorn fmt hello.zorn` prints canonical source with comments preserved; add `--write` to update
the file or `--check` to test it without writing. With `--json --check`, a canonical file reports
`result.canonical: true` and an empty `result.edits` array. A different file exits 1 with
`E_FMT_DIFF`: `error.details.edits` contains one replacement with `start` and `end` as half-open
UTF-8 byte offsets into the original file and `replacement` as the text to insert.
`--write` refuses to replace a regular file if it observes that the input changed or disappeared
after it was read. Another writer can still change it between the final check and the atomic rename:
POSIX does not provide a conditional rename for this case. Editors that need to avoid this race
should use the non-writing output or JSON edits and apply them with their own version check.

### Build a command-line tool

The [word counter](examples/word-count/) is written in Zorn. Package and install it beside the toolchain, then use it from the fresh directory. Both inputs produce `apple<TAB>1` and `café<TAB>2`. The missing file exits 1 with an error.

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

Input is case-sensitive UTF-8, split on Unicode whitespace and sorted by UTF-8 bytes; invalid UTF-8 is an error. File paths are relative to the explicit `ZORN_FILES_ROOT`; symlinks, `.` and `..` are refused. This root is a capability grant, not an OS sandbox: hard links and concurrent directory moves still matter. The installed package runs without the checkout.

### Connect to a live HTTP server

The [server](examples/http-server.zorn) selects an ephemeral IPv4 loopback port. Read the port from its live state and send a request; the response is `200` and `ok`. The detached process remains alive until stopped.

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

It accepts at most two simultaneous connections and one request per connection. Headers are limited to 8192 bytes; request bodies are not supported. It is a loopback example, not a public HTTP server. The [server test](tests/e2e/linux-language/server.sh) also changes its handler and migrates its counter while clients are connected.

<!-- guide: linux-server-stop -->
```sh
zorn --json stop "$server_id" >"$work/server-stopped.json"
```

### Play and change a game

The [grid runner](examples/grid-runner/) keeps its player, score and window across a live edit. The providers are separate processes; their private socket paths must fit the Linux Unix-socket limit. This walkthrough captures the scoring sound to `score.pcm`, so it is silent and needs no audio server. For audible playback, remove `--capture "$work/score.pcm"` from the sound-provider command.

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

In the window, press Right three times: the green player reaches the yellow square and the red score strip shows one point. Leave the window open. Pause, capture the running hash and state, and apply the supplied speed patch with zero probation ticks. The printed player and score remain unchanged; after resuming, each arrow press moves two squares, checking the intermediate squares too.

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

Closing the window releases its resources but does not stop the cell. Stop the game and providers when finished. A memory rollback cannot retract displayed frames, sent bytes or played sound.

For applications that need mouse look or picking, the [window provider guide](providers/window/README.md) documents mouse events and asynchronous relative mode; these use the same `window` grant.

<!-- guide: linux-cleanup -->
```sh
zorn --json stop "$game_id"
kill "$window_pid" "$sound_pid" 2>/dev/null || :
wait "$window_pid" "$sound_pid" 2>/dev/null || :
cd "$root"
rm -rf "$work"
unset ZORN_RUNTIME_DIR ZORN_WINDOW_SOCKET ZORN_SOUND_SOCKET
```

`sh tests/e2e/linux-language/guide.sh` executes these blocks with a fresh home and prefix, a private Xvfb display and a silent PCM capture, then follows the installed skill's state-edit and redraw example on the running game. It requires Xvfb and X11/XTest development files in addition to the dependencies above; without them, or under root, it prints a `skipped:` line and exits 77, which `make test` reports as a skip. `sh tests/e2e/linux-language/install.sh` covers the skill's installation, registration and an operator following it with the checkout hidden. The toolchain's `make uninstall PREFIX="$prefix"` removes only its unchanged installed files; the separately installed `word-count` package and launcher are not part of that uninstall.

## Quickstart

Build the `build-compiler` Make target from a supported checkout. Run these blocks in order in the same shell from the repository root; the JSON extraction uses Python 3. The exercise uses a temporary store and a private socket directory so the name `counter` refers only to this demo.

Start the [example counter](examples/counter/) paused at 41. While paused, only explicit ticks (or patch probation) run `step`.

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

`eval` reads state without changing it; `exec` makes a verified, invariant-checked state edit. Capture the canonical source and its base hash in **one** response. Edit the tick increment, preview the derived patch, and commit. With zero probation ticks, the only step is the one requested by `tick`.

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

Default rollback mode restores earlier **code**, keeping `count` at 47 and `step_size` at 3. The original step adds 3 again, not 6.

<!-- guide: code-rollback -->
```sh
"$zorn" rollback counter --probation-ticks 0 --json
"$zorn" tick counter 1 --json
"$zorn" state counter --path count --json # value: 50
```

For a schema change, take the base program hash and the old layout hash from the same inspection. The patch template's `..old` keeps the existing fields; the migration adds `multiplier`.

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

Code-mode rollback now refuses with `E_ROLLBACK_NEEDS_MIGRATION` because the earlier code expects a different layout. Snapshot mode explicitly discards newer state: with no probation steps it restores `count` to 50 and reports one discarded tick. Use a forward migration instead if you need to keep changes made under the new schema.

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

Checkpoint, stop, and restart by cell name from the store, not from a source file. `--restore` keeps checkpointed state; without it the stored code runs its initializer again.

<!-- guide: restart -->
```sh
"$zorn" checkpoint counter --json
stopped=$("$zorn" stop counter --json)
printf '%s\n' "$stopped"
restored=$("$zorn" run counter --store "$work/store" --restore --paused --detach --json)
printf '%s\n' "$restored"
"$zorn" state counter --path count --json # value: 50
```

When finished (or leaving the exercise early), stop the demo and remove its temporary files. See the [agent skill](skill/zorn/SKILL.md) for the live editing and parked-fault workflow.

<!-- guide: cleanup -->
```sh
stopped=$("$zorn" stop counter --json)
printf '%s\n' "$stopped"
test "$(printf '%s\n' "$stopped" | field stopped)" = True &&
    rm -rf "$work" &&
    unset ZORN_RUNTIME_DIR
```

## Managed Quickstart (v0.2: two principals)

The standalone commands above trust their caller with native code. To delegate a live cell to an **agent under a different Unix UID**, the operator runs the `zornd` supervisor and hands the agent only one connected stream ([DESIGN.md §8.5.1](DESIGN.md#851-managed-single-cell-updates-v02-release-contract)). The agent submits `.zorn` source; the supervisor verifies and builds it in a bubblewrap sandbox; capability requests wait for the operator.

Prerequisites: x86-64 Linux/glibc, a subordinate UID/GID range for your account, `newuidmap`/`newgidmap`, unprivileged user namespaces, util-linux ≥ 2.39, bubblewrap, `cc`, Python 3.9+ and a home directory closed to other users. Run as the unprivileged operator; see the [preflight and setup](examples/managed-counter/README.md#prerequisites).

```sh
make build-compiler
examples/managed-counter/run.sh
```

The demo gives the supervisor one end of a socket pair and the agent the other. The agent live-migrates a counter; the operator denies one capability request and approves another. The demo then recovers a checkpoint and looks up a receipt after a lost reply. For example, with the agent's stream on fd 3:

```sh
printf '{}' | zorn --json managed --fd 3 inspect          # commit_id, ir_hash, state_type_hash, granted
printf '{}' | zorn --json managed --fd 3 source           # canonical text of that generation
zorn --json managed --fd 3 verify < verify.json           # {"base_commit","base_ir_hash","source"}
zorn --json managed --fd 3 submit < submit.json           # + "nonce": committed, or pending for the operator
printf '{"proposal_id":"%s"}' "$id" | zorn --json managed --fd 3 proposal
```

and the operator's is `zorn --json operator --socket "$RUNTIME/operator.sock" review|approve|deny` with `{"proposal_id": …}` on stdin. The [managed counter runbook](examples/managed-counter/README.md) documents the setup, receipts after an uncertain result, restart and parked-fault recovery, limits and unsupported surfaces; the [agent skill](skill/zorn/SKILL.md) covers both modes.

---

## Architecture & Implementation Stack (v0.1)

- **Compiler, verifier & CLI (`compiler/`):** Rust workspace (`zorn-syntax`, `zorn-ir`, `zorn-check`, `zorn-codegen-c`, `zorn-cli`). A [language server prototype](compiler/crates/zorn-cli/LSP.md) provides editor diagnostics and navigation for local projects.
- **Runtime (`runtime/`):** pure C17, zero dependencies: allocation domains, generational arenas, the trap guard with safepoints and a deadline watchdog, a reflective state walker (JSON, paths, clone, checkpoints), the swap state machine with probation and parking, a Unix-socket control plane, and a durable generation store.
- **Code generation:** deterministic, UB-free C17 compiled by the system `cc` into a content-addressed Cell Bundle; every layout is proven with `_Static_assert`. C17 remains the v0.3 backend. [Admission criteria for an alternative](DESIGN.md#102-choosing-what-follows).

---

## Repository Guide

- **[DESIGN.md](DESIGN.md)** — the authoritative architecture and language canon. Read this first. Section 11 lists what revision 2 changed and why.
- **[AGENTS.md](AGENTS.md)** — hard invariants and the `agenticket` workflow for agents building `zorn`.
- **[research/](research/README.md)** — local copies of the foundational papers, with an adoption/rejection map.
- **[.tickets/](.tickets/)** — the backlog, managed with `agenticket`.

---

## Active post-1.0 backlog

All 35 `linux-1.0` release tasks below are complete. **Every open ticket in `.tickets/` is concrete, ready-to-implement work** (gated only by `depends_on`). List or claim ready work directly without release-tag filters:

```sh
agenticket list --available --json
agenticket claim --next --by "$AGENT_NAME" --ttl 45m --json
```

Filter by `--type bug`, `--type improvement`, `--type task`, or `--tag benchmark` only when focusing on a specific area. Unscheduled language/design ideas belong in [`DESIGN.md` §10.7](DESIGN.md#107-unscheduled-language--authoring-ideas), not as open tickets.

## Linux language 1.0 implementation queue

All 35 release tasks for `linux-1.0` are **complete** (historical queue). Inspect them with `agenticket list --all --type task --tag linux-1.0 --json`.

| Milestone | Executable acceptance |
|---|---|
| Local programming | [Install](.tickets/tk-e51804.md), [write a word counter](.tickets/tk-990623.md) and [edit interactively](.tickets/tk-0d4ad9.md). |
| Applications | [Serve requests while changing the handler](.tickets/tk-dd9165.md) and [change a playable game without resetting it](.tickets/tk-544f6c.md). |
| Editing and recovery | [Generate checked declarations](.tickets/tk-df4f0f.md) and [correct a failed job in the running program](.tickets/tk-037869.md). |
| Release | [Measure application performance](.tickets/tk-11ee88.md), [meet the budgets](.tickets/tk-01c8e4.md) and [qualify the installable language](.tickets/tk-64cf92.md). |

All release tasks above are complete. `sh tests/e2e/linux-language/release.sh` reruns the qualification; the [record](tests/verification/README.md#linux-language-10-release--qualified) names the tested revision, the tools, every gate, the budgets and the limits. All tasks and their acceptance criteria are in the [ticket index](TICKETS.md). The following queues record earlier releases.

## v0.6 implementation queue

**Goal:** recover an acknowledged patch, approval and checkpoint after booting Linux again on the same ext4 store. An uncertain reply must not apply a same-source repair twice. [Contract: DESIGN.md §10.5](DESIGN.md#105-v06-disk-backed-cold-restart). No new language feature, storage format or privilege.

| Work | Prerequisite |
|---|---|
| [Complete the post-v0.5 handoff rerun under two real UIDs](.tickets/tk-235579.md) | Audit handoff; requires a normal operator session |
| [Boot a disposable Linux guest with a persistent ext4 disk and two UIDs](.tickets/tk-c208da.md) | Audit handoff |
| [Write the independent expected-state and receipt oracle](.tickets/tk-928ed1.md) | Audit handoff |
| [Prove orderly shutdown and cold reopen](.tickets/tk-dced2b.md) | Guest + oracle |
| [Prove recovery after an external guest stop, including a lost reply](.tickets/tk-28459a.md) | Guest + oracle |
| [Cut the guest after an acknowledged operator approval](.tickets/tk-80a49a.md) (review finding: the third cut point of tk-28459a) | Guest + oracle |
| [Qualify one integrated candidate, or record no-go](.tickets/tk-b5c45f.md) | Both guest proofs + two-UID rerun |

All 7 release tasks above are complete. The [qualification record](tests/verification/README.md#v060-release--qualified) names the tested revision, the guest image, both disks' identities, every boot ID and the limits.

## v0.5 implementation queue

**Goal:** refuse to prepare a full-source edit from a stale project and preserve the exact commit of the saved live source. `prepare` emits the existing managed `verify` or `submit` params locally; it neither submits them nor grants capabilities. [Contract: DESIGN.md §10.4](DESIGN.md#104-v05-exact-base-managed-handoff).

| Work | Prerequisites |
|---|---|
| [Validate the saved reply against the pristine workspace](.tickets/tk-aeb065.md) | None |
| [Freeze an independent offline handoff oracle](.tickets/tk-131d25.md) | None |
| [Implement `prepare` using the ordinary checked patch](.tickets/tk-9d3d84.md) | Base check + oracle |
| [Prove the handoff under two UIDs and publish the runbook](.tickets/tk-ac2246.md) | `prepare` |
| [Qualify one v0.5.0 candidate, or record no-go](.tickets/tk-b2da4a.md) | Two-UID handoff proof + [post-v0.4 resize recovery check](.tickets/tk-849a13.md) |

All 5 release tasks above are complete. The [qualification record](tests/verification/README.md#v050-release--qualified) names the tested revision, both host profiles, the receipt lineage of the live handoff and the limits.

## v0.4 implementation queue

**Goal:** make the FIFO's array declaration its only capacity literal. An author can then grow a live four-slot queue to eight without editing its initializer, invariants, index arithmetic and old-state modulus separately. [Language, IR and compatibility contract: DESIGN.md §10.3](DESIGN.md#103-v04-fixed-array-extents). No new runtime or managed protocol version.

| Work | Prerequisites |
|---|---|
| [Freeze the v0.3 FIFO and old-writer checkpoint control](.tickets/tk-3d5f50.md) | None |
| [Read `.len` from a checked fixed-array place](.tickets/tk-a72367.md) | None |
| [Inherit a concrete expected array extent in `[e; _]`](.tickets/tk-889cf2.md) | None |
| [Publish the single-extent FIFO and its independent resize oracle](.tickets/tk-28a925.md) | Both language forms |
| [Prove standalone upgrade, resize, rollback and restart](.tickets/tk-9e0f82.md) | Old-writer control + new FIFO |
| [Prove the source-only transition under two real UIDs](.tickets/tk-272fbd.md) | Old-writer control + new FIFO |
| [Qualify one integrated v0.4.0 candidate, or record no-go](.tickets/tk-fbc78e.md) | Both live proofs |

All 7 release tasks above are complete. The [qualification record](tests/verification/README.md#v040-release--qualified) names the tested revision, both host profiles, the four-/eight-slot identities and the limits.

## v0.3 implementation queue

**Release goal:** an author can keep state types, operations and a cell in separate files, get diagnostics in the file to change, and turn an edit into an ordinary patch without a privileged connection. The running program and its hashes must match the single-file equivalent. This is one program with one namespace, not a package system. [Exact format, CLI and trust boundary](DESIGN.md#101-v03-reproducible-multi-file-programs).

| Work | Prerequisites |
|---|---|
| [Read bounded, explicit project inputs](.tickets/tk-32da62.md) | Ready independently |
| [Compose declarations, comments and spans](.tickets/tk-d2c6db.md) | Ready independently |
| [Write a real FIFO application and independent single-file oracle](.tickets/tk-9a6034.md) | Ready independently |
| [Integrate `pack` and full-program CLI inputs](.tickets/tk-6e1188.md) | Reader + composition |
| [Derive and verify an ordinary patch with offline `diff`](.tickets/tk-c04512.md) | CLI integration |
| [Prove standalone live edits, migration and restart](.tickets/tk-db3d4f.md) | CLI integration + FIFO oracle |
| [Prove source-only editing and approval under two real UIDs](.tickets/tk-d25122.md) | Offline diff + FIFO oracle |
| [Decide v0.3.0 qualification on the integrated revision](.tickets/tk-923848.md) | Both live proofs |

All 8 release tasks above are complete. The [qualification record](tests/verification/README.md#v030-release--qualified) names the tested revision, both host profiles, the project/single-file identities and the limits.

The FIFO exposed a repeated capacity bound, so the [next release](#v04-implementation-queue) addresses fixed arrays. At that release, payload enums and an alternate backend were [unscheduled](DESIGN.md#102-choosing-what-follows); local CLI timings are not managed patch latency or proof of a faster backend.

## v0.2 implementation queue

**Release goal:** an agent under a different Unix identity reads, verifies and live-patches one cell using source alone. Only the operator can grant extra capabilities. A lost reply or host crash must not apply a repair twice. [Contract: DESIGN.md §8.5.1](DESIGN.md#851-managed-single-cell-updates-v02-release-contract) · [Qualified v0.1 starting point](tests/verification/README.md#integrated-v01-handoff-to-v02)

All 14 release tasks below are complete. The [qualification record](tests/verification/README.md) names the tested tree, both managed host profiles, retained standalone behavior and platform limits.

| Phase | Deliverables (links are implementation tickets) |
|---|---|
| S0 — start independently | [Managed wire protocol and proposal identity](.tickets/tk-f12c03.md) · [Inherited private host channel](.tickets/tk-fe4fe6.md) · [Executable approval/crash model](.tickets/tk-b416bf.md) |
| S1 — consumes the wire contract | [Source verifier/build worker](.tickets/tk-34b36b.md) · [Durable proposal ledger](.tickets/tk-311f07.md) · [Agent and operator CLI](.tickets/tk-0ddeef.md) |
| S2 — bounded execution | [Private host lifecycle and store bootstrap](.tickets/tk-3b0a05.md) · [Isolated build jobs](.tickets/tk-ccd1a2.md) |
| S3 — first working path | [One supervisor: read, verify and commit a source patch](.tickets/tk-e8b7d7.md) |
| S4 — operator authority | [Scoped approval, denial and durable grants](.tickets/tk-718612.md) |
| S5 — recovery and use | [Lost-reply reconciliation and restart](.tickets/tk-160b7e.md) · [Two-principal runnable demo and guide](.tickets/tk-cce88b.md) |
| S6 — prove the boundary | [Production, distinct-UID end-to-end proofs](.tickets/tk-76f647.md) |
| S7 — release decision | [Integrated qualification and latency evidence](.tickets/tk-f2c1f7.md) |

*Historical v0.2 note:* The nine early [unscheduled sketches](DESIGN.md#10-linux-language-roadmap) were archived as `cancelled` under `--tag idea-archive` (`agenticket list --all --type idea --tag idea-archive --json`). Going forward, unscheduled ideas live in [`DESIGN.md` §10.7](DESIGN.md#107-unscheduled-language--authoring-ideas) rather than `.tickets/`, so every open ticket is directly actionable work.

## Prototype v0.1 roadmap (historical)

Three design decisions affect the v0.1 implementation sequence. The stack contract precedes the P0 ABI. Durable transition identity feeds the host commit interface. Checkpoint encoding feeds the store. Each ticket contains a concrete failure case and acceptance criteria. [Native stack bounds](.tickets/tk-db5d5d.md) · [Durable transitions](.tickets/tk-246e7e.md) · [Checkpoint format](.tickets/tk-2f79e7.md)

The prototype accepts native bundles from a trusted local client. The supervised release moves verification to the operator’s side of that boundary. Desktop providers and window migration demos remain [unversioned ideas](.tickets/tk-955a52.md).

The following phases record the historical implementation sequence for v0.1.

| Phase | Ticket | Scope |
|---|---|---|
| **P0** | `tk-c9575b` | Workspace, build system, the complete ABI header, shared diagnostic type |
| **P1** | `tk-8db467` | `zorn-syntax`: lexer, parser, AST with comments, canonical formatter |
| | `tk-2c263f` | Runtime: allocation domains and generational arena |
| | `tk-5deedf` | Runtime: trap guard, safepoints, deadline watchdog, signal backstop |
| | `tk-6e139b` | Runtime: base platform providers, import resolver, platform manifest |
| | `tk-1f0411` | Conformance corpus — the executable language specification |
| **P2** | `tk-032412` | `zorn-ir`: typed IR, canonical hashing, layouts, manifest, source rendering |
| | `tk-22f831` | Runtime: JSON and the reflective state walker |
| **P3** | `tk-ef54da` | `zorn-check`: types, ownership, borrows, capabilities, platform check |
| | `tk-9d3982` | Runtime: host core — swap state machine, parking, history, rollback |
| **P4** | `tk-2192cf` | Patch verifier: merge, base anchor, grants, migration planning |
| | `tk-b077e4` | Code generator core: UB-free C17, layout proofs, reflection tables, bundles |
| | `tk-8274c3` | Runtime: NDJSON socket server and the `zorn-host` binary |
| **P5** | `tk-c935fa` | Migration lowering and patch bundles |
| **P6** | `tk-be4cdb` | The `zorn` CLI and the E2E test runner |
| **P7** | `tk-3398c4` | Typed live REPL: `eval`, `exec`, `call` |
| | `tk-9abf8f` | Durable generation store, checkpoints, lineage replay |
| | `tk-f05768` | `zorn apply`: derive the patch from an edited full source |
| **P8** | `tk-a42307` | End-to-end proofs, living demos, agent skill |
| | `tk-fe5ae0` | Benchmarks: steady-state overhead, patch latency, snapshot cost |
