# `zorn` — Agent & Swarm Instructions

`zorn` is a statically verified, zero-GC, agent-native systems language for living software:
- **Compiler, Verifier & CLI (`compiler/`)**: Rust Cargo workspace (`zorn-syntax`, `zorn-ir`, `zorn-check`, `zorn-codegen-c`, `zorn-cli`).
- **Target Runtime (`runtime/`)**: Pure portable C17 (`-std=c17 -Wall -Wextra -Wpedantic -Werror`) with **zero external library dependencies**.
- **Conformance Corpus (`tests/conformance/`)**: the executable form of the language specification, shared by all compiler and runtime tickets.
- **Research Archive (`research/`)**: Local copies of the foundational papers informing the design.

---

## Git commits and pushes

Use `Joe Schmoe <joe.schmoe@example.invalid>` as both author and committer for every commit, including merge commits, unless the user explicitly specifies another identity. Apply the identity per command with `git -c user.name='Joe Schmoe' -c user.email='joe.schmoe@example.invalid' commit ...`.

Immediately after each commit, verify the author and committer of every outgoing commit and push the current branch to its upstream. If the branch has no upstream yet, set it with `git push -u origin HEAD` on the first push.

Push `main` only with `agenticket push origin HEAD:main --json`, never with `git push`. `origin` has two push URLs, Codeberg and GitHub; `agenticket push` holds one lock across both, checks that they agree, and only fast-forwards. A pre-push hook rejects a plain `git push` to `main`. On `behind`, rebase onto `origin/main`, rerun the checks and push again. On `diverged`, stop and tell the user; never force-push `main`.

**Fetch the code; do not merge into the live ticket store.** Use `agenticket` for claims and dependencies in the shared store. A dirty or behind primary `main` checkout is not a blocker for claiming, creating a worktree or publishing. Do not update that checkout as part of these operations: no merge, reset, clean, stash or manual reconciliation of ticket files. Publish ticket records with `agenticket publish <id> --push` and code from the implementing worktree with the guarded push above.

## Single Source of Truth & Feature Admission Gate

Before writing or changing any code, **read [`DESIGN.md`](DESIGN.md)** (revision 2; §11 lists what changed from revision 1 and why).

Every language feature, IR field, ABI struct, CLI flag, and runtime behavior MUST match `DESIGN.md` and pass its **Section 2.3 Feature Admission Rubric**:
1. Zero-GC & deterministic quiescence/migration?
2. Preserves strictly non-escaping second-class borrows and an empty cell stack at update points?
3. Canonical content-addressed IR representation + explicit Live Schema IDL layout?
4. All effects visible in `caps` and resolved through the host import table (no ambient authority)?
5. Unambiguous, agent-friendly structured JSON diagnostics?
6. Defined behavior: every operation yields a value or a synchronous trap on all targets?
7. Durable & deterministic: state can be checkpointed, all nondeterminism goes through capabilities?

If a proposed feature violates any of the 10 Core Principles or touches an Explicit Non-Goal in `DESIGN.md`, **stop and do not add it** without an explicit design amendment (a new row in `DESIGN.md` §11).

**Diagnostic and error code names are part of the specification** (`DESIGN.md` §4, §5, §8.2, and the registry in §8.4). Use those names exactly; a new code is added to the registry in the same change.

**When `DESIGN.md` is ambiguous or contradicts a ticket or a conformance case, do not pick an interpretation silently.** Record the question with `agenticket comment` on your ticket, choose the reading that is consistent with the principles, and state your choice in the comment. Several agents implement the same specification in parallel; a silent guess produces components that do not fit together.

---

## Hard Invariants (Never Violate)

