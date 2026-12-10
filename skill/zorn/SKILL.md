---
name: zorn
description: Write Zorn programs and patch running instances in place without losing state. Use `zorn doc` for syntax and APIs.
---

# Operate a live cell

Use `--json`: read `result` on success and `error.code`, `error.details`, and `diagnostics` on failure. Work only on authorized cells. `zorn --json help` lists every command with its usage; you never need the compiler's source code to drive the CLI.

**Pick the mode from what you were given, never the other way round.**

- You were handed a **descriptor** (e.g. fd 3) for one cell: you are a **managed agent**. Use only `zorn --json managed --fd FD METHOD` ([managed mode](#managed-mode-one-delegated-stream)). Do not look for sockets, runtime directories or a host; there is no fallback.
- You run as the operator with the operator's own socket directory: the **standalone** v0.1 interface ([standalone mode](#standalone-mode-trusted-operator-tools)). Its clients are fully trusted and submit native code; it is never handed to an agent.

**Preserve the user's running instance and its state from first launch.** If a test requires interrupting that session or discarding its state, run it on an isolated second instance of the same revision instead. If that is not possible, report the test as unrun.

- **Standalone:** Use the saved launch socket, or match the project in `zorn --json list`; ask if ambiguous. Read `zorn --json source TARGET` and save its `result.ir_hash`. Compare it with `zorn --json check PROJECT` **before** editing; reconcile any difference. Edit the verified project sources, then use `zorn --json apply TARGET PROJECT --base HASH` on that same socket. Alternatively patch live first, then carry the accepted edit into the original project files without flattening the project or overwriting other edits.
- **Managed:** Use only the delegated `source` → `verify` → `submit` path below. A pending proposal is not live. If you have no writable project, return the accepted source change to its owner instead of claiming files were saved.
- **Done means live and saved:** Confirm the new generation on the same target and observe the requested effect (the next frame for a visual change). Keep the accepted behavior in the project for its next launch. A temporary `exec` edit is not a permanent source change. If a patch is rejected, fix the diagnostic or supply a migration; do not restart to bypass it.
- **Native changes:** Keep the existing instance. On a standalone host, `inspect --brief` reports `result.native_adapter_patch: true` when it supports replacing the adapter. Record the generation as well as the IR hash before editing. After reviewing the native sources and libraries with the operator's authorization, use `zorn --json apply TARGET PROJECT --base HASH --base-generation GEN --allow-native`. This installs the verified code and bindings together, including binding-only changes. Confirm the new operation works on the existing resources. An ordinary patch does not install native bindings. If the host cannot safely replace its adapter, leave the app running and ask before restarting.

**Design for edits you did not anticipate.** Before first launch, ask which application decisions would require a restart to change, and why. Keep those decisions in verified functions and persistent data in typed cell state. Not everything belongs in `step`: any verified helper or entry can be patched for its next invocation. Expose operations through the native adapter rather than baking application behavior into it. If `init` creates a resource that embodies such a decision, give the running app a way to prepare a replacement, keep the old one on failure, and switch on success. Patching `init` does not rerun it.

Demonstrate the boundary by changing an implementation that was not selected at launch, not merely a parameter. Check the effect on the same instance and check that unrelated state survived. Distinguish a state edit (`exec` in standalone mode) from a layout change (`migrate` constructs new state). Neither promises a stable memory address. Edits take effect between stateful invocations, including while the cell is paused there, not inside a blocked call or an active stack frame.

## Look up the language with `zorn doc`

Before writing or changing Zorn code, look it up instead of guessing syntax. The guide is compiled into the CLI, answers from any directory, and every example in it is checked against this toolchain.

```sh
zorn doc                           # the whole guide: every topic with rules and checked examples
zorn doc let                       # one topic; common terms work too (variable, loop, borrow, ffi)
zorn doc examples for              # a topic's examples with the commands that reproduce them
zorn doc types                     # every type: size, range, ownership and restrictions
zorn doc functions seq_            # built-ins, standard library and platform imports by name
zorn doc pointer                   # what to use instead of a pointer
zorn doc cell                      # a live cell, and when to choose one over a one-shot program
zorn --json doc functions println  # the same as JSON: result.entries[].forms[].signature
```

`zorn doc project` shows the manifests; `zorn doc native` and `zorn doc callback` cover C libraries through header-backed bindings without authoring C. A minimal application with a native library:

```json
{"format":"zorn.project/v3","sources":["main.zorn"],"native":{"sources":["bindings.zorn"],"libraries":["SDL3"]}}
```

`header("SDL3/SDL.h");` in `bindings.zorn` names the C header the bindings are compiled against; `native.libraries` names the library to link (`-lSDL3`). An unknown word exits 2 with the nearest topics in `error.details.suggestions` and commands to try in `error.details.commands`. A diagnostic's `doc` member, and `zorn explain CODE`, name the topic that explains it.

## This skill and its toolchain

`make install PREFIX=…` installs this file with the toolchain, at `PREFIX/share/zorn/skill/zorn/SKILL.md` beside `PREFIX/bin/zorn`; the copy matches the CLI it was installed with. The installed CLI prints its own prefix: `$(dirname "$(command -v zorn)")/../share/zorn/skill/zorn/SKILL.md` is the matching skill.

Registration with an agent is opt-in. For Claude Code, install with `SKILLS_DIR="$HOME/.claude/skills"`: the installer adds one symbolic link, `SKILLS_DIR/zorn`, to the installed skill directory, so a reinstall updates it. It refuses, before writing anything, when `SKILLS_DIR/zorn` already exists and is not that link: rename your own skill first. `make uninstall PREFIX=…` removes the link only while it still points at that prefix. Any agent that loads `SKILL.md` directories from a folder can use the same `SKILLS_DIR` mechanism.

The toolchain also installs the standard library sources under `PREFIX/share/zorn/stdlib`; `zorn doc map` shows the command that copies a library into a project. References to `DESIGN.md`, `README.md` and `examples/` point into the Zorn source repository; the installed toolchain does not ship them, and nothing below requires them.

## Managed mode: one delegated stream

The operator runs `zornd` for one cell and gave you the other end of a connected stream; your process has a different Unix UID and no access to the operator's files, socket or store (the source repository's `DESIGN.md` §8.5.1). Each command reads **one** params object from stdin. The repository's managed counter runbook (`examples/managed-counter/run.sh`) runs this end to end with two real UIDs.

| Method | stdin | Result |
|---|---|---|
| `inspect` | `{}` | `status` (`starting`, `ready`, `recovering`, `crash_loop`), `host_status`, `last_fault`, `restored_tick`, `skipped_exec`, `commit_id`, `ir_hash`, `state_type_hash`, `granted` |
| `source` | `{}` | canonical `text`, `ir_hash`, `commit_id` of one published generation |
| `state` | `{}` or `{"path":…,"offset":…,"limit":…,"depth":…}` | projected state; page large values |
| `verify` | `{"base_commit":N,"base_ir_hash":H,"source":TEXT}` | candidate `ir_hash`, sorted `added_caps`; no build, no mutation |
| `submit` | as `verify` plus `"nonce":` 32 lowercase hex | a receipt: `committed` (`commit_id`, `generation`), `pending`, `dispatching`, `denied`, `failed`, `not_committed` |
| `proposal` | `{"proposal_id":ID}` | the latest receipt for that ID |

```sh
printf '{}' | zorn --json managed --fd 3 inspect > head.json
printf '{}' | zorn --json managed --fd 3 source > base.json     # edit result.text, or write a patch
zorn --json managed --fd 3 verify < verify.json                 # {base_commit, base_ir_hash, source}
zorn --json managed --fd 3 submit < submit.json > receipt.json  # same + nonce; keep submit.json
```

**Stay inside the stream.** The descriptor is your whole authority:

- Use only `inspect`, `source`, `state`, `verify`, `submit` and `proposal`. You have no `resume`, `exec`, `tick`, `eval`, `rollback`, `apply`, `run`, `list` or `--socket-dir`, and no standalone fallback when a call fails.
- Do not search for, print or forward paths, descriptors, sockets, environment variables, keys or other credentials, in files, patches, proposal reasons or messages to anyone. Report results as receipts, hashes, commit numbers and diagnostics.
- Ask for authority only through `submit`: a non-empty `added_caps` becomes a `pending` proposal that the operator approves or denies. Never declare capabilities a change does not need, never resubmit a denied request, and never ask the operator to install your source through their own standalone tools.
- Probation is fixed by the supervisor (one checked step, rollback on a trap or invariant failure). There is no parameter to skip it and no other route for your code; a rolled-back submission is an answer to fix, not to work around.

Rules for a correct submission:

- **Anchor** `base #ir_hash`, `base_commit` and `base_ir_hash` to one published generation. `source` returns the text and both base fields; get `state_type_hash` for `migrate` from `inspect` with the same `commit_id` and `ir_hash`. If either changed, fetch the source again. Never just swap the hash: a same-IR repair still advances the commit.
- **Check the unedited workspace**, not just the `diff` base. Before editing a local project, compare its `check --json` `result.ir_hash` to the saved `source` hash. On mismatch reconcile the pristine project first. Otherwise a valid patch can revert another author's edit while carrying the correct live commit and hash.
- **Prepared params (v0.5.0 handoff).** `zorn prepare REPLY.json PRISTINE EDITED [--nonce HEX]` turns the saved `source --json` reply, the unedited project copy the edit started from and the edited project into exactly the `verify` params, or with `--nonce` the `submit` params. It runs offline and never creates a nonce. Exit 1 `E_PATCH_STALE_BASE` means your unedited copy is not the saved live program: reconcile before editing again. A local success does not mean the base is current; only `verify`/`submit` decide that. The repository's `examples/work-queue/README.md` has the runbook.
- **Verify first.** For submission, add only a fresh nonce to the saved verify params; do not derive the patch again from a mutable workspace. Empty `added_caps`: `submit` dispatches and returns the final receipt. Otherwise `pending` means **not installed**: give the operator the `proposal_id`, capabilities and reason, then poll `proposal`. `denied` (`E_CAP_NOT_GRANTED`) is the operator's decision; do not resubmit it. Only one request may wait for approval (`E_CELL_BUSY` for another).
- **Stale base** (`E_PATCH_STALE_BASE` from `verify` or `submit`, exit 4): someone else committed first, and nothing of yours was installed. Reconcile instead of retrying:
  1. Fetch `source` (and `inspect`) again; save the new reply as the new base.
  2. Compare the new text with the old base text; keep the other author's change and reapply your intent on top of the new text, not your old edited file.
  3. Run `verify` with the new `base_commit` and `base_ir_hash`, then `submit` with a **fresh** nonce. If their change contradicts yours, stop and report both instead of overwriting it.
- **Exit codes:** `0` valid result including `pending`; `1` compiler diagnostics; `2` usage; `3` transport or untrustworthy reply, **outcome unknown**; `4` refused, denied, stale, busy or rolled back.
- **Uncertain result (exit 3):** for a submitted patch or decision, query `error.details.proposal_id` with `proposal`. The supervisor can report an uncertain journal sync even if your own stream is intact. Get a fresh channel if it closed. `unknown_proposal`: resend the **identical** params (same nonce); never retry with a fresh nonce. `pending`/`dispatching`: poll. A terminal receipt is the answer. If the preliminary `inspect` failed, the CLI did not send `submit`.
- **Busy or recovering** (`E_CELL_BUSY`, `details.status`): nothing was dispatched; wait and `inspect`.
- **After a restart** `inspect` shows `restored_tick` and `skipped_exec`: state resumes from the last checkpoint, not the last tick. Committed generations and grants remain.
- **Parked fault:** `host_status: "parked"` with `last_fault`; state stays readable. Recover with a **source repair** (a code fix and/or a `migrate` that rewrites the bad state, `return S { field: v, ..old };`) submitted like any patch; it runs one probation step and, if that passes, the cell runs again. If it is still parked, ask the operator for an invariant-checked `resume`.

## Standalone mode: trusted operator tools

The prototype trusts same-user control clients to submit native bundles.

### Write a standalone application against a C library

You do not need to author C. In a `zorn.project/v3` manifest, put application `.zorn` files in `sources` and the trusted binding `.zorn` files in `native.sources`. `native.libraries` contains linker names, not paths (`["sqlite3"]` links `-lsqlite3`). Use `zorn check app.zornproj`, then `zorn run app.zornproj --allow-native` after reviewing the bindings and libraries. This is not a managed-agent operation.

Declare imports in the application as `extern "C" fn … caps [native] -> …;`. In a binding file, use `header("library.h");` for the real C types, macros and functions. For example, with `header("stdlib.h");`, a binding `fn remainder(a: i32, b: i32) -> i32 { let qr: div_t = div(a, b); return qr.rem; }` reads a struct returned by value (call only for valid C division inputs). For native records or unions use a typed local initialized with `c_zero()`, access nested fields with `.`, and use `c_addr(local)` for C output pointers. `c_null()` is a native null pointer. An opaque `Handle<T>` can cross into application state; a raw pointer or native record containing one cannot. `in str` and byte buffers are length-delimited; don't let C retain borrowed storage.

Use `ctype("TimeSpec", "struct timespec");` to name a header type that has no C typedef. For an `in str` parameter, `c_cstr(s)` makes a call-scoped NUL-terminated copy. Check for `c_null()` (embedded NUL or allocation failure); do not store the pointer in the library. A literal in a trusted binding is already a C string.

If C retains a callback, use a stable binding entry. `callback("dispatch_poll", "poll", "fn()->i32", 1);` routes to the current verified pure `fn poll() -> i32` and returns the explicit failure value `1` when dispatch fails. An ordinary binding function can adapt the library's argument types before calling `dispatch_poll()`. Patch `poll` in verified source; a joint adapter patch is not a way to rewrite a callback pointer already held by C.

### Keep the target from the launch

A `<target>` is a cell name, `<name>-<pid>`, a pid or a socket path. Names are not unique: two launches of one program both run a cell called, say, `game`. **Address the process you launched by the `socket` from its own launch reply** (`zorn --json run … --detach`): an explicit socket path names exactly one process and needs no runtime-directory variable, so a new shell or a default `ZORN_RUNTIME_DIR` cannot redirect it. The reply's `id` (`<name>-<pid>`) also works in a shell with the same runtime directory. Save the whole reply; do not take the target from `list`, and do not use the reply's `ir_hash` as a patch base later, since the program may have changed since the launch.

If you did not launch the process, `zorn --json list` shows each `id`, `pid`, `socket`, `project_dir` and `started_at`; ask the operator which one is meant when that does not settle it. A bare name that matches several processes is refused with exit 3 `E_TARGET_AMBIGUOUS`, its `details.candidates` listed, and nothing is changed on any of them. Pick a candidate only when you know it is yours, never by order.

### Inspect, edit, verify

The examples below need `$zorn` (the `zorn` CLI), a private work directory `$work`, the JSON helper `field` and `$started`, the saved launch reply of a paused `counter` (the repository's `examples/counter/counter.zorn`, started with `--paused --detach --json` at count 41). The first block of the repository README's Quickstart sets all four.

<!-- guide: live-edit -->
```sh
cell=$(printf '%s\n' "$started" | field socket) # the process this launch started
"$zorn" list --json
"$zorn" inspect "$cell" --brief --json
"$zorn" source "$cell" --json > "$work/base.json"
"$zorn" eval "$cell" 'state.count * 2' --json
base=$(field ir_hash < "$work/base.json")
field text < "$work/base.json" | sed 's/s\.count + s\.step_size/s.count + 2/' > "$work/edited.zorn"
"$zorn" apply "$cell" "$work/edited.zorn" --base "$base" --dry-run --emit-patch "$work/review.zorn" --json
"$zorn" verify "$cell" "$work/review.zorn" --json
"$zorn" patch "$cell" "$work/review.zorn" --probation-ticks 0 --json
"$zorn" state "$cell" --path count --json # still 41: no probation step ran
```

In normal operation, review the edit and use `apply` without `--dry-run`, or write a patch and use `verify` then `patch` as above. Anchor full-source edits to the `ir_hash` from the exact `source` reply you edited, never a hash from the launch or an older `inspect`. Anchor handwritten patches to that hash in `base #HASH`. If it goes stale (`E_PATCH_STALE_BASE`), reread the live source and reconcile the edits; don't just replace the hash. For a layout change, `migrate` names the running **old type's** `type_hash`, not the program hash; `..old` derives matching fields without modifying the old state. Keep normal probation enabled unless deliberately single-stepping a test.

A patch file is not a whole program (a program is refused with `E_FILE_KIND`). It names the cell and its base and holds only the definitions it changes. The patch that `apply` emitted above has this form:

```text
patch counter base #f943980d {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + 2;
    }
}
```

`counter` is the name in the program's `cell` declaration and `#f943980d` is the `ir_hash` (or a prefix of at least 8 hex digits) of the `source` reply you edited. Copy each changed `struct`, `enum`, `fn` or `extern` complete, signature included: a definition with an existing name replaces it, a new name is added, and `remove fn name;` deletes one. Leave unchanged definitions out.

Repeat `in` and `inout` at calls. Borrows cannot escape, and an exclusive `inout` cannot overlap another borrow. An owned place used as a value needs `move`; the old binding is then unusable. There are no implicit conversions: use `cast<T>` when checked conversion is intended. Integer overflow traps; use `wrapping_*` only for intentional wraparound. `caps` is a declaration, not a grant. `extern` must match the platform manifest; widening the host grant set requires explicit operator approval.

### State edits and source changes

They change different things; pick by what should change:

| Change | Command | Code / `ir_hash` | Takes effect |
|---|---|---|---|
| a value in the running state | `exec TARGET 'state.f = v;'` (a verified, invariant-checked transaction) | unchanged | immediately in state; output only when the program next acts on it |
| the program | `apply` (full source) or `verify` + `patch` (patch file) | new generation, new hash | from the next step; probation steps run first |
| a field's type or the layout | a patch with `migrate` | new state type hash | at the swap, built from the old state |
| host tick interval | `zorn --json configure TARGET --tick-ms 8` | unchanged | next periodic deadline; does not resume a paused cell |

A state edit does not rerun anything. If the program only draws, plays or sends when its state says so, set that too, and remember that a paused cell runs no step until `tick` or `resume`. For example, the repository's grid-runner game (`examples/grid-runner/game.zorn`) presents a frame only while `dirty` is true: moving the player alone leaves the old frame on screen, and setting `dirty` redraws it on the next step.

<!-- guide: state-edit -->
```sh
"$zorn" exec "$cell" 'state.player.x = 3;' --json # state only: the window keeps the old frame
"$zorn" state "$cell" --path dirty --json         # false: nothing asks for a redraw
```

<!-- guide: redraw -->
```sh
"$zorn" exec "$cell" 'state.dirty = true;' --json # the next step presents the new position
```

A source change, by contrast, keeps the state and changes behaviour from the next step on: the grid runner's speed patch keeps the player and score and makes each later key press move two squares.

### Edit what you see: observation-guided edits

Use this when the request names something on screen ("make the left red sprite blue") and the application's frontend links `zorn_cli::observation_edit` with an opted-in frame view (DESIGN.md §8.8.2). The CLI has no frame evidence, so `zorn query` cannot answer visual questions. A frontend that exposes the resolver accepts JSON requests; you never need a file, line or object ID.

1. **Find the code you might change.** Use `zorn query TARGET context NAME --json`, or `symbols`/`calls`/`snippet`, with the live `ir_hash`. Do not fetch the whole program to read one function.
2. **Locate.** Send `{schema: "zorn.observation-edit/v1", base, frame, select: {role, region?, color?, at?, object?}}`. `role` is a property channel such as `fill_color`, `region` is `left`/`right`/`top`/`bottom` or a framebuffer rectangle, and `color` is the color the renderer drew (`#rrggbb`). Take `base` and `frame` from the frontend's current observation.
3. **Read the result before editing.** `status: "ok"` names one `target` and its `scope`. For `instance` and `shared_asset` it also gives the place, type and value in `current`. For `producer` it gives the function's canonical declaration in `source`. `affected` lists every visible object the change would reach. `ambiguous` lists `candidates`: narrow the request (add `color`, a smaller `region` or an explicit `object`). Never pick one yourself. `no_match` with `reason` `object_not_live` or `owner_changed` means the frame is out of date: get a new frame. `unsupported` means this owner cannot be edited this way. A locate never changes anything.
4. **Pick the scope the user asked for.** "This sprite" is `instance`. "Every sprite with this material" is `shared_asset`. "The rule that colors them" is `producer`. Send the same request with `scope`, the returned `guard` and a `change`. Use `{value}` for a state scope, or `{patch}` with a complete patch for a producer. A scope that differs from the located owner is `E_EDIT_SCOPE_MISMATCH`, so a request about one instance cannot recolor a shared material. A producer patch must change exactly that function. It may add helper functions.
5. **Know what changed.** A state edit (`persistence: "state"`, `source_changed: false`) is a verified `exec`: it changes the live state, which is durable only with a store, and it leaves the project source unchanged. The application shows it on its next frame. A producer edit (`persistence: "code"`) commits a new generation, which your workspace files do not contain yet: update them from `zorn source`. Managed hosts accept only source proposals: `E_EDIT_UNSUPPORTED` with `details.proposal` gives the patch for the managed path.

Refusals make no change. `E_NAVIGATION_STALE_BASE` means the program changed, and `E_NAVIGATION_STALE_SELECTION` (`frame`, `object` or `owner`) means the frame, the object's lifetime or the owner's value no longer matches. A deleted object whose slot was reused counts as a different object. Locate again from a fresh frame. Do not resend the old guard.

### Diagnose and repair a fault

Use `pause`, `tick`, and `eval` to single-step. Here we deliberately put the paused counter into a state that will overflow on the next step. Do not induce a fault on a real service.

<!-- guide: park -->
```sh
"$zorn" pause "$cell" --json
"$zorn" tick "$cell" 1 --json
"$zorn" eval "$cell" state.count --json # 43
"$zorn" exec "$cell" 'state.count = 9223372036854775807;' --json
rc=0
"$zorn" tick "$cell" 1 --json > "$work/fault.json" || rc=$?
test "$rc" -eq 4
cat "$work/fault.json"
parked=$("$zorn" inspect "$cell" --brief --json)
printf '%s\n' "$parked"
"$zorn" explain TRAP_INT_OVERFLOW --json
"$zorn" state "$cell" --path count --json
```

A steady-state trap parks the cell without undoing writes it already made. A failed `tick` is not transactional either: `error.details.ticks_run` counts the steps that completed before the failing one, and `error.details.fault.tick` is the live tick afterwards (a trapped or timed-out step does not advance it; a step that fails a `--check-invariants` check does, with `E_INVARIANT_VIOLATION`). Inspect the state before running more steps; never resubmit the batch as a retry. Read `last_fault.trap`, `function`, `line`, `column`, and `expr` against the canonical source; an invariant fault names the invariant instead. If a running step will not return, `interrupt` requests a park at a safepoint. For bad state, repair it transactionally with `exec`, then `resume` (which checks invariants). For bad code, a successful fixing patch resumes a parked cell. If state is structurally invalid after a native fault, restore a retained snapshot or restart from a valid checkpoint instead of trying to edit that state.

<!-- guide: repair -->
```sh
"$zorn" exec "$cell" 'state.count = 41;' --json
resumed=$("$zorn" resume "$cell" --json)
printf '%s\n' "$resumed"
```

Default rollback restores older code on the current state; a different layout yields `E_ROLLBACK_NEEDS_MIGRATION`. Explicit snapshot rollback restores earlier code **and** state and reports discarded ticks. The repository README's Quickstart exercises both modes and restarting by name with `--store` and `--restore`. Checkpointed state is recoverable; later ordinary steps and `exec` edits are not replayed.

| Exit | Meaning |
|---|---|
| `0` | Success. |
| `1` | Static verification or compilation failed; no mutation was submitted. |
| `2` | Command usage error. |
| `3` | Target, I/O, or transport failure, including `E_TARGET_NOT_FOUND` and `E_TARGET_AMBIGUOUS`; after a lost reply check `inspect` and `history` before retrying. |
| `4` | The host refused the request or reported a fault; inspect the details for rollback, restored state, or parking. Only a failed `tick` keeps earlier effects: see `details.ticks_run`. |
