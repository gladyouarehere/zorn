# Release history

- **v0.2.0** was qualified for **one supervised cell** on the [recorded x86-64 Linux/glibc revision and profile](tests/verification/README.md). A separate agent UID can read and submit source; only the operator can grant capabilities. Start with the [managed counter](examples/managed-counter/).
  The standalone interface still accepts **trusted native clients**. It is not a fallback for a managed agent.
- **v0.3.0** adds [multi-file projects](examples/work-queue/) for one cell: `pack` reproduces the single-file program and `diff` derives an ordinary source patch offline, qualified on the [same profile](tests/verification/README.md#v030-release--qualified). The [v0.3 post-release audit](tests/verification/README.md#v03-post-release-audit) is separate from that release decision.
- **v0.4.0** makes an array declaration its [only capacity literal](examples/work-queue/README.md#one-capacity-literal-with-extents): `p.len` reads a fixed-array place and `[e; _]` takes its count from the expected type, so the live FIFO grows from four to eight slots by editing one line plus its migration. [Qualified on the same profile](tests/verification/README.md#v040-release--qualified).
- **v0.5.0** adds offline [`zorn prepare`](examples/work-queue/README.md#prepared-handoff-zorn-prepare): from one saved `source` reply and the unedited project copy it refuses a stale workspace and prints the exact managed `verify` or `submit` params, commit number included. [Qualified revision and platform](tests/verification/README.md#v050-release--qualified); [post-release fixes](tests/verification/README.md#v05-post-release-audit).
- **v0.6.0** reopens the managed store on its original ext4 disk after an orderly guest shutdown and after an external stop of the whole Linux guest: acknowledged commits, operator approvals and checkpoints survive, a pending proposal grants nothing, and a repair whose reply was lost appears once. No new language feature, wire method or disk format. [Qualified for one recorded QEMU guest, ext4 and virtual-disk combination](tests/verification/README.md#v060-release--qualified), not physical power loss. Linux language 1.0 followed.
- **Linux language 1.0** is a general-purpose, live-editable Linux language: a one-line program, a packaged command-line tool, an HTTP server whose handler and state change under traffic, and a playable game whose rules change with its window and score intact. An ill-typed edit is refused while the running program keeps answering. [Qualified on one recorded x86-64 Linux/glibc workstation](tests/verification/README.md#linux-language-10-release--qualified) with the published application budgets; the record lists two earlier runs that missed a budget and the limits. The product version is 1.0.0 ([what the number changes](tests/verification/README.md#product-version-100)).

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