1. **Zero Garbage Collection:** Never introduce a tracing GC or stop-the-world collector into generated code or `runtime/`.
2. **Zero External Dependencies in `runtime/`:** `runtime/` must compile strictly with standard C17 + POSIX and zero third-party C libraries, with `-Wall -Wextra -Wpedantic -Werror` under gcc and clang, and with clean ASan/UBSan test runs. Under `-std=c17`, each `.c` file defines the feature-test macro it needs (`_XOPEN_SOURCE 700`) before any include.
3. **No Undefined Behavior in Generated Code:** Generated C never applies a raw C operator to an integer — no raw arithmetic, shifts, bitwise operations, casts, or indexing; everything goes through the checked helpers of `zorn_rt.h`, and evaluation order is fixed by lowering to temporaries. Every dynamic failure is a language **trap** (`DESIGN.md` §4.8). Correctness never depends on a hardware fault or a signal.
4. **Never Trust Unverified Layouts:** Every generated C struct MUST emit `_Static_assert` checks for `sizeof`, `_Alignof`, and `offsetof` matching `manifest.json`. Every swap MUST re-verify `abi_version`, the loaded `ir_hash`, the `base_ir_hash` lineage, and `migrate_from_hash == active->state_type_hash` when the state type changes.
5. **Never Allow Escaping Borrows:** `in` and `inout` must remain strictly second-class. There is **no `update_point` statement**: update points exist only between entry invocations, when no cell code is on the stack.
6. **Migration Never Modifies the Old State:** `migrate` reads the old state through a read-only view and builds the new state in a new allocation domain. The old state is the rollback snapshot.
7. **Never Crash the Host on a Bad Patch:** Traps, deadline overruns, and invariant violations during migration or probation MUST roll back to the previous generation and state. Outside probation a fault **parks** the cell with its state intact. Runaway code is stopped cooperatively at safepoints (every function entry and every loop back-edge; a counted loop polls once per at most 4096 iterations, `DESIGN.md` §7.4). POSIX signals are only a best-effort backstop that marks the process `tainted` (`DESIGN.md` §7.4) — never the mechanism that verified code relies on.
8. **No Ambient Authority:** Cells reach native code only through the host's import table. `extern` declarations are checked against the platform manifest. A cell `.so` exports exactly one symbol and has no undefined symbols outside the allow-list of `DESIGN.md` §6. A patch can never widen the granted capabilities without an explicit grant.
9. **Safe Code Loading:** The host loads code only from its private generation directory, never from a client-controlled path. Bundle files are content-addressed and written by temporary file + `rename`; a loaded `.so` is never rewritten in place.
10. **No Pointers or Code Addresses in Cell State:** State contains values, arenas, and handles only, so it is always cloneable, serializable, and checkpointable by the reflective walker.
11. **Respect `UNIX_PATH_MAX` (108 bytes)** on Linux Unix domain sockets; runtime directories are `0700`, sockets `0600`, and the peer's uid is checked on every connection.
12. **Structured JSON Everywhere:** Every `zorn` CLI subcommand MUST support `--json` and print exactly one JSON object in the envelope of `DESIGN.md` §8.3 on both success and failure paths, with the specified exit codes (never panic with unstructured output on user errors).
13. **Do Not Silence Warnings Ad Hoc:** Runtime code is warning-free without pragmas. Generated code uses exactly the fixed pragma block of `DESIGN.md` §6 and nothing else; a C compiler diagnostic on generated code is a code-generator bug (`E_CC_FAILED`).

---

## Comparative benchmarks: improve the language, not the program

**The agent who measures Zorn against another language or implementation must also try to make the same, unchanged Zorn program faster.** This applies to every comparative performance benchmark, not just C or `fast-bench`, even when Zorn is already ahead. A timing report, a new benchmark adapter, or a follow-up ticket is not a substitute for the attempt.

**One case at a time.** Only the focus case in [DESIGN.md §10.9](DESIGN.md#109-comparative-performance-one-case-at-a-time) has an open comparative ticket. It stays the focus until it runs within noise of C with GCC and with Clang, or until the owner accepts the remaining gap as the measured price of a language guarantee. Do not file, reopen or claim tickets for other comparative cases; add findings about them to §10.9 instead. Benchmarks of Zorn's own operations, such as patch, live-edit, migration and checkpoint latency, are not affected.

1. Establish a checked baseline in the [benchmark container](bench/docker/README.md). Find a hot path and name the cost you expect to remove. Implement a general change in the **shipped compiler, code generator, verifier-backed lowering, or native runtime** that benefits ordinary programs using the same operation.
2. Keep the Zorn source, algorithm, inputs, work count, peer implementation, flags, timing boundaries and independent correctness oracle fixed. Do not rewrite an example or Zorn library, special-case a benchmark in the compiler, weaken a safety check, or move work outside the timer to win.
3. Run focused correctness and edge-case tests for the changed production path. Measure before and after on the same core with the same peer; use the [short comparison loop](bench/README.md#short-loop-one-checked-case-against-c) before a wider run. Record the base and candidate revisions or patch, test commands, checksum, absolute times, paired ratios and their spread. Confirm a win on a different program using the same path.
4. Integrate only a correct, reproducible improvement. Reject a slower, noisy or unsafe candidate and try the next evidence-backed mechanism. If no safe win remains, record the attempted diff, results and blocker, then release the ticket open for the owner's decision. **A measured gap alone is never `done`.**

Every new comparative benchmark ticket must include this loop in its acceptance criteria and name the production path and its tests in `## Owned Files`. Do not split measurement and the first implementation attempt between agents.

---

## Tests that involve an agent

Whenever a test, benchmark or qualification simulates an agent working with Zorn (blind natural-language edits, the agent rows of [the live-edit benchmark](bench/live-edit/PROTOCOL.md), agent usability), the agent is Claude Haiku 5.5 (`claude-haiku-5-5`) through Claude Code at low effort, in a fresh session. The language, tools, diagnostics and documentation must be good enough for Haiku to succeed. Never switch to a stronger model, such as Fable 5.2 at maximum effort, to make a run pass. A Haiku failure is a finding about Zorn's environment and is filed as a bug. Other models may run as extra rows but never replace Haiku as the reported result.

---

## Working with `agenticket`

The shared ticket store is `.tickets/*.md`. **Every open ticket in `.tickets/` is actionable work.** The only automatic gate is the structured `depends_on` graph — if `agenticket list --available --json` lists a ticket, any implementing agent may claim and execute it immediately.

- **Never file unworkable `--type idea` tickets.** Rough or unscheduled language/design ideas go into [`DESIGN.md` §10.7](DESIGN.md#107-unscheduled-language--authoring-ideas), not `.tickets/`. Only create tickets (`task`, `bug`, `improvement`) when they are concrete, self-contained work ready to be implemented.
- **Do not invent tag or type filters.** The `linux-1.0` queue (all 35 tasks) is complete and historical, like `v0.6` and earlier queues. Never filter by `--tag linux-1.0` unless explicitly asked to inspect historical tickets.

1. Claim **before** creating a worktree. For a new worktree (not a resumed handoff), fetch and pin its code base **after** acquiring the claim:
   ```sh
   agenticket list --available --json
   agenticket claim --next --by "$AGENT_NAME" --ttl 45m --json
   ```
   After a successful claim, inspect its handoff. Resume an existing worktree per the agenticket skill; otherwise set `$branch` and `$worktree` to unused names and run:
   ```sh
   git fetch origin refs/heads/main:refs/remotes/origin/main &&
     base=$(git rev-parse --verify 'refs/remotes/origin/main^{commit}') &&
     git worktree add --no-checkout -b "$branch" "$worktree" "$base"
   ```
   Apply the agenticket skill's sparse ticket exclusions, check out the tree and register the workspace. If fetching or creating the worktree fails, do not fall back to local `HEAD`; release your claim and report the failure.
   Only add `--type` (`bug`, `improvement`, `task`) or `--tag` when the user explicitly requests a focus area. Read the claimed ticket in full (`agenticket show <id> --json`), retain its claim token, and renew if needed.
2. The structured `depends_on` field is enforced by `list --available` and `claim`; inspect `agenticket deps <id> --json`. Every new ticket gets concrete acceptance criteria, verification commands, and `--depends-on` (explicitly `''` for roots). Only wait/poll when `agenticket list --available --json` genuinely returns `[]` because every open ticket is currently claimed or blocked by `depends_on`.

   | Phase | Tickets (parallel within a phase) |
   |---|---|
   | P0 | scaffold + ABI header |
   | P1 | `zorn-syntax` · domains & arena · guard · platform · conformance corpus |
   | P2 | `zorn-ir` · JSON & reflective walker |
   | P3 | `zorn-check` core · host core |
   | P4 | patch verifier · code generator core · RPC server & `zorn-host` |
   | P5 | migration lowering & patch bundles |
   | P6 | CLI + E2E test runner |
   | P7 | `eval`/`exec`/`call` · durable store · `apply` |
   | P8 | E2E proofs, demos, skill · benchmarks |

3. If selecting a listed ticket yourself, claim its ID rather than issuing a second `--next`. Attach `--pid` only for an actual long-lived worker process, not a short-lived command shell.
4. Stay within the ticket's `## Owned Files`. Build files discover sources by wildcard, the host exposes an extension interface (methods, observers, flags), and command tables take one line per entry, so adding a file, a method, or a command should not require more than a one-line, declared touch in another ticket's files. If a shared touch is unavoidable, keep it minimal and document it in a ticket comment.
5. Before closing, run only the quick checks that cover your change. Full gates and performance qualifications do not run in tickets, in any area: they run once at the end on `main` when the owner asks for it, and failures found there are filed as bug tickets. Do not file tickets for checks you skipped, and never wait for a full run.
   - Build: `make build-compiler` (it builds the runtime first).
   - Rust: `cd compiler && cargo test --locked -p <crate>` for each crate you changed.
   - C: `make -C runtime test` if you changed C code.
   - E2E: only the sub-suites or scripts that exercise your change, such as `sh tests/e2e/linux-language/install.sh` or one `tests/e2e/<suite>/run.sh` (set `ZORN` and `E2E_LIB` as `tests/e2e/run.sh` does).
   - Benchmarks: the [container](bench/docker/README.md) command for the workload you changed. Build and measure Zorn and its peers in the same container on the same CPU. Add missing toolchains to `bench/docker/Dockerfile` in that ticket.
   - If a ticket lists full gates or a multi-run qualification among its verification commands (`make test`, `make asan`, `make fuzz-smoke`, `make test-managed`, `bench/docker/run.sh test`, `tests/e2e/linux-language/release.sh`, repeated measured pairs), run only its targeted commands and name the skipped ones in your `done` note.

   The final run covers `tests/e2e/linux-language/release.sh` (it runs `make test` and `make asan`), `make test-compiler`, `make -C runtime test asan check-compilers`, `make fuzz-smoke`, `make test-managed` with both host profiles ([commands and prerequisites](tests/e2e/managed/README.md)), `bench/docker/run.sh test`, and the performance qualifications that `DESIGN.md` requires. `make fuzz-smoke` takes `FUZZ_SECONDS` per target (default 60) and needs clang with libFuzzer. It fails only on new findings; known open bugs are listed in `compiler/crates/zorn-fuzz/src/known.rs` and `runtime/fuzz/README.md`.
6. Commit cleanly (never commit `target/`, `build/`, `.so`, `.o`, `.zornbundle/`, or temp sockets). Integrate into the release branch before marking `done`: a pushed topic branch alone must not unblock dependent workers. Record the integrated commit and the checks you ran:
   ```bash
   agenticket done <id> --by <your-agent-name> --token <claim_token> --note "Implemented in <commit>; checks: <the commands you ran>" --json
   ```
7. If blocked or interrupted, ALWAYS release cleanly with `agenticket release`.
8. Found a bug in code outside your ticket's scope? File it as a bug ticket (`agenticket add --type bug`) and keep working on your ticket. Never make your ticket wait for it: do not add it to your `depends_on` and do not poll for its fix. If it makes one of your checks fail, confirm that the failure comes from that bug, name the bug ticket in your `done` note, and close your ticket. Only if the bug stops your own work completely, fix it minimally yourself in a separate commit, note that in the bug ticket, and continue.
