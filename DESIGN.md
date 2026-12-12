# `zorn` — Architecture, Language Design & Constitution

> **Status:** Authoritative design canon, revision 2. v0.1 qualified the trusted standalone prototype; v0.2.0 qualified one supervised cell; v0.3.0 qualified reproducible multi-file programs and offline patch authoring; v0.4.0 qualified [fixed-array extents](#103-v04-fixed-array-extents); v0.5.0 qualified the [exact-base managed handoff](#104-v05-exact-base-managed-handoff) on the same x86-64 Linux/glibc profile; v0.6.0 qualified [disk-backed cold restart](#105-v06-disk-backed-cold-restart) for one recorded QEMU guest, ext4 and virtual-disk combination. [Tested revisions, platform and limits](tests/verification/README.md). Linux language 1.0 qualified the §10.6 applications and budgets on one recorded x86-64 Linux/glibc workstation. Qualification attaches to a tested revision.
> **Role of this document:** Single Source of Truth. Every language feature, compiler pass, runtime mechanism, ABI field, and future proposal MUST be evaluated against the principles and admission rubric in this document before implementation.
> **Revision 2** is the result of a full design review. Section 11 lists every amendment, why it was made, and which ones were checked by experiment.
> **Repository handoff:** Claim through the shared ticket store; base each new ticket worktree on a freshly fetched `origin/main` commit. The primary checkout need not be clean or current and is not updated during claims or publication. See [Git commits and pushes](AGENTS.md#git-commits-and-pushes).

---

## Table of Contents

1. [Vision and application scope](#1-vision-and-application-scope)
2. [Design Constitution & Feature Admission Rubric](#2-design-constitution--feature-admission-rubric)
3. [Two-Layer Program Representation (Typed IR + Bijective Surface)](#3-two-layer-program-representation-typed-ir--bijective-surface)
4. [Language Specification (Prototype v0.1)](#4-language-specification-prototype-v01)
5. [Memory Model & Static Verification Rules](#5-memory-model--static-verification-rules)
6. [The Living Artifact Format (Code + Live Schema IDL)](#6-the-living-artifact-format-code--live-schema-idl)
7. [Runtime Architecture, Quiescent Swap, Faults & Rollback](#7-runtime-architecture-quiescent-swap-faults--rollback)
8. [Agent Control Plane, Wire Protocol, Trust Model & Diagnostics](#8-agent-control-plane-wire-protocol-trust-model--diagnostics)
9. [Implementation Stack & Repository Layout](#9-implementation-stack--repository-layout)
10. [Linux language roadmap](#10-linux-language-roadmap)
11. [Amendment Log (Revision 2)](#11-amendment-log-revision-2)

---

## 1. Vision and application scope

A Linux application can run for hours while its source changes on disk. To apply an edit safely, the running process needs enough information to check the proposed code against the types, effects and data it actually holds. A Zorn build carries that information into the executable. An author can inspect the running program, change a function and migrate its state between invocations.

### Who writes programs

A Linux developer should be able to install the tools, open a text editor, run a small program and change a running application. A person working at a terminal and a tool using structured diagnostics share the same compiler, verifier and live-edit semantics. Common operations need short source forms, precise errors and useful defaults. The canonical program still records the types, effects and layouts needed to verify it.

### The Core Thesis of `zorn`

> **A statically verified, zero-GC, native systems language whose compiled artifacts are self-describing living programs — safely inspectable, evaluable, hot-patchable, schema-migratable, durable, and automatically rollback-capable at runtime.**

### The Bar: What "Live" Must Mean

The v0.1 live-edit contract supports these operations on a running program.

| Developer operation | Implementation | Where |
|---|---|---|
| Connect to a running program | Private control socket per process + CLI | §8.1–8.3 |
| Read the code that is *actually running* | `source`: canonical `.zorn` of the running generation, carried inside the process | §6, §8.2 |
| Inspect any object | `state --path …`: reflective, typed, paginated | §8.2, §8.7 |
| Evaluate an expression in the live image | `eval`: typed, pure, verified against the live schema | §8.6 |
| Edit live state | `exec`: verified one-shot state transaction, invariant-checked, rolled back on failure | §8.6 |
| Redefine a function | `patch` (code-only swap) | §4.3, §7.3 |
| Change a state type and migrate its values | `patch` + `migrate`: eager, type-checked, atomic | §4.9, §7.3 |
| Land in the debugger on an error, fix, continue | Trap ⇒ cell is *parked* with the exact fault site; patch/exec; `resume` | §7.4–7.5 |
| Interrupt a runaway computation | `interrupt` (safepoint poll) | §7.4 |
| Save the running state | Durable generation store + state checkpoint | §7.8 |
| Undo | `rollback`; automatic on failed probation | §7.6 |

### The 1.0 product

Build a general-purpose language for Linux user space and the desktop, with static type checking, verified live edits and predictable native execution without a tracing collector. The first user is the owner of the local program. They should be able to start with one line, grow a program across files, inspect it while it runs, and change its behavior and data in place. Command-line tools, a playable game and a server with connected clients exercise that workflow (§10.6). These examples use the same language and libraries available to anyone writing a different application.

The standalone verifier, capability checks, traps, state migrations and rollback support that workflow today. A separate agent identity, approval ledger and supervised build are deployment options with existing contracts (§8.5.1). Further work on those systems, embedded targets, freestanding kernels and operating-system infrastructure is deferred beyond 1.0. Windows and macOS are possible later ports. Linux application needs set the order through 1.0.

---

## 2. Design Constitution & Feature Admission Rubric

### 2.1 Ten Non-Negotiable Principles

1. **Static Safety Before Execution, Enforced at the Trust Boundary**
   Memory safety, ownership, second-class borrow rules, capability boundaries, and live schema compatibility are checked statically before a single instruction of a patch runs. The component that *loads* code must be able to rely on that check: v0.1 states its trust model explicitly (§8.5); the target architecture verifies inside the trusted loader.
2. **Zero Garbage Collection, Honest Overhead**
   No tracing or stop-the-world GC. *Patchability* costs one predicted-not-taken atomic check per update point. *Safety* costs explicit dynamic checks (integer overflow, bounds, handle generation), and one load-and-branch safepoint poll per function entry, where the stack check also happens, and per loop back-edge, where a counted loop polls once per at most 4096 iterations (§7.4). These costs are stated, measured (benchmark suite), and never hidden.
3. **No State Spill (Explicit Cell Ownership)**
   Inspired by *Theseus OS*: every `cell` owns its entire persistent state in one root `state` type. Hidden mutable globals, cross-cell pointers, raw pointers, and code addresses in state are forbidden. Consequently a cell's state is relocatable, cloneable, serializable, and checkpointable by construction.
4. **Second-Class Borrows Only; Quiescence = Empty Cell Stack**
   Inspired by *Second-Class Values* and *Mutable Value Semantics*: references (`in` / `inout`) exist only for the duration of a call and can never be stored or returned. Persistent graphs use `Arena<T>` + generational `Handle<T>`. Update points exist **only** between cell entry-point invocations, with no cell state borrow or entry frame on the stack. A110's stateless foreign invocations have separate contexts and pin their immutable code images.
5. **State Migration Is First-Class, Type-Checked, and Non-Destructive**
   Changing any live type requires a migration — written as a `migrate` block or derived by the compiler from one (§4.9) — verified against the **exact running `type_hash`**. Migration receives the old state read-only and builds the new state; the old state is never modified and *is* the rollback snapshot. Unchanged parts are derived by the compiler, never by untyped byte copying.
6. **Self-Describing Artifacts That the Runtime Actually Uses**
   Every build emits a **Cell Bundle**: native code + Live Schema IDL + canonical IR + canonical source. The running process carries all of them. The runtime uses the embedded type tables for inspection, cloning, and checkpointing instead of trusting generated per-cell code for those tasks.
7. **Defense in Depth: Static Proofs + Language Traps + Invariants + Atomic Rollback**
   Types cannot prevent domain bugs. Every cell supports `invariant` predicates; every dynamic check failure is a **trap** that is contained; every patch runs through a probation window; any failure rolls back code and state atomically. Outside probation a fault parks the cell instead of killing the process.
8. **No Undefined Behavior: Every Operation Yields a Value or a Trap**
   Every operation of the language has fully defined behavior on every target: it produces a value or raises a synchronous, recoverable trap. Correctness never depends on hardware exceptions (integer division by zero does not trap on ARM64 or RISC-V), on C undefined behavior, or on asynchronous unwinding.
9. **No Ambient Authority**
   All effects enter a cell through capabilities resolved by the host's import table. A cell cannot name an arbitrary native symbol; `extern` declarations are checked against the platform manifest, and granted capabilities are recorded and can only grow by an explicit operator grant.
10. **Durable, Replayable Lineage**
    Every committed generation is recorded in an append-only, content-addressed store; restart resumes the latest committed generation. A cell's behavior is a deterministic function of its state, its entry arguments, and the results of capability calls, so executions can be recorded and replayed.

### 2.2 Explicit Non-Goals (Do Not Add These)

- **Tracing/compacting Garbage Collector.**
- **First-class escaping references or explicit lifetime parameter graphs.**
- **Text-based preprocessor macros, header files, or implicit type coercions.**
- **Untyped string `eval` or unverified `dlopen` symbol patching.** (Typed, verified `eval` is a goal, §8.6.)
- **Hidden mutable global state.**
- **Syntactic sugar that breaks canonical round-tripping** between surface syntax and the typed IR.
- **Heavy runtime dependencies** (the runtime stays tiny, zero-dependency, portable C17).
- **Mid-function update points / control-flow migration.** Swapping code underneath an active stack frame (the hard part of *Kitsune*-style DSU) is out of scope. Long-running work must be structured as repeated entry-point invocations.
- **Asynchronous unwinding as a correctness mechanism.** `siglongjmp` out of a signal handler that interrupted arbitrary code is a last-resort backstop for unverified native code only (§7.4), never the way verified code is stopped.
- **Raw pointers, function pointers, or code addresses in cell state or passed from the cell to native code.** A110's trusted adapter may pass its own stable entry address to a foreign library.
- **Ambient bindings to arbitrary native symbols.** Managed cells and ordinary standalone cells use only the base platform. A trusted standalone operator can select additional typed imports at build and launch (A109); a patch cannot load libraries.
- **Exceptions / stack unwinding in the language.** Recoverable conditions are values (`Option`); unrecoverable ones are traps.

### 2.3 Feature Admission Rubric (Gate for Every Future Feature)

For a 1.0 change, name the Linux program it enables or improves and the observable difference for its author. A compiler, runtime, diagnostic or performance change can qualify by demonstrating that difference on an existing program. Each implementation commit must advance one such outcome.

A single **"No"** means the feature must be redesigned or rejected:

| # | Question | Required Answer |
|---|----------|-----------------|
| 1 | **Zero-GC & Quiescence:** Can every live instance be deterministically snapshotted, migrated at an update point, and freed without a tracing GC? | **Yes** |
| 2 | **Second-Class Safety:** Does this preserve non-escaping borrows and an empty cell stack at update points? | **Yes** |
| 3 | **Content-Addressed Clarity:** Is there a single canonical representation in the typed IR with a deterministic hash and an explicit layout in the Live Schema IDL? | **Yes** |
| 4 | **Capability Honesty:** Are all effects visible in `caps` signatures and resolved through the host import table (no ambient authority)? | **Yes** |
| 5 | **Agent Ergonomics:** Does this reduce ambiguity and produce exact, actionable structured diagnostics rather than human-only cleverness? | **Yes** |
| 6 | **Defined Behavior:** Does every operation it adds yield a value or a synchronous trap on all targets, with no reliance on C undefined behavior or hardware exceptions? | **Yes** |
| 7 | **Durable & Deterministic:** Can its state be checkpointed and restored, and is all of its nondeterminism routed through capabilities? | **Yes** |

For changes to an external provider, apply these questions to the existing state and import boundary as well as the new behavior. State which effects and failure observations a replay must supply and which provider resources are released or reacquired across rollback and restore. See the window frame admission in §10.6.17 (A89).

**Sandbox raw capture admission (A106).** A trusted standalone frontend may opt its own sandbox window into a private, bounded capture mailbox in addition to the A98 provider observation channel. It must explicitly attest the complete published base, including generation and IR hash, for a known renderer whose submission-time ID and ownership facts describe the submitted RGBA. A patch, rollback, restart or other base change requires a new attestation; a matching schema or pixel digest does not establish renderer provenance. The host captures only the matching pending framebuffer and the single window consuming that observation channel, using a schema-checked plan and bounded host-owned copies. It publishes only after the ordinary step and required invariant checks succeed, with that activation's published generation and IR hash and the exact successful per-window transport sequence. Trial, probation, trapped, rolled-back, failed or uncertain submissions do not publish. The frontend associates the snapshot only with a provider confirmation matching window, sequence, dimensions, byte count and SHA-256, otherwise reporting `frame_missed`.

The private mailbox is an inherited sealed Linux memfd, independent of cell authority. Its fixed 128-byte little-endian header holds magic `ZRCAP001`, a readiness word, dimensions, metadata length, sequence, generation and 64 ASCII bytes of lowercase IR hash. Up to 32 KiB of UTF-8 metadata follows, then at most 16 MiB total of RGBA and little-endian u32 IDs. Writer and reader use nonblocking whole-file POSIX write and read locks; failure drops the capture. The writer invalidates the old header before modifying payload and publishes readiness last. The frontend validates metadata, exact material encodings, object lifetimes and typed owner bindings under A98's budgets; sky ID zero is a visible semantic contributor, not the evidence background. Unrecognized layouts, IDs, provenance, truncated writes and lost channels produce no observation. No borrowed cell pointer escapes the activation.

This adds no cell state, GC, escaping borrow, IR representation, capability or import. The existing reflection encoding supplies material values after copying, and ordinary window results remain unchanged. Missing evidence uses the structured `frame_missed` outcome. Capture and presentation are external, nondurable resources; replay must supply their recorded observations and losses, and restart reacquires both private channels.

**Atomic frame gate admission (A107).** An observation-guided edit revalidates the exact frame, object and owner on a trusted private frontend channel while the host cell thread is held at its existing update point. The frontend's final successful source lookup is the frame-gate linearization point: a close or eviction processed before it refuses; one processed afterwards is ordered after the gate. Base and artifact gates precede it, and the existing object, owner and old-value checks still precede the write. Generic retained frames need not be the latest presentation. Sandbox raw capture additionally requires the last successfully queued sequence on the same live, generation-checked observed window resource; dropped evidence and failed trials still count, but failed sends do not.

This adds no cell state, GC, escaping borrow, IR, capability or ambient authority. Structured stale errors fail closed on missing evidence, malformed or lost channels and timeouts. A native signal taints the host and makes the raw watermark unavailable until restart: a signal can interrupt a successful send before its sequence is recorded. Ordinary retained-frame guards do not use that watermark. Replay must supply frame-gate decisions, sequence watermarks and losses in addition to the existing external window observations. Window effects and accepted sends cannot be rolled back; restart reacquires both observation and guard channels rather than restoring them.

**Standalone native bindings and callbacks (A110).** A Linux application author may use a C library's header and write both the application and its ABI conversions in Zorn. Native binding source belongs to the operator-selected adapter, not the verified cell. Header declarations, pointers, unions, variadic calls and foreign ownership contracts are interpreted on that side of the boundary. They introduce no raw pointers, C preprocessor or code addresses into the cell language, canonical IR or Live Schema. `caps [native]`, explicit operator trust, and the managed/store exclusions of A109 still apply. The adapter author must respect the library's lifetime, threading and calling contracts.

A C library may retain a typed adapter entry address. It must not receive the address of a replaceable implementation. A stable entry dispatches to a stateless, verified function by name and compatible signature. Publication and acquisition of a code reference are synchronized: after a successful patch the next call uses the published function; an already admitted call may finish on the previous image. That image cannot be unloaded until its last call returns. A rejected patch must not redirect a live binding. Rollback redirects subsequent calls to the restored implementation. A binding cannot silently change its signature or switch to another host.

Callback execution does not borrow the cell's state, stack, allocation domain or fault context. This is a separate invocation, not reentry into a running cell; the empty-stack rule for state migration remains unchanged. External effects and native resources have the same limits as A109: rollback cannot undo delivery, replay must supply the external observations, and a process restart must acquire resources and register callbacks anew.

The callback boundary uses by-value `bool`, integer, `usize` and float arguments, and one such result or `void`. A verified top-level target must have no capabilities and its transitive call graph must be admitted by the callback verifier. The stable entry's signature identifies the scalar widths, not parameter names. Conversion of a foreign record, pointer or userdata into those arguments belongs in the trusted binding. Each entry declares the result to give its caller if dispatch fails or the verified function traps. Unavailability before initial publication and after shutdown must never become a call into stale code.

---

## 3. Two-Layer Program Representation (Typed IR + Bijective Surface)

`zorn` separates **canonical truth** from **text projection**:

### Layer 1: Canonical Content-Addressed Typed IR

The true program is a typed, name-resolved, **structured** tree (it preserves source-level control structure; it is not a CFG), serialized as canonical JSON (`ir.json`).

**Canonical JSON** (the only encoding ever hashed): UTF-8, no insignificant whitespace, object keys sorted by byte order, integers in decimal, no floating-point numbers (float literals are stored as strings of their IEEE-754 bit pattern in hex), no duplicate keys. Hash function: **SHA-256**, lowercase hex. Machine artifacts always carry the full 64 hex characters; surface syntax and diagnostics may abbreviate to a prefix of at least 8 characters, which must match exactly one candidate.

Hashes (each preimage is a canonical JSON object carrying a domain tag such as `"zorn":"type/v1"`):

- **`type_hash(T)`** — identifies a value layout:
  - primitive: its name;
  - `struct`: name, `copy` flag, size, alignment, and for every field in declaration order its name, `type_hash`, and byte offset;
  - `enum`: name and variant names in declaration order (representation is always `u32`);
  - `[T; N]`: `type_hash(T)` and `N`; `Option<T>`: `type_hash(T)`; `Arena<T>`: `type_hash(T)`;
  - **`Handle<T>`: the canonical type *name* of `T`, not its hash.** A handle is `{index, gen}` regardless of `T`'s layout. Hashing by name breaks the cycle in self-referential types (`struct Node { next: Option<Handle<Node>> }`) and correctly says that a struct holding handles does not change layout when `T` does.
- **`fn_sig_hash(f)`** — qualified name, parameter modes and `type_hash`es (parameter names excluded), return `type_hash`, sorted `caps`.
- **`fn_body_hash(f)`** — canonical IR of the body: types by `type_hash`, callees by qualified name (shallow), local names included, comments and spans excluded. Float literals contribute their typed IEEE-754 bits, not their suffix or decimal presentation.
- **`ir_hash`** — SHA-256 of the complete canonical `ir.json` (every definition, including doc comments and comments; excluding spans, file paths, and lineage). The order of top-level items and of cell members is part of `ir.json`, and therefore of `ir_hash`. It identifies exactly the program text an agent saw, and is the anchor for patches (§4.3). The `ir.json` file in a bundle is exactly this canonical serialization — it contains no spans, paths, or lineage — so `sha256(ir.json) == ir_hash`. Lineage (`base_ir_hash`) lives in the manifest and the descriptor.

Why this matters:
- Patches are **typed transactions anchored to an exact base program** (`ir_hash`), not text diffs; two agents cannot silently overwrite each other (§5.6).
- Agents can query the running program like a database.
- Generations coexist by hash with zero symbol collision.

#### Identities for verified work (A90)

A compiler may address a successful check by the SHA-256 of a domain- and version-tagged canonical JSON preimage (§5.6). Include the verifier implementation identity, query kind, qualified subject, semantic input and the complete named dependency facts read by that check. Before type checking, retain syntax that affects resolution or inference, including literal suffixes and the exact value needed for contextual rounding. An old `fn_body_hash` or `fn_sig_hash` alone cannot establish that the current input would produce it.

Semantic certificates carry checked facts and local syntax node identities. They omit file paths, byte offsets and trivia with no semantic effect. Rebuild source maps, doc and presentation fields, warnings and fixes, canonical ordering, and trap site IDs and text from current inputs. Preserve the cold path's diagnostic codes, details, order, spans and edits, including canonical base spans for inherited diagnostics. If a location-free result cannot be projected exactly, rerun the corresponding check. The freshly assembled IR determines `ir_hash`. Base IR, managed commit IDs, patch bytes and migrations remain distinct lineage inputs even when semantic keys or final program hashes agree.

### Layer 2: Bijective Surface Syntax (`.zorn`)

- **Round-trip:** every `.zorn` program parses to an AST and formats back to canonical `.zorn` deterministically; `zorn fmt` is idempotent and **lossless, including comments** (§4.5).
- **Comments are data.** `///` doc comments and `//` comments attach to the following item, field, variant, or statement. They are stored in the IR as non-semantic trivia (excluded from the per-definition hashes, included in `ir_hash`), so the intent written next to the code survives in the running process and comes back out of `zorn source`.
- **What the IR keeps of a literal:** its value, its type, whether a type suffix was written, and its radix. `_` separators and redundant parentheses are not recorded. Formatting an unsuffixed float literal preserves how it rounds to both `f32` and `f64` before its type is known.
- **Contextual `f32` presentation.** An unsuffixed float typed as `f32` by context carries `presentation: [whole, fraction, exponent]` in addition to its typed `bits` if its canonical spelling differs from the default: a shortest decimal round-tripping at `f32` precision, canonicalized as an unsuffixed literal. The components are decimal strings, with `null` for an absent fraction or exponent. For example, `1.0` and `1.00000001` both round to `3f800000` in `f32` context; only the second carries `["1","00000001",null]`. Changing only this spelling changes `ir_hash` but not `fn_body_hash`. Retaining the spelling keeps `zorn fmt` of a file and `zorn source` of the process built from it byte-identical.
- **Views:** `zorn ir` emits the canonical IR; `zorn fmt` renders canonical `.zorn`; `zorn source <target>` renders the canonical `.zorn` of a *running* process. Spans in trap sites and in diagnostics about inherited definitions refer to that canonical rendering, so they are reproducible by anyone.
- **Authoring layout is not program identity.** The v0.3 project input (§10.1) projects onto this same ordered IR. The running cell returns its canonical source, not a reconstruction of somebody's workspace.
- **Live editing:** `apply` derives a patch from a complete source edit. Successful application preserves the edit, including comments, subject to patch merge order. A valid complete program can contain edits the patch grammar cannot express (§§4.5, 8.3).

#### Navigation identities and spans (A86)

A static definition is identified by its full `ir_hash` and the pair `{kind, name}`, with the canonical qualified spelling of the declaration. For example, `paint::mix` names a module function, `game.step` names a cell function, and `paint::Style.fill` names a field of a module type. An unqualified spelling is a search term and may match several definitions. A definition identity survives workspace relocation. Identical static definitions can occur in different live generations. A live query also pins one host incarnation and its published generation (§8.8).

A navigation span is `[start, end]`, the zero-based, half-open UTF-8 byte range in that IR's exact canonical `.zorn` rendering (`source` with `format: "zorn"`). Both endpoints are `u64` offsets on code point boundaries and the closing endpoint may equal the byte length. Source sites refer to syntax nodes in that rendering, including their delimiters and internal trivia. Separate leading and trailing trivia is outside a node's range. Clients can derive the 1-based line and Unicode scalar column used in diagnostics from the same rendering. Authored paths and ranges, navigation indices, renderer observations and asset revisions are projections outside the canonical IR and its hashes.

---

## 4. Language Specification (Prototype v0.1)

Everything outside this section is deferred (§10). Section 4.5 is the complete grammar; 4.7–4.9 give the semantics.

### 4.1 Type System

#### Primitive Scalar Types (all `Copy`)
- `bool`
- Signed integers `i8 i16 i32 i64`; unsigned integers `u8 u16 u32 u64 usize` (`usize` is 64 bits; v0.1 supports LP64 little-endian targets only, checked at build time)
- Floating point `f32 f64` (IEEE-754 binary32/binary64, round-to-nearest-even)
- `void` is not a type; it is only the return marker of functions that return nothing.

**Zero implicit conversions.** Conversions are explicit: `cast<T>(x)` (value-preserving or trap) and `truncate<T>(x)` (modular), see §4.8.

#### Composite & Managed Types
- **`struct Name { field: Type, ... }`** — C layout (natural alignment and padding), proven by emitted `_Static_assert`s. At least one field (`E_EMPTY_STRUCT`; C17 has no empty structs). `Copy` iff all fields are `Copy`, otherwise `Owned` (single owner, affine moves).
- **`enum Name { A, B, ... }`** — C-like, at least one variant, represented as `u32` with discriminants `0, 1, …` in declaration order. Values are written `Name::A`. A variant may carry one payload, `Ok(i64)`; an enum with at least one payload variant is a *payload enum* with the layout, ownership and matching rules of §10.6.3. An enum without payloads keeps exactly this representation and type hash.
- **`[T; N]`** — inline array, `N ≥ 1`; indexing takes `usize` and is bounds-checked (compile-time error for constant out-of-range indices, `TRAP_INDEX_OOB` otherwise).
  The declared extent is always concrete. The v0.4 expression forms for reading or inheriting it are specified in §10.3.
- **`Arena<T>`** — owned, growable slab of `T` slots with per-slot generations. `T` must be `Copy` in v0.1 (`E_ARENA_ELEM_NOT_COPY`), so an arena is a flat buffer: cloning it is a memory copy and no element destructors exist. `Arena<T>` itself is `Owned`.
- **`Handle<T>`** — `Copy`, 8 bytes `{ index: u32, gen: u32 }`, a generational reference into some `Arena<T>`. Comparable with `==` / `!=`. There is no null handle; use `Option<Handle<T>>`.
- **`Option<T>`** — `Some(v)` / `None`; `T` must be `Copy` in v0.1. Layout `{ u8 tag; T value; }` with C padding.
- **`Bytes`** — owned, growable sequence of `u8` values (§10.6.2, A62). `Owned`; it may be a struct field, an array element or a local, but not an arena element or an option payload.
- **`Seq<T>`** — an owned, ordered, growable sequence of storable `T`, including owned elements (§10.6.8).
- **`String`** — owned, growable, always well-formed UTF-8 text (§10.6.18, A79), with the storage rules of `Bytes`. Its built-ins are listed in §10.6.18.
- **`str`** — immutable UTF-8 text. In v0.1 it exists only as string literals passed to `in str` parameters of platform imports (logging). It cannot be stored.

A handle does not record *which* arena it came from. Using a handle with a different arena of the same element type is memory-safe (the generation check still applies) but is a logic error the compiler does not detect in v0.1.

### 4.2 Parameter Passing Modes

Every parameter declares its mode, and **every call site repeats it**, so aliasing is visible where it happens:

| Mode | Declaration | Call site | Meaning | Escapes? |
|------|-------------|-----------|---------|----------|
| by value | `x: T` | `f(e)` | Copy (`Copy` types only) | Yes (copied) |
| `move` | `move x: T` | `f(e)` — an owned *place* is written `move p` | Ownership transfer | Yes (transferred) |
| `in` | `in x: T` | `f(in e)` | Immutable second-class borrow; `e` may be a place or a temporary | **Never** |
| `inout` | `inout x: T` | `f(inout p)` | Exclusive mutable second-class borrow of a mutable place | **Never** |

`move p` is an expression: it yields the value of the `Owned` place `p` and leaves `p` *moved-out*. It is required wherever an `Owned` place is used as a value (argument, initializer, `return`). Only whole local bindings and `move` parameters can be moved; moving out of a field, element, or borrow is an error (`E_PARTIAL_MOVE`). Use the built-in `swap` to exchange owned fields.
Applying `move` to a `Copy` place is `E_TYPE_MISMATCH`; use the value directly. A `move` parameter is a mutable owning binding. An `inout` argument that is a temporary rather than a mutable place is `E_MUTATE_IN` at the `inout` marker.

### 4.3 Top-Level Declarations

1. **`struct` / `enum`** — type definitions.
2. **`cell`** — a living stateful unit:
   ```text
   cell counter {
       state: CounterState;
       caps: [log];
       invariant: state.step_size > 0;
   }
   ```
   - `state` names the root state type. `caps` is the capability ceiling the cell *requests*. Zero or more `invariant`s are pure `bool` expressions in which the predefined name `state` denotes the cell state (read-only).
   - Lifecycle hooks, with fixed signatures:
     - `fn c.init() caps [...] -> State` — required.
     - `fn c.step(inout s: State, dt: f64) caps [...] -> void` — required.
     - `fn c.destroy(inout s: State) caps [...] -> void` — optional; runs once at an orderly shutdown on the current state (§8.2 `shutdown`), never on snapshots and never on a parked cell.
   - Any other function named `c.f` whose first parameter is `in s: State` or `inout s: State` is an **entry**: it can be invoked through `call` (§8.6). v0.1 has exactly one `cell` per program.
3. **`fn`** — `fn name(params) caps [...] -> Ret { ... }`. Omitting `caps` means pure. Recursion is allowed (bounded by the stack check, §4.8).
4. **`extern`** — an import from the host platform:
   ```text
   extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
   extern "C" fn zorn_log_str(in msg: str) caps [log] -> void;
   extern "C" fn zorn_sqrt_f64(x: f64) -> f64;
   ```
   An `extern` must match an entry of the selected **platform manifest** (§8.5) exactly — name, signature, capability (`E_EXTERN_UNKNOWN`, `E_EXTERN_SIG_MISMATCH`, `E_EXTERN_CAP_MISMATCH`). Results are scalars, nominal resource handles (§10.6.10), or `void`; parameters are scalars or nominal handles by value, `in str`, `in Bytes` or `inout Bytes` (§10.6.4). The trusted A109 extension also accepts `inout` scalars and handles. Imports without a capability are pure and may be called from pure code.
   The ABI string is parsed as a string literal, but only `"C"` is supported: a known import declared with another ABI is `E_EXTERN_SIG_MISMATCH`.
5. **`patch`** — an atomic live-update transaction against a running cell:
   ```text
   patch counter base #9ab4e20b {
       // replaced or new struct / enum / fn / extern definitions
       // migrate blocks (§4.9)
       // cell members: state: T;   caps: [...];   invariant: e;
       // removals: remove fn helper;  remove struct Old;
   }
   ```
   - `base #<hash>` is mandatory: the `ir_hash` (prefix) of the program the patch was written against. The patch applies only if that is still the running program (`E_PATCH_STALE_BASE`).
   - A definition with an existing name replaces it; a new name is added; `remove` deletes. `state:` changes the root state type, `caps:` replaces the requested ceiling. If the patch contains at least one `invariant`, its invariants replace the whole invariant list; otherwise invariants are inherited. The patch item `remove invariants;` explicitly replaces the list with the empty list. It must occur at most once and cannot accompany an `invariant:` item in the same patch (`E_PATCH_INVARIANT_LIST`).
   - The result of merging the patch into its base is a complete program that is checked in full (§5.6).
6. **`migrate`** — only inside a `patch`; see §4.9.

### 4.4 Quiescence: Update Points

An **update point** is the moment between two entry-point invocations of a cell (`init`, `step`, `destroy`, entries, eval/exec units). No invocation can still access that cell state. An independently running stateless callback (§2.3, A110) may retain its own frame and generation, never a borrow of the cell. The host services control-plane requests (inspect, state, eval, patch, rollback, …) at update points, on the cell's own thread.

There is **no `update_point` statement**. The word is reserved. A statement form would have to solve control-flow migration for the frames that are active when the swap happens; and any function that can reach it is, directly or through its callers, holding the state borrow, so the quiescence rule could never be satisfied. Work that needs to be interruptible is written as many short `step`s.

To stop a `step` that does not return, the host raises `TRAP_INTERRUPT` / `TRAP_DEADLINE` at the next safepoint (§7.4); the cell is then parked at an update point (§7.5).

### 4.5 Grammar

#### Lexical structure
- Source is UTF-8. Identifiers: `[A-Za-z_][A-Za-z0-9_]*`, except the single character `_`, which is its own token (the wildcard pattern) and never an identifier.
- Reserved words: `struct enum cell fn extern patch migrate in inout move let mut if else while for match return break continue assert true false cast truncate Some None void update_point`, plus all primitive type names and `Arena Bytes Handle Option Seq String str`.
- Contextual words — special only in the positions the grammar gives them, ordinary identifiers everywhere else (so a field may be called `state` or `base`): `state caps invariant invariants base remove handles`. Built-in function names (§4.7) and `handles` cannot be used for user functions (`E_RESERVED_NAME`).
- In a type, `>>` closes two angle brackets (`Option<Handle<Node>>`): the parser splits the token when it expects `>`.
- Integer literals: decimal `42`, hex `0x2A`, binary `0b101010`, optional type suffix (`42u8`). Decimal float literals have a fractional part (`1.0`), an exponent (`1E+3`), or both (`2.5e-10`), with an optional suffix (`1.5f32`). Exponents use `e` or `E`, an optional `+` or `-`, then digits. In integers and floats, `_` may separate digits within any digit run. A fractional part needs a digit immediately after the dot: `0..10` is a range, and `1.` is an integer followed by a dot. In `return 1.;` the parser expects a field name and reports `E_PARSE_UNEXPECTED_TOKEN` at `;`.
- String literals: `"..."` with escapes `\n \t \r \\ \" \0 \xNN \u{H…}`.
- `HASH`: `#` followed by 8 to 64 lowercase hex digits.
- Comments: `// …` and `/// …` (doc) to end of line. There are no block comments. A comment attaches as *leading* trivia to the next item, field, variant, cell member, patch item, match arm, or statement, or as *trailing* trivia when it follows one of those on the same line. Comments in other positions are re-attached as leading trivia of the enclosing statement or item. Comments before a closing `}` attach to the enclosing block.
- A comment body cannot contain U+0000 (`E_LEX_UNEXPECTED_CHAR`): unlike a string literal, it is emitted verbatim into canonical `.zorn`, which ABI 1 carries as a NUL-terminated string. An IR comment body likewise cannot contain NUL or a line feed. NUL in a string **value** is unchanged; its canonical spelling is `\0`.
- Nesting depth of expressions, types, and blocks is limited to 128 (`E_PARSE_TOO_DEEP`), so no input can exhaust the parser's stack.

#### Syntax
```ebnf
program        := (item | main_block)* EOF ;   (* main_block: §10.6.1 *)
main_block     := stmt+ ;
item           := "pub"? (struct_decl | enum_decl | fn_decl)   (* pub, import: §10.6.6 *)
                | cell_decl | extern_decl | patch_decl | import_decl ;
import_decl    := "import" IDENT ";" ;
decl_name      := IDENT ("::" IDENT)? ;                   (* module::item, §10.6.6 *)

struct_decl    := "struct" decl_name "{" (field ("," field)* ","?)? "}" ;
field          := IDENT ":" type ;
enum_decl      := "enum" decl_name "{" variant ("," variant)* ","? "}" ;
variant        := IDENT ("(" type ")")? ;            (* payload: §10.6.3 *)

cell_decl      := "cell" IDENT "{" cell_member* "}" ;
cell_member    := "state" ":" decl_name ";"
                | "caps" ":" "[" ident_list? "]" ";"
                | "invariant" ":" expr ";" ;
ident_list     := IDENT ("," IDENT)* ","? ;

fn_decl        := "fn" qname "(" params? ")" caps_clause? "->" ret_type (block | dispatch_body) ;
dispatch_body  := "dispatch" IDENT "." IDENT "{" dispatch_arm ("," dispatch_arm)* ","? "}" ;
dispatch_arm   := decl_name "::" IDENT "=>" qname ;       (* callable target, §10.6.11 *)
extern_decl    := "extern" STRING "fn" IDENT "(" params? ")" caps_clause? "->" ret_type ";" ;
qname          := IDENT ("." IDENT | "::" IDENT)? ;
caps_clause    := "caps" "[" ident_list? "]" ;
params         := param ("," param)* ","? ;
param          := ("in" | "inout" | "move")? IDENT ":" type ;
ret_type       := "void" | type ;

patch_decl     := "patch" IDENT "base" HASH "{" patch_item* "}" ;
patch_item     := "pub"? (struct_decl | enum_decl | fn_decl) | extern_decl
                | migrate_decl | cell_member | remove_item ;
migrate_decl   := "migrate" decl_name HASH "->" decl_name "(" IDENT ")" block ;
remove_item    := "remove" ("fn" qname | "struct" decl_name | "enum" decl_name | "extern" IDENT | "invariants") ";" ;

type           := PRIM | "str" | "Bytes" | "String" | decl_name HASH?
                | "[" type ";" INT "]"
                | ("Arena" | "Handle" | "Option" | "Seq") "<" type ">" ;

block          := "{" stmt* "}" ;
stmt           := let_stmt | assign_stmt | if_stmt | while_stmt | for_stmt | match_stmt
                | return_stmt | break_stmt | continue_stmt | assert_stmt | expr_stmt ;
let_stmt       := "let" "mut"? IDENT (":" type)? "=" expr ";" ;
assign_stmt    := place assign_op expr ";" ;
assign_op      := "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" ;
if_stmt        := "if" cond block ("else" (if_stmt | block))? ;
while_stmt     := "while" cond block ;
for_stmt       := "for" IDENT "in" for_iter block ;
for_iter       := cond ".." cond | "handles" "(" "in" place ")" ;
match_stmt     := "match" cond "{" match_arm+ "}" ;
match_arm      := pattern "=>" block ","? ;
pattern        := decl_name HASH? "::" IDENT ("(" (IDENT | "_") ")")? | "Some" "(" IDENT ")" | "None" | "_" ;
return_stmt    := "return" expr? ";" ;
break_stmt     := "break" ";" ;
continue_stmt  := "continue" ";" ;
assert_stmt    := "assert" expr ";" ;
expr_stmt      := call ";" ;

place          := IDENT ("." IDENT | "[" expr "]")* ;
cond           := expr ;   (* contains no struct literal outside parentheses or brackets *)

expr           := or_expr ;
or_expr        := and_expr ("||" and_expr)* ;
and_expr       := cmp_expr ("&&" cmp_expr)* ;
cmp_expr       := bor_expr (("==" | "!=" | "<" | "<=" | ">" | ">=") bor_expr)? ;
bor_expr       := bxor_expr ("|" bxor_expr)* ;
bxor_expr      := band_expr ("^" band_expr)* ;
band_expr      := shift_expr ("&" shift_expr)* ;
shift_expr     := add_expr (("<<" | ">>") add_expr)* ;
add_expr       := mul_expr (("+" | "-") mul_expr)* ;
mul_expr       := unary_expr (("*" | "/" | "%") unary_expr)* ;
unary_expr     := ("-" | "!" | "~") unary_expr | "move" place | postfix_expr ;
postfix_expr   := primary ("." IDENT | "[" expr "]")* ;
primary        := INT | FLOAT | STRING | "true" | "false"
                | IDENT | call
                | IDENT HASH? "::" IDENT ("(" expr ")")?
                | IDENT "{" struct_body? "}"
                | "[" expr ";" INT "]" | "[" expr ("," expr)* ","? "]"
                | ("cast" | "truncate") "<" type ">" "(" expr ")"
                | "Some" "(" expr ")" | "None"
                | "migrate" "(" "in" place ")"
                | "(" expr ")" ;
call           := qname "(" (arg ("," arg)* ","?)? ")" ;
arg            := ("in" | "inout")? expr ;
field_init     := IDENT ":" expr ;
struct_body    := field_init ("," field_init)* ("," (".." IDENT)?)? | ".." IDENT ;
```

Notes:
- All binary operators are left-associative except comparisons, which do not chain (`a < b < c` is a syntax error). Precedence, loosest to tightest: `||`, `&&`, comparison, `|`, `^`, `&`, shifts, `+ -`, `* / %`, unary. Comparisons bind looser than bitwise operators, so `a & b == c` means `(a & b) == c`.
- Statements that begin with an identifier are parsed as an expression first; if an assignment operator follows, the expression must be a `place`, otherwise it must be a `call` (`E_PARSE_EXPR_STMT`).
- In a `cond`, an identifier followed by `{` is never the start of a struct literal (`if a < b { … }` compares `a` and `b`); write `(P { x: 1 })` where a literal is needed.
- `[e; N]` requires `e` to be `Copy`; `e` is evaluated once and copied `N` times.
- `IDENT HASH` (in types, variant paths, and patterns), `migrate(…)`, and `..old` are only legal inside `migrate` bodies (§4.9) (`E_MIGRATE_ONLY_SYNTAX`). Inside invariants and eval/exec units the identifier `state` is predefined and denotes the cell state: read-only in invariants and `eval` units, an `inout` binding in `exec` units.
- A patch cannot replace the file or cell declaration itself: their comments are inherited. Comments on definitions and cell members can be replaced with those items. A `caps` item replaces the last existing `caps` member or adds one if absent; there is no removal or edit of an earlier `caps` member.

### 4.6 End-to-End Worked Example

#### Initial program (`counter.zorn`)

```text
/// Persistent state of the counter cell.
struct CounterState {
    count: i64,
    step_size: i64,
}

cell counter {
    state: CounterState;
    caps: [];
    invariant: state.step_size > 0;
}

fn counter.init() -> CounterState {
    return CounterState { count: 0, step_size: 1 };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
    s.count = s.count + s.step_size;
}
```

#### Live patch (`patch_v2.zorn`)

The running process reports `ir_hash = 9ab4e20b…`, `state_type_hash = ab46a898…`, `count = 420`. The agent adds a field and changes `step` **without restarting or losing `count`**:

```text
patch counter base #9ab4e20b {
    struct CounterState {
        count: i64,
        step_size: i64,
        multiplier: i64,
    }

    invariant: state.step_size > 0;
    invariant: state.multiplier >= 1;

    migrate CounterState#ab46a898 -> CounterState (old) {
        return CounterState { multiplier: 2, ..old };
    }

    fn counter.init() -> CounterState {
        return CounterState { count: 0, step_size: 1, multiplier: 2 };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size * s.multiplier;
    }
}
```

`zorn patch counter patch_v2.zorn --json` then:
1. Fetches the live IR, checks `base`, merges the patch into the base program, and verifies the merged program in full, including the migration plan (§5.6, §4.9).
2. Generates C17, compiles the bundle, and submits it over the control socket.
3. At the next update point the host gates the bundle (§7.3) and runs `migrate` on a read-only view of the old state (`{count: 420, step_size: 1}` becomes `{count: 420, step_size: 1, multiplier: 2}`). It checks both invariants, runs the probation tick, and checks both invariants again. Only then can it commit and reply `{"old_gen": 1, "new_gen": 2, "migrated": true, "probation_ticks": 1}`. On any failure the old generation and its untouched state continue.

### 4.7 Statements, Expressions & Built-ins

**Bindings.** `let` is immutable, `let mut` mutable; every binding is initialized. By-value and `in` parameters are immutable, `inout` parameters mutable, `move` parameters own their value. Shadowing is not allowed (`E_SHADOW`): a name cannot be bound while another binding of that name — parameter, `let`, loop variable, or pattern variable — is in scope. Disjoint sibling scopes may reuse a name (two successive `for i` loops, two `Some(x)` arms).

**Evaluation order** is strictly left to right for operands and arguments. *Resolving* a place means evaluating its index expressions left to right, and only then performing its bounds and handle checks and computing its address. An assignment evaluates its right-hand side first, then resolves the place, then stores. In a call, all argument expressions are evaluated first (left to right, including the index expressions of `in` / `inout` places); the `in` / `inout` places are resolved afterwards, immediately before control transfers. Together with rule 2 of §5.3 this guarantees that nothing runs between resolving a borrowed place and the callee using it. A compound assignment `p op= e` evaluates `e`, resolves `p` once, and stores `p op e`, with exactly the traps of `op`; it is a distinct IR node, so it round-trips. Assigning to an `Owned` place destroys the previous value first.

**Literal typing.** A suffixed literal has its suffix type. Otherwise a literal takes the type expected by its context (annotation, assignment target, the other operand of a binary operator, the other bound of a `for` range, parameter, field, return type, array index ⇒ `usize`, shift amount ⇒ `u32`); with no expectation it is `i64` or `f64`. A literal that does not fit its type is `E_LITERAL_RANGE` (`-128i8` is checked as one constant). `None` and `arena_new()` require an expected type.

**Operators.** Both operands of a binary operator have the same type.
- `+ - * / %` on integers and floats (`%` integers only); unary `-` on signed integers and floats.
- `& | ^ ~ << >>` on integers; the shift amount is `u32`. `>>` is arithmetic for signed and logical for unsigned types.
- `== != < <= > >=` on same-typed integers and floats; `== !=` also on `bool`, enum values, and handles. Structs, arrays, and options are not comparable in v0.1.
- `&& || !` on `bool`, short-circuit.

**Control flow.** `if`, `while`, `for`, `match`, `break`, `continue`, `return` are statements; blocks have no value. Every non-`void` function must `return` on all paths, determined structurally (`E_MISSING_RETURN`); a `while` never counts as returning.
- `for i in lo..hi { }` — `lo` and `hi` have the same integer type and are evaluated once; `i` is immutable; the range is half-open; no iterations if `lo >= hi`.
- `for h in handles(in a) { }` — visits the occupied slots of arena `a` in ascending slot order, binding `h: Handle<T>`. On entry, capture the arena's high watermark (`high`, §7.1); test each index in `[0, high)` for occupancy when reached. No borrow is held across the body, so the body may read, write, allocate in, and free from `a`. New slots at or above the captured bound are not visited, even if capacity was already reserved for them.
- `match` scrutinizes an enum value or an `Option<T>`. Patterns: `Name::Variant`, `Name::Variant(x)` and `Name::Variant(_)` for a payload variant (§10.6.3), `Some(x)`, `None`, `_`. Matches must be exhaustive (`E_MATCH_NOT_EXHAUSTIVE`) and arms must not repeat. Omitting `_` on enums is the recommended style: when a patch adds a variant, the compiler lists every `match` that must be updated.
- `assert e;` raises `TRAP_ASSERT` if `e` is false.

**Places and moves.** A place is a local or parameter followed by field accesses and index operations. Arrays and sequences take a `usize` index and yield an element place (`TRAP_INDEX_OOB` outside their length); indexing an arena takes a `Handle<T>` and yields the element as a place (`a[h].pos.x = 1.0;`), raising `TRAP_STALE_HANDLE` if the handle is dead.

Ownership rules for `Owned` values (arenas, byte buffers, sequences and aggregates containing them): a binding moved on one path must be moved on all paths that join (`E_CONDITIONAL_MOVE`); a binding declared outside a loop cannot be moved inside it (`E_MOVE_IN_LOOP`); use after move is `E_USE_AFTER_MOVE`. Live owned bindings are destroyed at scope exit and before `return`. No drop flags exist at runtime.

**Calls.** `f(args)` or `cell.f(args)`. There are no method calls, function values, or closures in v0.1. The result of a call statement may be discarded.

**Built-ins** (typed specially by the compiler; names are reserved):

| Built-in | Type | Notes |
|---|---|---|
| `arena_new()` | `-> Arena<T>` | `T` from the expected type |
| `arena_alloc(inout a, v)` | `-> Handle<T>` | `TRAP_OOM` on allocation failure or quota |
| `arena_free(inout a, h)` | `-> bool` | `false` if the handle was already dead |
| `arena_contains(in a, h)` | `-> bool` | |
| `arena_get(in a, h)` | `-> Option<T>` | copies the element out; `None` if dead |
| `arena_len(in a)` | `-> usize` | number of occupied slots |
| `a[h]` | place of type `T` | `TRAP_STALE_HANDLE` if dead |
| `is_some(o)`, `is_none(o)` | `-> bool` | |
| `unwrap(o)` | `-> T` | `TRAP_UNWRAP_NONE` on `None` |
| `unwrap_or(o, d)` | `-> T` | |
| `wrapping_add(a, b)`, `wrapping_sub`, `wrapping_mul` | integer `T` | modular arithmetic, never traps |
| `swap(inout p, inout q)` | `-> void` | exchanges two disjoint places of the same type, `Owned` included |
| `bytes_new()` | `-> Bytes` | empty buffer; allocates nothing (§10.6.2) |
| `bytes_push(inout b, v)` | `u8 -> void` | appends one byte; `TRAP_OOM` when the buffer cannot grow |
| `bytes_len(in b)` | `-> usize` | number of bytes |
| `bytes_get(in b, i)` | `usize -> u8` | `TRAP_INDEX_OOB` if `i >= bytes_len` |
| `bytes_set(inout b, i, v)` | `usize, u8 -> void` | `TRAP_INDEX_OOB` if `i >= bytes_len` |
| `bytes_clear(inout b)` | `-> void` | length 0; keeps the capacity |
| `seq_new()` | `-> Seq<T>` | empty; requires an expected sequence type, as for `arena_new` |
| `seq_push(inout s, v)` | `T -> void` | appends `v`, transferring ownership for non-`Copy` elements |
| `seq_len(in s)` | `-> usize` | number of live elements |
| `seq_get(in s, i)` | `usize -> T` | reads a `Copy` element; `E_PARTIAL_MOVE` for an owned element |
| `seq_remove(inout s, i)` | `usize -> T` | removes and returns the element; shifts the suffix left, preserving order |
| `println(s)` | `str -> void` | writes `s` and one line feed to standard output; requires capability `stdout` (§10.6.1) |
| `string_*`, `println(in t)` | | UTF-8 text built-ins, §10.6.18 |
| `arg_count()` | `-> usize` | the number of program arguments; requires capability `args` (§10.6.5) |
| `arg(i)` | `usize -> Bytes` | a new buffer with the bytes of program argument `i`; `TRAP_INDEX_OOB` when `i >= arg_count()`; requires capability `args` (§10.6.5) |
| `exit(code)` | `u8 -> void` | ends the main block with exit status `code`; only in the main block (`E_EXIT_OUTSIDE_MAIN`, §10.6.5) |
| `cast<T>(e)`, `truncate<T>(e)` | `-> T` | §4.8 |

### 4.8 Defined Behavior: Every Operation Yields a Value or a Trap

Principle 8 is implemented here. Nothing below may be left to the C compiler or the CPU.

| Operation | Behavior |
|---|---|
| Integer `+ - *`, unary `-` | Mathematically exact result, or `TRAP_INT_OVERFLOW` if it does not fit the type (signed and unsigned alike) |
| Integer `/`, `%` | `TRAP_DIV_ZERO` if the divisor is 0. `MIN / -1` is `TRAP_INT_OVERFLOW`; `MIN % -1` is `0`. Division truncates toward zero; the remainder has the sign of the dividend |
| `<<`, `>>` | `TRAP_SHIFT_RANGE` if the amount is ≥ the bit width. Bits shifted out are discarded |
| `wrapping_*` | Two's-complement modular result |
| Float arithmetic | IEEE-754; never traps; NaN and infinities propagate. Compiled without contraction or fast-math so results are reproducible |
| `cast<T>(e)` int → int | The same value, or `TRAP_CAST_RANGE` if not representable |
| `truncate<T>(e)` int → int | The low bits (modular) |
| `cast` int → float | Nearest representable value |
| `cast` float → int | Truncate a finite value toward zero, then check whether the resulting integer is representable. `cast<u8>(255.75)` is `255`; `cast<u8>(-0.75)` is `0`. A nonfinite input or an unrepresentable result raises `TRAP_CAST_RANGE` |
| `cast` float ↔ float | IEEE conversion |
| `cast` `bool` → int | `0` / `1`. There is no int → `bool` cast; write `x != 0` |
| `cast` enum → `u32` | The discriminant. `u32` → enum: the variant, or `TRAP_CAST_RANGE` |
| Array index | `TRAP_INDEX_OOB` if `i >= N` |
| `bytes_get(in b, i)`, `bytes_set(inout b, i, v)` | `TRAP_INDEX_OOB` if `i >= bytes_len(in b)` |
| Arena place `a[h]` | `TRAP_STALE_HANDLE` if `h` is dead |
| `unwrap(None)` | `TRAP_UNWRAP_NONE` |
| `assert false` | `TRAP_ASSERT` |
| Allocation | `TRAP_OOM` on failure or when the quota of the allocation domain is exceeded (§7.7) |
| Function entry | `TRAP_STACK_OVERFLOW` if the stack limit is exceeded; also a *safepoint* |
| Loop back-edge | *Safepoint*: `TRAP_DEADLINE` or `TRAP_INTERRUPT` if the host requested it. A counted loop polls at least once per 4096 iterations instead (§7.4) |
| Impossible value (an enum discriminant no variant has) | `TRAP_INVALID_STATE`. A verified program cannot produce one; it means the state was corrupted from outside |

Constant division by zero and constant out-of-range indices are compile-time errors.

**Traps** are synchronous, carry a *site id* that maps to a function, a source position in the canonical source, and the offending expression text, and never return to the trapping code. A trap abandons the current entry-point invocation; what happens next is decided by the host (§7.4–7.5). There is no way to catch a trap inside the language.
For an expression site, join the lines of its canonical source span with a single space, removing trailing whitespace and continuation-line indentation. Keep the longest complete UTF-8 prefix of at most 120 bytes, without an ellipsis. The function, line, and column still identify the start of the full span.

### 4.9 State Migration

A `migrate` block is a pure function from an old version of a type to a new type:

```text
migrate Particle#a1b2c3d4 -> Particle (old) {
    return Particle { drag: 0.1, energy: 0.0, ..old };
}
```

- `old` is an **immutable view** (`in`) of a value of the old type, named by `Name#<hash>` where the hash must match the base program's type of that name (`E_PATCH_HASH_MISMATCH`; `E_MIGRATE_UNKNOWN_TYPE` if the base program has no type of that name; `E_MIGRATE_DUPLICATE` for two blocks with the same source and target). The body must return a value of the new type. `migrate` bodies are pure (`E_IMPURE_MIGRATE`).
- Inside the body, `Name#<hash>` may be used wherever a type or enum variant of the *old* program is meant (`Mode#77aa01bc::Paused`).
- `..old` in a struct literal fills every field not listed explicitly with the migrated value of the old field of the same name. It is an error if the old type has no such field or no migration exists for its type (`E_MIGRATE_UNDERIVABLE`, listing each field).
- `migrate(in old.f)` migrates a sub-value explicitly; its target type comes from context (useful when a field was renamed).

**Derivation.** For every pair of old type `A` and new type `B` that the root migration needs, the compiler builds a conversion `M(A, B)` by the first rule that applies:

1. A `migrate A#h -> B` block in the patch — use it. (This applies even when `type_hash(A) == type_hash(B)`: a migrate block is a verified state transformation, so it can also *repair* state.)
2. `type_hash(A) == type_hash(B)`, **and** no `migrate` block of the patch has a source type that occurs inside `A` (through fields, array or sequence elements, option or variant payloads, or arena elements) — identity (owned storage is cloned). If such a block exists, rules 3–5 descend into `A` so that the block is reached: a repair `migrate` for a nested type is never skipped.
3. Structural: `[A'; N] → [B'; N]` elementwise; `Option<A'> → Option<B'>` by mapping; `Arena<A'> → Arena<B'>` creates an arena with the **same slot indices, generations, and free list** and converts each occupied element with `M(A', B')`; `Handle<A'> → Handle<B'>` copies the bits and is allowed when `A'` and `B'` have the same name or this patch defines `M(A', B')`, that is, derives it by rules 1–5: a `migrate Particle#h -> Grain` block also retargets `Handle<Option<Particle>>` to `Handle<Option<Grain>>`. The handle conversion never runs `M(A', B')`. A pair that is still being derived when a handle reaches it again (a handle inside its own element) therefore counts as defined; if that pair fails, the patch is rejected anyway.
   `Seq<A'> → Seq<B'>` builds a sequence of the same length and applies `M(A', B')` to successive elements in order.
4. Enums with the same name, when every old variant name exists in the new enum — mapped by name. An old unit variant must map to a unit variant; an old payload variant with payload `P` must map to a payload variant whose payload `Q` has a derivable `M(P, Q)`, which converts the payload of the active variant (§10.6.3).
5. Structs with the same name and the same set of field names — fieldwise, by name.
6. Otherwise `E_MIGRATE_UNDERIVABLE` (for the root state type: `E_PATCH_MISSING_MIGRATE`). In particular, a struct that gains, loses, or retypes a field needs an explicit `migrate`: the compiler never invents a default and never converts between scalar types implicitly.

For a derived arena conversion, each live handle keeps its index and generation in the corresponding migrated arena. A user migration that replaces an arena with a fresh one is responsible for replacing or clearing the handles that refer to it (§4.1).

**Dynamic semantics.** The composed root migration runs once, at the update point, under the host's guard and deadline, reading the old state and writing a freshly allocated new state. It can trap; then the patch is rejected and the old generation continues with its state untouched. If a patch contains no `migrate` block and the root state `type_hash` is unchanged, the swap is *code-only* and the state is used in place. A `migrate` block whose source type does not occur in the old state is `W_MIGRATE_UNUSED`.

---

## 5. Memory Model & Static Verification Rules

The verifier (`zorn-check`) enforces the following before code generation. Every violation is a structured diagnostic (§8.4).

### 5.1 Type Safety
- Strict nominal typing for `struct` and `enum`; zero implicit conversions.
- Struct literals initialize every field exactly once (`E_MISSING_FIELD`, `E_UNKNOWN_FIELD`), except inside `migrate` bodies where `..old` supplies the rest.
- Return-path completeness; exhaustive `match`; `break` / `continue` only inside loops.
- Value types cannot contain themselves (`E_LAYOUT_CYCLE`); recursion goes through `Handle<T>`.
- A function's parameters, locals, and temporaries may not exceed 64 KiB in total (`E_FRAME_TOO_LARGE`); large data belongs in state.
  A value constructed directly in its destination (return slot, initializer, assignment, field, array element, `Some` payload, or value/`move` argument) is not also charged as a temporary. Operands, conditions, repeat elements and non-place `in` arguments still count. Thus an `init` may construct a state larger than 64 KiB directly in its return slot; a local or parameter of that size fails.
  This is a source-layout limit, not a bound on a C activation. The native stack contract is in §§6 and 7.4.

### 5.2 Single Ownership & Move Semantics
- Every `Owned` value has exactly one owning binding or field at any program point.
- `move p` transfers ownership and marks `p` moved-out; using a moved-out binding is `E_USE_AFTER_MOVE`.
  Assignment cannot reinitialize a moved-out binding (`E_USE_AFTER_MOVE`): it would destroy an old value the binding no longer owns. Bind the new value with a fresh `let`.
- Destruction is static (§4.7): no drop flags, no reference counts.

### 5.3 Second-Class Borrows & Law of Exclusivity
1. **Non-escaping (`E_BORROW_ESCAPE`).** `in` and `inout` are parameter modes, not types. They cannot appear in fields, elements, payloads, or return types. Borrows are created only by `in` / `inout` arguments and by place expressions, and end when the call or statement ends.
2. **Disjoint-path exclusivity (`E_ALIAS_CONFLICT`).** In a call, an `inout` argument's access path must not overlap the access path of any other `in` or `inout` argument. A path is a root binding plus projections. Two paths overlap when one is a prefix of the other; an index projection (array index or arena handle) overlaps every other index projection on the same container. So `f(inout s.left, inout s.right)` is accepted, and `f(inout s, in s.left)`, `f(inout a[i], inout a[j])`, and `f(inout s.ents[h], in s.ents)` are rejected. By-value arguments are copied during argument evaluation and do not conflict.
   Matching index projections do not end the comparison: `a[i].left` and `a[j].right` are disjoint even if the indices are equal. The same rule applies below arena handles.
   **Nested calls.** The argument expressions of a call — including the index expressions inside its `in` / `inout` places — must not contain a call (user function or built-in) that takes an `inout` argument whose path overlaps the path of any `in` or `inout` argument of the enclosing call. So `f(inout s.ents[h], arena_free(inout s.ents, h))` and `f(in s.total, bump(inout s))` are rejected (`E_ALIAS_CONFLICT`); bind the inner result with `let` first. Without this rule the inner call could free or reallocate what the outer call has borrowed.
   **Moves during argument evaluation.** A `move` anywhere in the argument expressions also conflicts with a pending `in` or `inout` place rooted in the moved binding (`E_ALIAS_CONFLICT`). Apply the check to the entire argument list before lowering, in either argument order. For example, `consume(in a, move a)` would resolve its first argument after ownership of the arena had already transferred. An earlier by-value scalar copy such as `consume_len(arena_len(in a), move a)` is valid because the nested borrow ends when `arena_len` returns.
3. **Immutability (`E_MUTATE_IN`).** No write and no `inout` borrow through an `in` parameter, an immutable `let`, a by-value parameter, `old`, or `state` in invariants and `eval` units (in an `exec` unit `state` is an `inout` binding).
4. **Quiescence.** Guaranteed structurally by §4.4: no construct lets a borrow outlive the entry-point invocation that created it.

### 5.4 Generational `Arena<T>` & `Handle<T>`
The language surface is in §4.7; the representation is fixed by the ABI (§7.1):
- A slot is *occupied* iff its generation is odd. Generation 0 means never used. Allocation and deallocation each increment the generation. A slot whose generation would wrap is retired and never reused, so a stale handle can never become valid again.
- Freed slots form a LIFO free list, so allocation order is deterministic.
- An arena is a flat buffer of `Copy` elements: cloning is a memory copy, destruction frees two buffers, and migration is a slot-preserving map (§4.9).

### 5.5 Capability & Purity Verification
- Every `fn` declares `caps [...]` (default pure). A call requires `caps(callee) ⊆ caps(caller)` (`E_CAP_MISSING`).
- Every hook and entry of a cell requires `caps(fn) ⊆ caps(cell)` (`E_CELL_CAP_EXCEEDED`).
- `invariant` expressions, `migrate` bodies, and `eval` units are pure (`E_IMPURE_INVARIANT`, `E_IMPURE_MIGRATE`, `E_IMPURE_EVAL`).
- `extern` declarations must match the platform manifest (§4.3, §8.5). Every capability named anywhere must exist in the platform manifest (`E_CAP_UNKNOWN`).

### 5.6 Live Patch Verification Rules (`zorn-check/patch`)
Input: the live program (IR fetched from the running process), the capabilities granted to it, and a `patch`.
1. `patch` names the running cell (`E_PATCH_CELL_MISMATCH`).
2. `base` matches the live `ir_hash` (`E_PATCH_STALE_BASE`, with expected and actual hashes).
3. **Merge** the patch into the base program in item order (§4.3). `remove` of an unknown definition is `E_PATCH_REMOVE_UNKNOWN`. The merged program keeps the base's item order: replacements in place, additions appended. A patch that leaves the program identical and contains no `migrate` block is `E_PATCH_NOOP`.
4. **Verify the merged program in full** with §5.1–5.5. A patch that changes a type and thereby breaks an inherited function is rejected with a diagnostic pointing at that function in the canonical base source.
5. **Capabilities.** The merged cell's `caps` must be within the capabilities already granted to the process, plus grants supplied with the request (`E_PATCH_CAP_ESCALATION`, listing the missing grants). The host repeats this check on the loaded bundle at its own gate, where the code is `E_CAP_NOT_GRANTED` (§7.3): two layers, two codes, so a report always says which layer refused.
6. **Migration plan.** Compute `M(OldState, NewState)` by §4.9 and emit a plan listing each conversion with its kind (`user`, `derived-struct`, `derived-enum`, `array`, `option`, `arena`, `handle`, `identity`). `E_PATCH_MISSING_MIGRATE`, `E_MIGRATE_UNDERIVABLE`, `E_PATCH_HASH_MISMATCH`, `E_MIGRATE_UNKNOWN_TYPE`.
7. **Hooks.** `init`, `step`, optional `destroy`, and all invariants check against the new state type (`E_PATCH_BAD_HOOK_SIG`).

#### Reusing checks on the merged program (A90)

Full verification defines the result on **every** merged definition, including unused and inherited ones. Reuse discharges individual checks by equality of their complete inputs. First parse, compose and merge the current input against the exact captured base. Rebuild the declaration inventory, including order, scope, visibility, hooks, invariants, imports and specialization inputs. Discover dependencies from that inventory and current syntax, or validate all recorded queries against the current environment before accepting a certificate. Include negative lookups and candidate sets where adding or removing a declaration could change resolution. An edge recorded for a previous program cannot establish the absence of a new edge.

| Check | Facts that determine the key and its invalidation |
|---|---|
| Body, signature, inference and ownership | Semantic body including bindings and parameter names, current scope and name resolution, resolved signature including parameter modes and result, expected types and relevant type/layout facts. Recompute inferred bindings, moves, borrows, exhaustiveness and source frame size when these inputs change. A caller that reads only a callee's signature can keep its local proof after a body-only change. Signature changes invalidate every dependent check, including inherited callers. |
| Layout | Nominal identity, declaration and resolved field or variant order, extents, recursive value layouts, ownership and `Copy` properties, and target layout rules. A handle's layout key remains nominal (§3). Checking an arena element, handle use or migration may read the pointed-to type's layout independently. Include old and new layout identities wherever both are in scope. |
| Effects, imports and hooks | Declared function and cell caps, effective effects and purity facts used by the check, canonical import names/signatures/caps, and platform manifest identity. Include dispatch targets and built-ins. Recheck cell, init/step/destroy/entry and invariant rules against the current state and caps. Resolve effective grant ceilings against the current request and host independently of reuse. |
| Call graph and bounds | Current direct edges, dispatch target sets, and callee facts actually used, including the body for inlining or a body-dependent summary. Recompute graph-wide properties and affected strongly connected components as groups, covering membership and incoming/outgoing dependency facts. Invalidate transitive summaries when an input changes, including stack-related or safepoint decisions. A source-frame result under §5.1 does not discharge native stack qualification. |
| Invariants and migration | Ordered invariant expressions and their types, purity, dependencies and applicable schema. Migration keys include the exact old and new type identities in separate namespaces, explicit migration bodies and conversions, resolved helper dependencies and the complete derived plan. Recheck same-schema repairs as well as schema changes. An unchanged new program hash can accompany a different migration. |

Start from current inputs and propagate changes in consumed facts to their dependents until the set is closed. Separate checks may remain reusable even within a rechecked definition. If dependency completeness, a cyclic group, diagnostic equivalence or an input version cannot be established, take the cold path for the affected work. Run checks with whole-program inputs on the complete current set, or reuse their successful results only if all their inputs match. Preserve the fresh pipeline's gate and diagnostic ordering. Rebuild and validate the current IR and Live Schema IDL before generating any candidate. Current grants, the request and captured lineage are checked for every operation. Project specialization still expands before checking and the running process contains no proof cache.

**Qualification.** Follow the [dependency vectors and cold baseline](tests/projects/incremental-proof/) for a local edit, a high-fan-out edit, inherited failure, stale workspace and change-back. Against independent cache-disabled verification and build, require byte-identical canonical IR and source and the same manifest, lineage and structured diagnostics for the same edit and profile. Also run both candidates from equivalent live state with the same grants, probation policy and capability inputs. Compare result or fault, commits and rollback, retained state, and observable capability effects. Exercise pre-commit invariant failure and probation rollback. Cache statistics do not replace these observations.

On the deterministic 50,000-line multi-module workload from [the scaling benchmark](bench/COMPILER-SCALING.md), change one arithmetic constant in `m0::work_0` from the exact base so the next step produces a different value. Seed reuse only from verified base work. Compared with cache-disabled runs of the same implementation, target at most **10% of body checks rerun**, at most **50% of median merge/verify time**, and at most **50% of median complete patch build time** (including final link, qualification and bundle publication under §6). Run at least 30 measured pairs on the same pinned CPU and toolchain/profile, alternating order and starting each from the same base. Report p95 and peak RSS, phase times, affected definitions and dependency fan-out. For managed operation also report capture/transfer, build, and queue-to-probation completion separately. Do not warm with a prebuilt candidate, omit probation, or time a no-op. Repeat the correctness comparison with cross-cutting changes and a cold or unusable cache even when these cannot meet the local edit target.

### 5.7 Determinism Rule
A cell's behavior is a deterministic function of its state, its entry arguments, and the results of its capability calls. To keep this true: addresses are never observable; there is no uninitialized memory; all iteration orders are specified; floating point follows §4.8; equality is structural, never a byte comparison of padded memory. Every future feature must preserve this (rubric question 7).

---

## 6. The Living Artifact Format (Code + Live Schema IDL)

Every build produces a self-contained **Cell Bundle** directory:

```text
counter.zornbundle/
├── manifest.json        # Live Schema IDL: hashes, layouts, imports, migration plan
├── ir.json              # canonical typed IR (its SHA-256 is ir_hash)
├── source.zorn            # canonical rendering of ir.json; trap sites refer to it
├── generated.c          # deterministic C17 (auditable)
├── zorn_rt.h       # the ABI header the code was generated against
└── cell-<bundle_hash[0..16]>.so
```

`bundle_hash` is the SHA-256 of `generated.c`, which is deterministic and covers the program, its base, and its migration code; two bundles of the same program with different migrations therefore never share a file name. Bundle files are written to a temporary name and renamed into place. **A bundle file is never rewritten in place** (§7.9).

### `manifest.json` (Live Schema IDL)

```json
{
  "abi_version": 1,
  "compiler_version": "0.1.0",
  "target": { "triple": "x86_64-unknown-linux-gnu", "pointer_width": 64, "endian": "little" },
  "cell_name": "counter",
  "ir_hash": "9ab4e20b…",
  "base_ir_hash": null,
  "bundle_hash": "71c0d5e2…",
  "binary": "cell-71c0d5e2a4b39f08.so",
  "state_type": "CounterState",
  "state_type_hash": "ab46a898…",
  "state_size": 16,
  "state_align": 8,
  "caps": [],
  "imports": [],
  "types": {
    "ab46a898…": {
      "name": "CounterState", "kind": "struct", "copy": true, "size": 16, "align": 8,
      "doc": "Persistent state of the counter cell.",
      "fields": [
        { "name": "count", "type": "i64", "type_hash": "…", "offset": 0, "size": 8 },
        { "name": "step_size", "type": "i64", "type_hash": "…", "offset": 8, "size": 8 }
      ]
    }
  },
  "functions": {
    "counter.init": { "sig": "fn counter.init() -> CounterState", "sig_hash": "…", "body_hash": "…", "caps": [] },
    "counter.step": { "sig": "fn counter.step(inout CounterState, f64) -> void", "sig_hash": "…", "body_hash": "…", "caps": [] }
  },
  "invariants": [ { "index": 0, "expr": "state.step_size > 0", "body_hash": "…" } ],
  "trap_site_count": 2,
  "migration": null,
  "build": { "cc": "gcc 16.2.1", "flags": "-std=c17 -O2 …" }
}
```

For a patch bundle, `base_ir_hash` is the base program and `"migration"` is `null` (code-only) or:

```json
{
  "from_state_hash": "ab46a898…",
  "to_state_hash": "c601e43d…",
  "plan": [
    { "from_type": "i64", "from": "689621f2…", "to_type": "i64", "to": "689621f2…", "kind": "identity" },
    { "from_type": "CounterState", "from": "ab46a898…", "to_type": "CounterState", "to": "c601e43d…", "kind": "user" }
  ]
}
```

The manifest is a projection of `ir.json` for quick consumption; when they disagree, `ir.json` wins. The copy embedded in the binary omits `bundle_hash`, `binary`, and `build`, which describe the artifact file itself. There is no `generation` field: generation numbers are assigned by the running host (§7.6).

**Canonical signature string.** Wherever a signature is compared as text (manifest `sig`, import tables, the platform manifest), it is written `fn <name>(<params>) caps [<caps>] -> <ret>`: parameters as `<mode> <type>` without names and without a mode word for by-value parameters, separated by `, `; the `caps [...]` part omitted when empty and sorted otherwise; types in canonical spelling. Examples: `fn zorn_clock_now_ns() caps [clock] -> u64`, `fn zorn_log_str(in str) caps [log] -> void`, `fn counter.step(inout CounterState, f64) -> void`. `imports` entries are `{ "name", "sig", "cap" }`.

### Compile-Time Layout Proof (`_Static_assert`)

`zorn-codegen-c` emits compile-time assertions for **every** struct, array, option, and field against the layout computed by `zorn-ir`, for both the new types and (in migrating bundles) the old types:

```c
_Static_assert(sizeof(zorn_t_CounterState) == 16, "IDL sizeof mismatch: CounterState");
_Static_assert(_Alignof(zorn_t_CounterState) == 8, "IDL alignof mismatch: CounterState");
_Static_assert(offsetof(zorn_t_CounterState, f_count) == 0, "IDL offsetof mismatch: CounterState.count");
```

If the C compiler disagrees with the IDL by one byte, compilation fails.

### Reflection Tables

The same layout facts are emitted as static C tables (`zorn_type_desc_t`, §7.1) reachable from the cell descriptor. The host walks these tables to serialize, address (`state --path`), clone, destroy, and checkpoint state. No per-cell serializer or clone function is generated.

### Optional navigation projections (A86)

Static navigation can be derived from checked IR and its canonical rendering. An optional index is scoped to the full `ir_hash`. Verify its source ranges and typed identities against those inputs before serving it. Renderer observations and asset revisions live separately, scoped as in §8.8. These projections are outside the required bundle, manifest, ABI, layout proofs and checkpoint format. They supply no verifier facts or authority. Rebuild a missing index from the checked program. A local store may instead serve an index that was verified when it was published, as §8.8.1 specifies. Handle missing renderer evidence as specified in §8.8.

Workspace locations may come only from an explicitly opened local source map. The local tool must check the current workspace inputs, rebuild their canonical projection, match the full `ir_hash`, and verify the corresponding authored ranges through the checked parse/composition and canonical rendering (§10.1). Return locations only for verified mappings as workspace-relative paths and half-open UTF-8 byte ranges in those inputs. An absent, stale or unmappable entry leaves the canonical span usable by itself. A bundle, renderer or delegated request cannot supply workspace paths for disclosure or ask the host to open a path.

### Reusing native build work (A90)

A reusable generated fragment must key every input it reads, including the checked body and signatures, old and new layouts, lowered imports and their slot assignments, wrappers or helper bodies seen by the generator, and code generation policy. Keep whole-program metadata out of reusable fragments where possible. If a fragment embeds a source site, layout assertion or table index, key the exact emitted input or regenerate it. Assemble fresh canonical source, IR, reflection, trap tables, manifest and descriptor for the current candidate, including the exact base and migration.

An object fragment key includes the exact compiler input, including transitively read headers and macros, effective flags in argument order, target ABI and features, and the identity of the compiler, assembler and any codegen plugins. Include the build profile, instrumentation, and identities of any host/provider inputs used to generate or compile it. Pin or fingerprint other compiler-visible inputs (for example compiler search paths and environment), or use the cold path. Link inputs include linker identity, flags, libraries and link order. A change to link-only inputs need not discard independent fragments. Scope profile facts to the linked host and providers, compiler runtime, and execution ABI. Debug or sanitizer results do not qualify another profile.

Each candidate is a newly linked, self-contained generation. Reassemble its deterministic C projection and apply the same layout assertions and checked-code contract. Qualify allowed imports and symbols and both native stack bounds on the **final linked object** with current host/profile evidence, including wrappers, unchecked calls and linker transformations. Per-fragment stack reports cannot establish those bounds. Use the existing bundle/descriptor hashes and publication rules. The host privately stages and loads the binary, then repeats the descriptor/ABI/cell identity, requested IR and both base hashes, state and migration identity, resolved import signatures and capability gates (§§7.3, 7.9). Candidate allocation, pre-commit invariants, probation and durable commit or rollback follow §7.3 on every dispatch.

### Generated-Code Contract

Generated C must be a correct translation for *every* valid program, on every supported compiler version. Therefore:

- **Headers:** only `zorn_rt.h` (which itself includes `<float.h> <stdatomic.h> <stdbool.h> <stddef.h> <stdint.h>`). No libc calls are written by the generator; the C compiler may emit calls to the few helpers listed under *Symbols*. Everything else goes through the host API or import slots.
- **Arithmetic:** every integer operation, shift, cast, index, and division goes through the checked inline helpers of `zorn_rt.h` (§7.1), never a raw C operator on a narrower-than-`int` or signed operand. Operands and arguments are sequenced into temporaries so that C's unspecified evaluation order cannot be observed.
- **Names:** every user identifier is mangled with a prefix so no user name can collide with a C keyword or reserved identifier, and the mapping is injective: types `zorn_t_<Name>`, free functions `zorn_fn_<name>`, cell functions `zorn_ce_<len>_<cell>_<name>` (`<len>` is the length of the cell name, so `fn counter.step` and a free `fn counter_step` cannot collide), module types `zorn_tm_<len>_<module>_<Name>` and module functions `zorn_fm_<len>_<module>_<name>` (§10.6.6; base-program module types in a migration `zorn_om_<len>_<module>_<Name>_<hash8>`), fields `f_<name>`, locals `v_<name>`; compiler temporaries use a prefix no user name can have (`t<N>_`).
- **Symbols:** compiled with `-fvisibility=hidden`; the only exported symbol is `zorn_cell_describe` (or `zorn_unit_describe`). The only permitted undefined symbols are `memcpy memmove memset memcmp __stack_chk_fail` and the toolchain's weak start-up symbols. This is asserted by a build-time test.
- **Flags:** `-std=c17 -O2 -fPIC -shared -fvisibility=hidden -fno-strict-aliasing -ffp-contract=off -Wall -Wextra -Wpedantic -Werror`.
- **Native stack qualification:** For each final object (including wrappers, migration and eval/exec units), bound two distances for every checked activation: from its sampled frame address to its lowest native stack access, and to the next checked callee's frame address. Both must fit **F = 256 KiB**. Include spills, outgoing arguments, aggregate return storage, alignment, red zones, saved registers and return addresses. Fold unchecked generated helpers into their caller. Treat the guard's dispatch to the first wrapper as a checked call too. Inlining is allowed only if the resulting check intervals satisfy the same bounds; unchecked recursive cycles are not allowed.
- Qualification is specific to the target ABI, compiler, optimisation/instrumentation flags and linked host/provider build. Use compiler stack-usage data from that object plus ABI call costs and transitive unchecked call edges. If a report omits outgoing arguments, has unknown dynamic usage, or a call target is unresolved, bound it from the final machine code or reject it; a sampled high-water mark is not a bound. Account for checks/traps and compiler-inserted calls even in a prologue. A host profile must bound the entire additional stack used by any native service, including its libc, linker and instrumentation callees, by **H = 256 KiB**; resolve imports before entry and prohibit native callbacks into cells. An unknown profile is `E_TARGET_UNSUPPORTED`; failure to establish the bound for generated code in a supported profile is `E_CC_FAILED`. Sanitizer tests do not qualify an uninstrumented binary or vice versa.
- **Warning policy:** warnings that describe the *user's program* rather than a code-generation defect are disabled by a fixed pragma block at the top of every generated file (unused parameters, variables, and functions; infinite recursion; tautological and type-limit comparisons; redundant parentheses; self-assignment; maybe-uninitialized; over-length string literals, which the embedded IR and source always are). A valid program must never fail to build because of a C warning: the canonical `counter.step` does not use `dt`, and that alone fails `-Werror=unused-parameter`. The compiler reports the useful ones itself as structured warnings (`W_UNUSED_VARIABLE`, `W_UNUSED_PARAM`, `W_CAP_UNUSED`).

---

## 7. Runtime Architecture, Quiescent Swap, Faults & Rollback

The runtime (`runtime/`) is warning-free **C17** (`-std=c17 -Wall -Wextra -Wpedantic -Werror`) with **zero third-party dependencies** (libc, libdl, libpthread, libm only).

### 7.1 Runtime ABI (`ZORN_RT_ABI_VERSION = 1`)

`runtime/include/zorn_rt.h` is the complete contract between generated code and the host. It is normative; this section is its summary.

**Context passing.** Every generated function takes `zorn_ctx_t *ctx` as its first parameter. Cell code has no globals and no thread-local storage, so several cell instances can share one process and one code image, and the design carries over to a freestanding kernel.

```c
typedef struct zorn_ctx {
    const zorn_host_api_t *api;         /* host services */
    _Atomic uint32_t     poll;        /* nonzero => call api->safepoint at the next safepoint */
    volatile uint32_t    reserved;    /* active invariant index + 1; zero when unset */
    uintptr_t            stack_limit; /* minimum passing frame address, including §7.4 reserve */
    const zorn_fnptr_t    *imports;     /* resolved imports of the running generation */
    void                *host;        /* host-private: allocation domain, jump buffer, ... */
} zorn_ctx_t;

typedef void (*zorn_fnptr_t)(void);     /* generic function pointer; cast to the real type before the call */

typedef struct zorn_host_api {
    uint32_t abi_version, api_size;
    void        (*trap)(zorn_ctx_t *, uint32_t code, uint32_t site);    /* never returns */
    void        (*safepoint)(zorn_ctx_t *, uint32_t site);               /* returns or traps */
    void        (*arena_init)(zorn_ctx_t *, zorn_arena_t *, uint32_t elem_size, uint32_t elem_align);
    void        (*arena_destroy)(zorn_ctx_t *, zorn_arena_t *);
    zorn_handle_t (*arena_alloc)(zorn_ctx_t *, zorn_arena_t *, const void *elem, uint32_t elem_size, uint32_t site);
    bool        (*arena_free)(zorn_ctx_t *, zorn_arena_t *, zorn_handle_t);
    void        (*arena_clone_shape)(zorn_ctx_t *, const zorn_arena_t *src, zorn_arena_t *dst,
                                     uint32_t elem_size, uint32_t elem_align, uint32_t site);
    /* A62 additive tail (byte buffers, §10.6.2) */
    void        (*bytes_grow)(zorn_ctx_t *, zorn_bytes_t *, uint32_t site);       /* cap > len afterwards, or TRAP_OOM */
    void        (*bytes_destroy)(zorn_ctx_t *, zorn_bytes_t *);
    void        (*bytes_clone)(zorn_ctx_t *, const zorn_bytes_t *src, zorn_bytes_t *dst, uint32_t site);
    /* A69 additive tail (typed sequences, §10.6.8) */
    void       *(*seq_append)(zorn_ctx_t *, zorn_seq_t *, size_t elem_size, uint32_t site);
    void        (*seq_remove)(zorn_ctx_t *, zorn_seq_t *, size_t index, size_t elem_size, void *out, uint32_t site);
} zorn_host_api_t;
```

`_Noreturn` cannot be applied to a function pointer member, so the header wraps `api->trap` in `static inline _Noreturn void zorn_trap(...)`.

**Data layouts** (fixed for ABI 1, asserted in the header):

```c
typedef struct zorn_handle { uint32_t index; uint32_t gen; } zorn_handle_t;        /* 8 bytes, align 4 */
typedef struct zorn_str    { const char *ptr; size_t len; } zorn_str_t;
typedef struct zorn_arena {
    void     *slots;      /* cap * stride bytes */
    uint32_t *gens;       /* per-slot generation: odd = occupied, even = free, 0 = never used */
    uint32_t  cap;        /* allocated slots */
    uint32_t  high;       /* slots [0, high) have been used at least once */
    uint32_t  len;        /* occupied slots */
    uint32_t  free_head;  /* LIFO free list head, or ZORN_ARENA_NIL */
    uint32_t  stride;     /* round_up(max(elem_size, 4), max(elem_align, 4)) */
    uint32_t  align;
} zorn_arena_t;                                                                  /* 40 bytes, align 8 */
typedef struct zorn_bytes {
    uint8_t  *data;       /* NULL iff cap == 0 */
    uint32_t  len;        /* bytes [0, len) are the value */
    uint32_t  cap;
} zorn_bytes_t;                                                                  /* 16 bytes, align 8 (A62) */
typedef zorn_bytes_t zorn_seq_t; /* len and cap count elements, not bytes (A69) */
```

A free slot stores the index of the next free slot in its first four bytes.

**Inline helpers** provided by the header for generated code: `zorn_trap`, `zorn_safepoint`, `zorn_stack_check` (called at every function entry, followed by `zorn_safepoint`; uses the frame address, not the address of a local, so it is correct under AddressSanitizer), `zorn_arena_live`, `zorn_arena_slot`, `zorn_arena_at`, the byte buffer operations `zorn_bytes_push`, `zorn_bytes_get`, `zorn_bytes_set`, `zorn_bytes_len` and `zorn_bytes_clear` (A62), and one helper per operation and integer type for arithmetic (`zorn_add_i64`, `zorn_div_u32`, `zorn_neg_i8`), shifts (`zorn_shl_i32`), wrapping arithmetic (`zorn_wrapping_add_u8`), bitwise operations (`zorn_and_i16`, `zorn_not_u8`), checked casts (`zorn_cast_i64_to_u8`, `zorn_cast_f64_to_i32`, `zorn_cast_u32_to_enum`), modular truncation (`zorn_trunc_u64_to_i8`), and the chunk end of a strip-mined counted loop (`zorn_strip_end_u64`, §7.4). Generated code never applies a raw C operator to an integer: narrow operands are promoted to `int` by C, and bitwise operations and narrowing conversions of signed values are implementation-defined. Hot paths (generation check, element address, arithmetic) are inline; cold paths (growth, free, initialization) go through `zorn_host_api_t`. The call into `api->trap` is made from a small out-of-line helper marked cold, and the tests that reach a trap or a safepoint call are marked unlikely, so that the checked hot path is laid out as straight-line code.

**Reflection and fault tables:**

```c
typedef struct zorn_field_desc { const char *name; uint32_t type; uint32_t offset; } zorn_field_desc_t;
typedef struct zorn_type_desc {
    uint32_t kind;                    /* ZORN_K_BOOL … ZORN_K_F64, ZORN_K_ENUM, ZORN_K_STRUCT, ZORN_K_ARRAY,
                                         ZORN_K_OPTION, ZORN_K_HANDLE, ZORN_K_ARENA, ZORN_K_BYTES (A62),
                                         ZORN_K_PAYLOAD_ENUM (§10.6.3), ZORN_K_SEQ (§10.6.8) */
    uint32_t size, align, is_copy;
    const char *name, *type_hash;
    uint32_t elem;                    /* ARRAY / OPTION / HANDLE / ARENA: element type index */
    uint32_t count;                   /* ARRAY: length; STRUCT: fields; ENUM: variants */
    uint32_t payload_offset;          /* OPTION: offset of the payload; the tag is a u8 at offset 0 */
    const zorn_field_desc_t *fields;    /* STRUCT */
    const char *const *variants;      /* ENUM */
} zorn_type_desc_t;
typedef struct zorn_trap_site { const char *fn; uint32_t line, col; const char *what; } zorn_trap_site_t;
typedef struct zorn_import    { const char *name, *sig, *cap; } zorn_import_t;  /* cap == NULL: pure */
```

**Cell descriptor.** Every cell `.so` exports exactly one symbol:

```c
const zorn_cell_descriptor_t *zorn_cell_describe(void);

typedef struct zorn_cell_descriptor {
    uint32_t abi_version, descriptor_size;
    const char *cell_name;
    const char *ir_hash;              /* this program */
    const char *base_ir_hash;         /* program this bundle was verified against; NULL if built from scratch */
    const char *state_type_hash;
    const char *manifest_json, *ir_json, *source_zorn;   /* ir.json and source.zorn verbatim; the manifest without its artifact fields (§6) */
    const zorn_type_desc_t *types;      uint32_t type_count, state_type;
    const zorn_trap_site_t *trap_sites; uint32_t trap_site_count;
    const zorn_import_t *imports;       uint32_t import_count;
    const char *const *caps;          uint32_t cap_count;
    const char *const *invariants;    uint32_t invariant_count;      /* source text */
    void    (*init)(zorn_ctx_t *, void *state_out);
    void    (*step)(zorn_ctx_t *, void *state, double dt);
    void    (*destroy)(zorn_ctx_t *, void *state);                     /* NULL if absent */
    int32_t (*check_invariants)(zorn_ctx_t *, const void *state);      /* -1, or index of the first violated invariant */
    const char *migrate_from_hash;                                    /* NULL for code-only bundles */
    void    (*migrate)(zorn_ctx_t *, const void *old_state, void *new_state);
    /* additive tail (A110); descriptor_size gates access */
    const zorn_callback_target_t *callbacks;                          /* NULL if callback_count == 0 */
    uint32_t callback_count;
} zorn_cell_descriptor_t;

typedef struct zorn_callback_target {
    const char *name, *sig;                                           /* verified stateless function and its scalar signature */
    void (*invoke)(zorn_ctx_t *, const void *const *args, void *result);
} zorn_callback_target_t;
```

`descriptor_size` is either `sizeof(zorn_cell_descriptor_t)` or `offsetof(zorn_cell_descriptor_t, callbacks)` for a descriptor without the callback tail; the host reads `callbacks` and `callback_count` only when `descriptor_size` covers them. The code generator always emits the full size and sets `callbacks` only for a cell with `caps [native]` (§2.3, A110).

All hooks may trap; the host always calls them under its guard. Imports receive `zorn_ctx_t *` as their first argument and are called through `ctx->imports[i]` cast to the import's C type: integer and float parameters and results map to the fixed-width C types (`uint64_t`, `double`, …), `bool` to `bool`, `in str` to `zorn_str_t` passed by value, `void` to `void`.

**Trap codes** are `uint32_t` constants named `ZORN_TRAP_<NAME>` for the `TRAP_<NAME>` of §4.8, numbered from 1 in this order: `INT_OVERFLOW, DIV_ZERO, SHIFT_RANGE, CAST_RANGE, INDEX_OOB, STALE_HANDLE, UNWRAP_NONE, ASSERT, OOM, STACK_OVERFLOW, DEADLINE, INTERRUPT, INVALID_STATE`. Tier-2 events (§7.4) are reported as `ZORN_TRAP_SIGNAL_BASE (100) + signal number`.

### 7.2 Hot Path

```c
while (host->running) {
    /* update point: one predicted-not-taken atomic load */
    if (atomic_load_explicit(&host->pending, memory_order_acquire)) {
        zorn_host_service_requests(host);            /* inspect, state, eval, patch, rollback, ... */
    }
    if (host->status == ZORN_RUNNING) {
        zorn_guard_result_t r;
        zorn_guard_run(host->guard, call_step, host, host->step_deadline_ms, &r);
        if (r.kind == ZORN_GUARD_OK) host->tick_count++;
        else zorn_host_fault(host, &r);              /* park / exit / restore (§7.5) */
    }
    zorn_host_wait_next_tick(host);                  /* wakes early when a request arrives */
}
```

`zorn_guard_run` arms a jump buffer with `sigsetjmp(env, 0)` inside its own frame — no system call — calls the function, and disarms; a trap `longjmp`s back into that frame (the buffer never outlives the function that set it).

`dt` is in **seconds**. By default it is the nominal tick period (`tick_ms / 1000`), so runs are reproducible. With `--dt measured`, the first scheduled step uses nominal `dt`; subsequent scheduled steps use the time since the previous step started, clamped to `[0, 10 × nominal]`. Explicit `tick` requests and probation steps always use nominal `dt`. If `init` traps or the invariants fail after `init`, there is no state to park: start-up fails with `E_INIT_FAILED` and a non-zero exit status.

### 7.3 Atomic Swap State Machine

A standalone or legacy private `patch` request carries `so_path`, `ir_hash`, `base_ir_hash`, `probation_ticks` (default 1, may be 0), `deadline_ms` (default 200), `snapshot` (`full` | `none`, default `full`), optional `grant` list, and `note`. The request is queued; at the next update point the cell thread copies the binary into the process's private generation directory (§7.9) and runs:

1. **Load & ABI gate.** `dlopen` the private copy; resolve `zorn_cell_describe`; require `abi_version`, `descriptor_size`, and `cell_name` to match; require the loaded descriptor's `ir_hash` to equal the request's `ir_hash` (the loaded image is the one that was submitted, not a stale one).
2. **Lineage, import & capability gates.** Require `request.base_ir_hash == active->ir_hash` **and** `new->base_ir_hash == active->ir_hash` (`E_PATCH_STALE_BASE`). Require a migration whenever the root state hash changes. Whenever `new->migrate` is present, including a same-schema repair, require `new->migrate_from_hash == active->state_type_hash`. A code-only descriptor has both migration fields null. An inconsistent descriptor fails with `E_STATE_HASH_MISMATCH` before candidate allocation. Resolve every import against the platform table by name and canonical signature (`E_IMPORT_UNAVAILABLE`), and require every import capability and every declared cap to be granted (`E_CAP_NOT_GRANTED`).
3. **Candidate state.**
   - *Migrating swap* (`new->migrate != NULL`): create a new allocation domain and run `new->migrate(ctx, old_state, new_state)` under the guard with `deadline_ms`. The old state is read-only and **is the rollback snapshot**; nothing is cloned.
   - *Code-only swap*: with `snapshot: full`, clone the live state into a new domain (reflective clone); the candidate is the live state in place. A code-only request with `snapshot: none` requires `probation_ticks: 0`. Reject any positive count with `E_BAD_REQUEST` before activation. With zero ticks both the candidate and the previous generation use the unchanged live state.
   - A trap or timeout here rejects the patch (`E_MIGRATION_TRAP`, `E_MIGRATION_TIMEOUT`); the active generation is untouched.
4. **Pre-commit invariant gate.** `new->check_invariants` on the candidate, under the guard. A violation rejects the patch (`E_INVARIANT_VIOLATION` with the invariant's text) before any new `step` has run.
5. **Activate & probation.** Make `new` active under the next generation number. Run `probation_ticks` steps, each under the guard with `deadline_ms`, each followed by `check_invariants`.
6. **Outcome.**
   - *Success — commit:* after all vetoes pass, publish the candidate and any new grants together. With a store, §7.8 is the final commit decision, before publication or reply; keep the old code, state and grants available until then. The previous generation enters the history ring as `superseded` together with its snapshot. The reply's `result` is `{"old_gen", "new_gen", "migrated", "probation_ticks"}`.
   - *Failure* (trap, timeout, invariant): restore the previous generation on its pre-patch state, discard any superseded candidate state, record the attempt as `rolled_back` with the fault, unload the candidate. The reply is an error (`E_PROBATION_TRAP`, `E_PROBATION_TIMEOUT`, `E_INVARIANT_VIOLATION`) whose `details` contain `"rolled_back": true` and the fault record. The generation number of a failed attempt stays used: numbers are never reused.

A patch refused by gates 1–4 never became active: it gets no generation number, its error `details` contain `"rolled_back": false`, and it is recorded in the history as `rejected`. A trap raised while evaluating an invariant counts as a violation of that invariant, with the trap in `details`.

Rollback restores cell-owned state when a snapshot exists; it never retracts a delivered log line. The v0.1 log imports stage their records during a guarded activation, and the host delivers them when that activation ends, whatever its outcome (§8.5). A log line issued during migration, an invariant check, probation or an `exec` therefore remains observable if the operation later fails. The same boundary applies to manual snapshot rollback.

A parked cell (§7.5) can be patched; a successful patch resumes it except for fenced binary publication (A115). Managed wire 3 uses a sealed private transfer in place of `so_path` and also gates on the exact active store commit (§8.5.1).

#### Retained staging: `stage`, `publish`, `abort` (A113)

A supervisor that must preview a candidate before a live swap uses the retained
candidate methods instead of `patch`. They split the §7.3 state machine without
changing its gates:

1. **`stage`** runs the load, lineage, import and capability gates (1–3) and
   builds the candidate state: a migrating candidate runs `migrate` into a
   fresh domain; a code-only candidate is a reflective clone of the live state.
   The pre-commit invariant gate (4) runs on that private instance. It then runs
   up to `trial_ticks` bounded steps on the private instance, each followed by
   the invariant gate, and returns a candidate ID plus a structured trial
   result. The active generation, its state, grants, status, tick, history and
   store are untouched; the candidate consumes a slot (at most
   `ZORN_HOST_CANDIDATES_MAX`) until `publish` or `abort`.
2. **`publish`** rechecks the exact base: the staged generation and IR still
   active, the grant set unchanged, and the supplied base commit, cursor, epoch
   and IR hash equal to the pins taken by `stage`. It applies bounded
   `catch_up_batches` while running `active.tick - candidate.tick` catch-up
   steps (bounded by `catch_up_ticks`, at most `ZORN_HOST_CATCHUP_TICKS_MAX`),
   refuses `E_CATCH_UP_EXCEEDED` if either budget is crossed, checks invariants
   again, then commits code, state and grants together under one generation
   through the normal veto/store/publish tail. The old generation's state
   becomes its rollback snapshot, and the shell process is unchanged.
3. **`abort`** releases the candidate's instance, code reference, grants and
   slot and records the attempt as `rejected` with `E_ABORTED`. A published
   candidate cannot be aborted.

A trial never contacts a provider endpoint. While the host runs candidate steps
it sets the trial seam (`zorn_host_trial_active`): a bounded provider reads the
pinned replay batches supplied with `stage`/`publish` instead of its live
socket, treats `submit` as trial output captured by the host, reports the pinned
epoch, and simulates `close` without touching the live session. The trial result
carries the number of captured submissions, the reflective state digest and the
bounded output digest. This is what makes a cloned candidate safe when its state
still names the live generation's handles.

A `publish` receipt stores the candidate ID, the generation and commit, the IR
and state type hashes, the trial digest, the base commit, cursor, epoch and the
replayed flag, under an optional idempotency key and the candidate ID. A retry
with either key returns the stored receipt with `replayed: true` and performs
no second commit. A failed publish leaves the active generation and the
retained candidate intact; only a successful commit or an abort consumes the
slot.

#### Binary desktop trials (A114)

The private host control channel offers `trial_protocol`. A supervisor requiring
`zorn.trial/v1` checks the version and limits before staging. The legacy array
of text batches remains available. The binary form uses a different JSON type
so an older host rejects it even when the packet list is empty.

- Supply `trial_batches` as `{"protocol":"zorn.trial/v1","packets":["AP8="]}`.
  Each entry encodes one nonempty opaque packet with canonical padded RFC 4648
  base64. Count at most 64 packets and 262144 **decoded** bytes across stage and
  catch-up combined. Every packet must fit the receiving provider buffer and
  be read during the requested steps. Preserve order and packet boundaries.
- Binary trials admit pure and desktop imports only. The host captures each
  desktop submit separately, with the same count and byte limits per pass and
  the provider's per-call budgets. An overflow fails the entire pass, even
  when the cell handles the immediate refusal. The binary output digest is
  SHA-256 over each little-endian u32 length followed by its bytes, in order.
- In addition to the trial metadata, return `protocol`, candidate `ir_hash`
  and a fresh host-local `trial_id`. The pin for `trial_output`, `catch_up`
  and binary `publish` consists of `candidate_id`, `trial_id`, `base_commit`,
  `base_ir_hash`, `cursor` and `epoch`. Recheck the retained generation and
  grant set at each operation. The supervisor owns the meaning and continuity
  of the event cursor. It checks the resulting proposals against that cursor.
- `catch_up` takes the current pin, `to_cursor`, the binary packet object as
  `catch_up_batches`, and an exact positive step count `catch_up_ticks`.
  The new cursor cannot decrease or advance without input. The count must
  cover any live tick lag and fit the cumulative 256-step catch-up budget.
  Run on a fresh clone of the retained state. Success replaces its state and
  capture together and returns a fresh trial result, even at the same cursor.
  Failure leaves the previous pair available. `trial_output` reads only the
  current pass and includes all submissions of that pass in `packets`.
- Binary `publish` takes no additional replay. A stale pass or a live tick
  after the last private pass requires reconciliation before publication.
  Include `trial_id` and the final output digest in the idempotent receipt.
  Release the capture on abort, publication or host destruction. No trial
  bytes are copied into history, receipts or the delegated methods.
- With `trial_protocol.parked_publish_paused: true`, successful binary
  publication from a parked cell leaves the repaired generation paused.
  The operator confirms external activation before invariant-checked
  `resume`. A receipt replay never changes scheduling status.

This enables Sturm to validate a changed window's actual candidate proposals
before activation. The host owns bounded copies outside the cell, with no
change to IR, live schema, borrows, grants or checkpoints. Replay supplies
the ordered inputs and pinned epoch through the existing desktop capability.
Aborting never closes or replaces the active provider connection.

### 7.4 Fault Model: Three Tiers

"Never crash the host on a bad patch" is delivered by three mechanisms with different strengths. The design never claims more than each can give.

**Tier 1 — language traps (sound).** Every fault that verified `zorn` code can cause is a trap of §4.8: a synchronous call to `api->trap` at a point where no runtime or libc function is active. The host implements it as a `longjmp` back to the guard. Because all of a cell's allocations belong to an allocation domain (§7.7), no unwinding is needed for memory. Tier 1 uses no signals and works identically in a freestanding environment.

*Safepoints.* Generated code polls `ctx->poll` at every function entry and in every loop (one relaxed atomic load and a predicted-not-taken branch). Both are needed: loop-free code can still run practically forever through branching recursion (`f(n) = f(n-1) + f(n-1)`) without ever exhausting the stack. A `while` loop polls on every back-edge, except a recognized monotone counted `while` (A84). A counted loop (`for i in lo..hi`, `for h in handles(...)`) is *strip-mined* with K = 4096: a range whose bounds are integer literals and whose trip count is at most K polls once before its first iteration and has no back-edge poll; any other counted loop polls once per chunk of at most K iterations (the chunk end is `zorn_strip_end_<T>(i, hi, K)`, `min(hi, i + K)`). `continue` stays inside the chunk. An inner loop polls at least once per execution, so an enclosing loop still polls at least once per iteration of its own. The work between two polls is therefore bounded by K times the size of a function body. The poll inside a tight loop body blocked unrolling and vectorization and cost the `matrix` benchmark half its time; K keeps the poll negligible, lets a constant-length array loop of up to 4096 elements run as one plain loop, and keeps the unpolled work of a loop body without calls far below a millisecond. To stop a running entry, the host sets a flag: the watchdog thread sets `ZORN_POLL_DEADLINE` when a guarded call exceeds its deadline; the RPC thread sets `ZORN_POLL_INTERRUPT` on an `interrupt` request. The next safepoint raises the trap. The flag is cleared whenever a guarded call starts, and `interrupt` is a no-op when no guarded call is running, so a request can never hit a later, unrelated invocation. This is cooperative, so it is exact and safe. (Wasmtime's epoch interruption and Go's original preemption are the same technique; folding the entry poll into the stack-limit comparison as Go does is a later optimization.)

A recognized monotone counted `while` compares a local integer induction variable to a local integer bound or literal, and its straight-line body ends with the sole write to the induction variable: addition of an invariant stride for `<`/`<=`, or subtraction for `>`/`>=`. The bound and stride are direct local integer values or literals. Earlier body statements are limited to `let`, assignments and assertions; they cannot write the induction variable, bound or stride, transfer ownership, or pass an `inout` argument. When the stride is positive, the compiler may poll before each chunk of at most K iterations. A zero or negative stride retains one poll per iteration, as do all other `while` forms. The original condition's behavior, checked update, bounds checks, and evaluation order remain in effect; chunking cannot suppress a trap.

The same counted-loop rule applies when the compiler fills a fixed array for `[e; N]` or `[e; _]`: evaluate `e` once, then poll before each chunk of at most 4096 elements. In a live assignment an interrupted fill may have written a prefix; the ordinary park or rollback rules (§7.5) apply.

*Stack.* ABI 1 supports downward-growing stacks with a known writable interval `[low, high)` on the **executing cell thread**. The host can supply that interval itself: map a stack with inaccessible guard pages outside it and pass just the writable interval to `pthread_attr_setstack`. A platform thread-bounds query is equivalent only if it excludes guard pages. Never estimate `low` by subtracting a requested size from a creating frame. Unknown bounds, address overflow, or an undersized stack fail startup with `E_INIT_FAILED` before the first cell dispatch. The host's own bounded path from thread start to guarded dispatch must leave room for its frame and the trap path even if it admits no cell call.

Set `ctx->stack_limit = low + 2*F + H` (optionally higher for a smaller cell budget). Sample the physical frame address **in the checked activation**, including the armed dispatcher before its initial indirect call; on GCC/Clang use `__builtin_frame_address(0)` at the call site, not a local's address or an out-of-line helper's frame. If below the limit, synchronously raise `TRAP_STACK_OVERFLOW` at this site before executing the body or polling. Do not recover from a guard-page fault to implement this trap.

**Why two frames:** From a passing sample, entering the next callee can descend by `F`, including argument setup. That callee's prologue and frame accesses can descend by another `F` **before** its first check. Even there a full `H` remains for unchecked native calls, including the trap and jump back to the host. A passing callee renews the same argument; recursion depth need not be predicted. The first call uses the same induction base at dispatch. The constants are admission ceilings, not assumptions that every compiler, libc or sanitizer satisfies them.

**Tier 2 — signal backstop (best effort, tainted).** `SIGSEGV`, `SIGBUS`, `SIGFPE`, `SIGILL`, and `SIGABRT` cannot be caused by verified code. They indicate a bug in a native provider, in the code generator, or in the runtime. The host installs handlers (`SA_SIGINFO | SA_ONSTACK`) on an alternate signal stack and, if a guard is armed on that thread, `siglongjmp`s out and treats the event like a trap. Because the guard is armed without saving the signal mask, the host restores the thread's mask explicitly after landing; otherwise the signal would stay blocked and a second fault would kill the process. It then marks the process **`tainted`**, reports it in every `inspect`, and recommends a restart. If a deadline expires and no safepoint is reached within a grace period (the entry is stuck inside native code), the watchdog interrupts the thread with a dedicated signal (`SIGUSR2` by default) through the same path. Leaving a signal handler that interrupted arbitrary code is undefined by POSIX; this tier exists to keep the conversation with the agent alive, not as a guarantee.
The forced deadline uses the phase's timeout error (e.g. `E_STEP_TIMEOUT`, `E_MIGRATION_TIMEOUT`, or `E_PROBATION_TIMEOUT`), not a generic signal error. Its fault has `kind: "signal"`, `trap: "TRAP_DEADLINE"` and `forced: true`.

After a tier-2 signal the host checks the structure of the affected state and reports the result in `fault.validation`. If the live state fails validation, do not run cell code on it, traverse it, checkpoint it, or retain it as a snapshot. Allow metadata requests, shutdown, and recovery from an independent retained snapshot or validated durable checkpoint. Only successful replacement lifts this restriction; the process remains `tainted`. A fault on a discarded candidate does not invalidate the restored state.

**Tier 3 — process supervision (always works).** For anything else — `SIGKILL`, the OOM killer, power loss, a deadlock inside native code — the answer is the durable generation store and state checkpoints (§7.8): restart from the last committed generation and checkpoint.

### 7.5 Parked Cells: Faults Outside Probation

A trap, deadline, interrupt, or (when enabled) invariant violation in steady state does not kill the process and does not silently restart the cell. The cell becomes **parked**:

- `step` is no longer called. The state is left exactly as the trap found it — possibly mid-update, but structurally valid, because traps are synchronous.
- The fault is recorded and returned by `inspect`: kind, trap name, function, canonical source line and column, expression text, tick, generation, `tainted`.
- With structurally valid state, all control-plane methods keep working. The agent can inspect state, `eval`, repair it with `exec` or a patch carrying a `migrate`, `rollback`, or `resume`. Invalid state follows §7.4 instead.
- `resume` re-checks invariants and continues.

**Pausing and single-stepping.** `pause` stops stepping without a fault (status `paused`); `resume` continues. While a cell is paused, `tick` runs a given number of steps synchronously and returns after the last one (or with the fault that parked the cell). This gives an agent a single-step debugger — pause, `tick 1`, inspect, `eval` — and gives tests a deterministic way to observe the state after exactly *N* steps. `zorn-host --paused` starts in this state, after `init`.

**A failed `tick` is not transactional.** Manual steps run on the live state without a snapshot and are never undone. The batch stops at the first failing step; no later step runs. A step fault always parks the cell (`--on-fault exit` and `restore` apply only to scheduled steps), becomes the last fault, and creates no generation and no `history` entry (a store journals it as a `fault` record, §7.8). `details.ticks_run` counts the steps that completed without a fault *before* the failing one; their writes are kept. `details.fault.tick` is the live tick after the request, which `inspect` also reports:

| Failing step | Error | Live tick after the request | Writes of the failing step | Status |
|---|---|---|---|---|
| Trap, including `TRAP_INTERRUPT` and a tier-2 signal that is not a forced deadline (§7.4) | `E_STEP_TRAP` | start tick + `ticks_run` (a trapped step does not advance the tick) | kept up to the trap | `parked` |
| `--step-deadline-ms` exceeded, cooperative or forced | `E_STEP_TIMEOUT` | start tick + `ticks_run` | kept up to the safepoint or signal | `parked` |
| An invariant check scheduled by `--check-invariants` fails or traps after the step returned | `E_INVARIANT_VIOLATION` (`fault.kind: "invariant"`, `fault.phase: "step"`) | start tick + `ticks_run` + 1 (the step itself completed) | all kept | `parked` |

The `--check-invariants N` interval counts manual and scheduled steps alike. Resubmitting the same `tick` is never a retry: the reported steps and the faulting step's writes are already in the state, so inspect it first. After a tier-2 fault whose state fails validation, §7.4 applies. A step that reaches `--max-ticks` ends the batch successfully with fewer than `count` steps. If a periodic checkpoint (`--checkpoint-every`, §7.8) fails after a step, the batch stops with that store error: the completed step counts in `details.ticks_run` and the cell stays `paused` (an uncertain journal write stops service, §8.2).

The steady-state `--on-fault` policy is `park` (default), `exit`, or `restore`. For `restore`, first try the newest retained snapshot: restore its code, state **and tick** without probation (§7.6). After a commit without a snapshot, this target is older than the parent generation. If no snapshot can be restored, try the store's checkpoint fallback (§7.8). Either success leaves the cell `running`; if neither recovers it, park and retain the original fault for `inspect`.

`--check-invariants never | tick | <N>` controls steady-state invariant checking (default `never`; invariants are always checked after `init`, after migration, during probation, and on `resume`). `--step-deadline-ms` (default off) arms the watchdog for every step.

### 7.6 Generations, History, Rollback vs. Restore

- The host numbers generations monotonically from 1. A rollback creates a *new* generation number that runs older code; history is append-only. Each history entry records a monotonic `seq`, `gen`, `ir_hash`, `state_type_hash`, `kind` (`start` | `patch` | `rollback` | `exec`), `parent_gen`, `status` (`active` | `superseded` | `rolled_back` | `rejected` | `applied`), `timestamp` (integer milliseconds since the Unix epoch, 1970-01-01 00:00:00 UTC), and `note`. A rejected patch has `gen: null`. An `exec` entry carries the generation it ran on, status `applied`, and its source text; it does not create a generation.
- The **history ring** retains the code of the active generation and of the last 8 committed (`superseded`) generations, loaded and ready. Rolled-back and rejected candidates are unloaded immediately and occupy no slot. State snapshots are expensive, so they have their own budget: `--snapshots N` (default 1) retains at most `N` pre-commit snapshots, those of the `N` newest ring generations that still have one. `N` bounds memory, not age. A commit that takes no snapshot evicts nothing and leaves a gap: its superseded generation has none (`snapshot: false` in `inspect`), and older snapshots stay retained. Such commits are a code-only patch with `snapshot: none`, an on-fault restore, which discards the faulted state, and a commit whose parent state failed validation. A snapshot is freed when `N` newer snapshots exist or its generation leaves the ring.
- `rollback` has two modes. In **both**, an omitted `generation` selects the most recently superseded generation in the ring whose `ir_hash` differs from the active one. If there is no such target, or a named target is not retained, return `E_ROLLBACK_UNAVAILABLE`. Choose the target before checking mode-specific requirements; do not skip to another generation.
  - **`mode: code`** (default) — reactivate the target's code on the **current** state. Requires equal `state_type_hash` (`E_ROLLBACK_NEEDS_MIGRATION` otherwise: write a forward patch with a `migrate`, or use snapshot mode). Runs through the same invariant gate and probation as a patch, with the same `probation_ticks` and `deadline_ms` parameters and defaults.
  - **`mode: snapshot`** — restore the target's code **and** its snapshot (`E_ROLLBACK_UNAVAILABLE` if that snapshot is not retained). This discards changes and must be requested explicitly. The reply's `discarded_ticks` is `max(0, live_tick_before_rollback − snapshot_tick)`. Successful probation ticks advance the restored tick; they do not reduce the reported loss.
- Automatic rollback after a failed probation restores the pre-patch state for every admitted request (§7.3).
- A rollback's **parent** is the active commit it supersedes; its **target** supplies an older artifact, not a parent or a reverse migration. Code rollback never calls the target's `migrate`, even if the artifact contains one. A snapshot rollback restores the snapshot's tick along with its state; neither mode rewinds the generation allocator or revokes grants.

### 7.7 Allocation Domains

Every allocation made on behalf of a cell (arena buffers, the state block) is charged to an **allocation domain**. A state instance — live state, snapshot, migration candidate, eval scratch — owns one domain.

- Destroying a domain frees everything in it without walking the state. This is how a rejected candidate, a superseded snapshot, or the owned locals of a trapped invocation are reclaimed without unwinding.
- Every domain has a byte quota (`--mem-limit`, default unlimited, applied to each domain separately — so the live state, a snapshot, and a migration candidate may each use that much); exceeding it inside cell code is `TRAP_OOM`, not a system-wide failure. When the *host* cannot allocate while cloning or restoring (no cell code is running), the request fails with `E_OOM` and nothing changes. `inspect` reports bytes per domain.
- Restore charges the root block and reconstructed arena buffers to a fresh domain. A checkpoint supplies values, never allocation addresses or native buffer sizes.
- **Reclaiming after a trap.** When an invocation traps and the cell continues on the same live state (a parked cell, a failed `eval`), the abandoned call's owned locals are still charged to the domain. The host walks the state with the type tables, keeps the state block and the backing allocations of every reachable arena, byte buffer and sequence, including those owned by live sequence elements, and frees every other block of the domain. This is exact, runs only on the fault path, and is not a collector: nothing is traced while code runs.
- This is region-based memory management (*Tofte & Talpin*) applied at the granularity of a state instance.

### 7.8 Durable Generation Store & Checkpoints

**Three identities.** `ir_hash` names the running *program*, not its migration. `artifact_id` is the full lowercase SHA-256 of the bytes of the private, loaded `cell.so` (§7.9), not the client's filename or the compiler's `bundle_hash` (§6). A `commit_id` is the `seq` of a committed generation record, unique within this single-writer store. Its `parent_commit` is the previous active commit (`null` only at creation). Two commits can run the same artifact; two artifacts can have identical program and base hashes.

```text
$XDG_STATE_HOME/zorn/cells/<cell_name>/        (or --store DIR)
├── lock                         # exclusive for the host's lifetime; E_STORE_LOCKED
├── journal.ndjson               # authority: ordered, newline-terminated records
├── HEAD                         # cache: latest commit_id, decimal + newline
├── artifacts/<artifact_id>/     # immutable cell.so and embedded manifest.json, ir.json, source.zorn
└── checkpoints/<seq>.zornstate    # referenced by a journal record, never selected by filename alone
```

**Publication.** At an update point, stage and sync all referenced files, rename them into place and sync their directories (including newly created parent entries). Verify existing artifacts byte-for-byte before reuse; never replace a referenced object. Append the complete journal record plus newline to the existing durable journal, then `fsync` it. This is the commit point; replace `HEAD` via synced temp file, rename and directory sync as a cache update. A reply is never sent before the journal sync. The same prefix rule applies to checkpoints and other events. The single writer repairs an unterminated tail under the lock before appending again; malformed *terminated* records, non-increasing sequence numbers and broken parentage are errors, never a second history.

| Crash or I/O failure boundary | Recovery and live outcome |
|---|---|
| Before or during artifact/checkpoint write, rename or directory sync; objects complete but journal untouched | Previous commit. Ignore unreferenced files. A known pre-append failure vetoes publication (`E_STORE_WRITE`); the old state and grants survive. |
| Incomplete last journal line | Ignore its unterminated bytes; previous complete record wins. A complete invalid line is `E_STORE_CORRUPT`, not a torn tail. |
| Complete line written, before journal sync returns, or append/sync reports an uncertain result | No success or definite rollback reply. Stop the store writer and service without further mutations; reopen exclusively and sync the surviving valid prefix. The new commit wins **iff** its complete valid line survived; otherwise the parent wins. Never retry the repair on the client's behalf. |
| Journal synced, before/during `HEAD` write, rename or directory sync, including failed cache sync | New commit, even if `HEAD` is absent, old or torn. Rebuild the cache from the journal; no veto or rollback after commit. |
| After `HEAD` sync; reply lost | New commit exactly once. Inspect journal-backed `history` before retrying: a same-program repair can still pass the base-hash gate a second time. |

**Records and counters.** A generation commit records `gen`, parent, artifact, program and state hashes, transition (`start`, `patch`, `rollback-code`, `rollback-snapshot`), rollback target commit when applicable, resulting tick, full granted set and any checkpoint reference. Store-backed activation durably reserves the generation number before use; even a failed probation or crash consumes it. Reservations do not advance the active commit. Resume numbering above all surviving reservations/generations and `seq` above all surviving records. Rejected, rolled-back, fault and `exec` records are history, not commits. Only committed grants carry forward. Restart uses the stored grants; an explicit launch grant set that differs is `E_STORE_MISMATCH`, not a silent authority change.

The store keeps complete `exec` source in history and in the `skipped_exec` restart report. Each journal record is limited to 1,048,575 bytes before the newline, including metadata and JSON escaping. A store-backed `exec` whose encoded record exceeds that limit returns `E_STORE_WRITE` before running the unit. Reports retain `source_truncated: true` for older records written with truncated source.

**Managed intent and review objects** belong to the supervisor’s separate ledger (§8.5.1). Live canonical source remains part of the exact host artifact. The host journal keeps the same publication and record format under managed wire 3. In particular, its patch note contains only the proposal ID with the managed prefix. Neither source, upload progress nor an approval is added to a host record. Recovery validates artifacts and reads journal records in bounded buffers under the deployment’s resource limits.

**State anchors.** A checkpoint records its exact `commit_id`, generation, program and state hashes and tick; the journal binds it to its immutable file. Write one on request, every `--checkpoint-every N` ticks, and before `destroy` on clean shutdown. Also bind a **result checkpoint** in the commit record for the root and every snapshot rollback. A patch or code rollback needs one if any mutating invocation or state replacement occurred since the parent commit (including an ordinary step, `exec`, reinitialization, or a trap on live state), or if it ran any probation steps. Taking an optional checkpoint does not clear this condition. Thus recovery from an older valid checkpoint never runs a migration on an approximation of its actual input. Retain the anchors and artifacts needed on every path from a retained checkpoint to the active commit; retention of optional checkpoints cannot remove a required discontinuity.

**Restart.** With a file/bundle and a non-empty store, require its program hash to match the active record (`E_STORE_MISMATCH`) and use the *stored artifact*. With just a cell name use the stored artifact directly, but only if that name is the cell name in the head artifact's verified descriptor (`zorn run <cell-name> --store` passes it as `--expect-cell NAME`). Check it under the lock, before repairing the journal tail or `HEAD` and before `init`, restore or the ready line; a different name is `E_STORE_MISMATCH` and leaves the store unchanged. `--restore` selects the newest valid published checkpoint on the parent chain, then visits each child commit in order, even when hashes agree. Load its exact private artifact, verify digest, descriptor, recorded grants and imports. Install a bound result checkpoint when present; otherwise a patch passes the original lineage/source-type gates and runs its pure migration (if any) once under the guard, or carries the state across unchanged. Code rollback carries state across equal schemas; snapshot rollback requires its bound state, never an inverse migration. Validate state, invariants and counters before publishing the recovered head. A broken link, missing artifact or unrecoverable required anchor fails startup (`E_CHECKPOINT_LINEAGE_BROKEN`); a bad optional checkpoint may fall back to an older valid one. Replay never submits a live request, reserves a generation, repeats probation or effects, or appends a historical event.

Ordinary steps and `exec` after the last recoverable state are **not** replayed: restore its tick and report the skipped `exec` records, not a fabricated live tick. Without `--restore`, run `init` on the active code and publish a fresh checkpoint on that same commit (tick 0) before accepting work. Unlike restart, a live `--on-fault restore` checkpoint fallback replaces only the active generation's state. Publish that state as a new checkpoint at the **live tick**, not the earlier checkpoint tick; this is a new state anchor, not a rewrite of history.

**Recovery examples** (zero probation ticks). Start at generation 1, program P, checkpoint `count=2`. A P→P repair `+1` commits generation 2; a distinct P→P artifact `×2` commits generation 3. From that checkpoint follow the two parent links: `2 → 3 → 6`, stop at generation 3 despite three equal program hashes. Restarting again gives 6, not 12. For A→B→A the last A has B as parent, even if its artifact equals the first A. A code rollback to A on a compatible state keeps the current value; a snapshot rollback from B to an older A schema loads the recorded A snapshot under a **new** commit and generation. Neither rollback executes A's original incoming migration.

#### Checkpoint wire format (`ZRSTATE1`, ABI 1)

Every multibyte number is little-endian. Concatenate the following fields with **no** alignment, terminators or optional extensions. The trusted schema comes from the journal-selected artifact, never from the file.

| Bytes, in order | Contents |
|---|---|
| 8 | ASCII `ZRSTATE1` (format version 1, LP64 little-endian ABI 1) |
| `u16 n`, then `n` bytes | Exact UTF-8 `target.triple` from the manifest |
| Three `u64` | `commit_id`, `gen`, `tick` of this state anchor, not the checkpoint filename's sequence |
| 64 + 64 | Full lowercase ASCII hex `ir_hash`, then `state_type_hash` |
| `u64 m`, then `m` bytes | Length and encoding of exactly one root value |
| `u32` | CRC-32/ISO-HDLC over **all preceding bytes** (reflected polynomial `0xedb88320`, initial and final XOR `0xffffffff`); EOF follows |

Encode with the reflective walker at an update point. An integer uses its declared width (two's complement for signed; `usize` is 64 bits); a float uses its exact IEEE bits, including signed zero and NaN payloads. A `bool` is one byte, 0 or 1; an enum is its `u32` discriminant; a payload enum is its `u32` discriminant followed by the encoding of the active variant's payload, if that variant has one (§10.6.3). A handle is two `u32`s, index then generation; stale handles are values, not links to validate. Concatenate struct fields in declaration order and array elements in index order, without counts or padding. An option is one tag byte (`0` or `1`); only `1` is followed by its value.

An arena begins with `u32 high, free_head` (`NIL = 0xffffffff`). For each slot below `high`, in index order, write its `u32` generation:

| Generation | Bytes following it |
|---|---|
| Odd, below `NIL` | One recursively encoded occupied element |
| `0xfffffffe` | None: retired, never allocatable |
| Any other nonzero even | One `u32` next free index or `NIL` |
| `0` or `NIL` | Invalid below `high` |

`len` is the number of occupied slots. Capacity is 0 for `high == 0`; otherwise start at 8 and double, saturating at `0xfffffffe`, until capacity covers `high` (ABI 1 growth schedule). Slots at or above `high` start with generation zero. Stride and alignment come only from the element descriptor (§7.1). Never write either buffer pointer, spare slots, free-slot tails, struct padding or inactive payloads. Two states differing only in those bytes or addresses have identical encodings under the same anchor.

A byte buffer (A62) is a `u32 len` followed by exactly `len` raw bytes. Capacity and spare bytes are never written; the restored buffer has capacity `len` (no allocation for 0). Decoding checks `len <= remaining_bytes` before allocating and charges `len` bytes to the domain quota like an arena buffer.
A string (§10.6.18) uses the same byte length and encoding, but decoding also rejects ill-formed UTF-8 with `E_CHECKPOINT_INVALID`.
A sequence (§10.6.8) uses the same length prefix in elements, followed by their recursive encodings in index order. Restore validates the length and element encodings and charges the backing allocation to the domain; capacity is not serialized.

**Decode order.**

1. Use the immutable file bound by the journal. Bound each read by remaining file bytes using checked subtraction, including the variable header; require exact payload length and EOF, then verify CRC. Stream the checksum; no allocation based on the file length is necessary. A valid checksum is not structural validation.
2. Check magic, target against the verified manifest and host (`E_CHECKPOINT_TARGET` for a different target), and every anchor field against the journal. Only then interpret the payload with that artifact's type table. Reject invalid bools, option tags and enum discriminants. Check `high < NIL` and `high <= remaining_bytes / 4` before iterating or allocating; bounds-check each generation, link and occupied value. Require exact payload consumption.
3. Use checked counts, multiplication and addition for all native sizes, including `cap * stride`, `cap * sizeof(uint32_t)` and the cumulative root-plus-buffer charge. Enforce the domain quota before allocation. Build privately in zero-initialized, aligned domain storage; no file bytes are cast to native structs. For each arena, follow `free_head` only through in-range reusable slots, reading at most the number of reusable slots. Require termination at `NIL` after **exactly** that many links: this rejects cycles, omissions, and links to occupied or retired slots without a visited bitmap.
4. On malformed data return `E_CHECKPOINT_INVALID`; on insufficient quota or allocation failure return `E_OOM`. Discard the candidate on any failure; do not change the live domain, counters or journal. Only after complete structural validation may cell code run (the guarded invariant check); publish only on success. Optional-file fallback and required-anchor failures follow the restart rules above.

**Golden fixture.** Root fields in order: `z: f32`, `matrix: [[u16; 2]; 2]`, `maybe: Option<u32>`, `empty: Arena<u8>`, `slots: Arena<u16>`. Use target `x86_64-unknown-linux-gnu`, commit/generation/tick `1/1/7`, test hashes of 64 ASCII `1`s and 64 ASCII `2`s respectively. Payload length is 55; each row below continues the preceding bytes:

```text
00 00 00 80  01 00 02 00 03 00 04 00  00   # -0.0, [[1,2],[3,4]], None
00 00 00 00  ff ff ff ff                  # empty
04 00 00 00  02 00 00 00                  # slots: high 4, free head 2
02 00 00 00  ff ff ff ff                  # slot 0 free -> NIL
03 00 00 00  34 12                        # slot 1 occupied: 0x1234
04 00 00 00  00 00 00 00                  # slot 2 free -> 0
fe ff ff ff                               # slot 3 retired
```

The four trailer bytes are `1a b8 e2 fd`. Poison unused native bytes and relocate both buffers: the entire file must stay identical. Restore and allocate three times: expect `(index,gen)` = `(2,5)`, `(0,3)`, `(4,1)`. Negative fixtures: cut off the last payload byte; declare `m = UINT64_MAX`; append a byte; and, **with a recomputed CRC**, change the option tag to `2`, `high` to `NIL`, or slot 2's link to `2`, `1`, `3`, `4` or `NIL` (cycle, occupied, retired, out of range, omission). None may reach cell code. With the valid file, deny the second arena-buffer allocation: expect `E_OOM`, both partial allocations and the candidate root reclaimed as applicable, and the previous live state unchanged.

### 7.9 Code Loading Rules

Two failure modes of naive hot reloading were reproduced during design and are ruled out here:

1. `dlopen` of a path whose previous contents are still loaded returns the **old** image, silently.
2. Rewriting a loaded `.so` in place (as `cp` or a truncating write does) corrupts the running code and kills the process.

Therefore:
- The host loads code **only from its private generation directory** (`<runtime_dir>/host-<pid>.d/`, mode `0700`; the name does not contain the cell name, which is only known after the first image has been loaded from it), into which it copies each bundle under a unique name before loading. It never loads from a path a client controls.
- Bundle file names are content-addressed, and the builder writes via temporary file and `rename`.
- After loading, the host compares the descriptor's `ir_hash` with the one named in the request (gate 1 of §7.3).
- A generation is unloaded only when it leaves the history ring; every string the host keeps from a descriptor is copied first.

---

## 8. Agent Control Plane, Wire Protocol, Trust Model & Diagnostics

### 8.1 Runtime Discovery & Socket Paths
- Each **standalone** host listens on a private Unix domain socket (managed hosts have no listener, §8.5.1):
  - Directory: `$XDG_RUNTIME_DIR/zorn/` (fallback `/tmp/zorn-$UID/`; both overridden by `--socket-dir` or the environment variable `ZORN_RUNTIME_DIR`, which every `zorn` command honors when it looks for processes), created `0700`; the host verifies with `lstat` that it is a real directory owned by the current user.
  - Socket: `<dir>/<cell_name>-<pid>.sock`, mode `0600`, path length validated against `UNIX_PATH_MAX` (108).
  - The peer's uid is checked on every connection (`SO_PEERCRED`); other users are refused.
  - Sidecar: `<dir>/<cell_name>-<pid>.json` with only static facts `{ pid, cell_name, socket, started_at, project_dir, store_dir }` (`project_dir` is the host's working directory at launch; `store_dir` is null without a store). Everything dynamic comes from `inspect`.
  - Both are removed on exit; `zorn list` ignores and reaps sidecars of dead pids.

### 8.2 NDJSON Wire Protocol
One JSON object per line.

- Request: `{"v": 1, "id": "req-1", "method": "<method>", "params": { ... }}`
- Response: `{"v": 1, "id": "req-1", "ok": true, "result": { ... }}` or `{"v": 1, "id": "req-1", "ok": false, "error": { "code": "E_…", "message": "…", "details": { ... } }}`

For standalone and legacy private host requests, each request line may contain at most 1 MiB (1,048,576 bytes), **excluding** its terminating newline. All methods except `ping` and `interrupt` are executed by the cell thread at an update point, which makes them mutually atomic. If the cell does not reach an update point within the request timeout (host flag `--request-timeout-ms`, default 5000; a request may override it with a top-level `"timeout_ms"`), the reply is `E_CELL_BUSY` (use `interrupt`). Timeout and execution compete for ownership of the queued request. When timeout wins, the cell thread skips the request. When the cell thread wins, the reply reports the eventual outcome. `E_CELL_BUSY` guarantees the request made no change.

| Method | Purpose |
|--------|---------|
| `ping` | Liveness; answered by the RPC thread, reports how long the current step has been running. |
| `inspect` | Status (`running` / `paused` / `parked`), generation, `ir_hash`, `state_type_hash`, tick count, tick timing (including `last_step_start_ns` and `last_step_end_ns`, the host's `CLOCK_MONOTONIC` readings around the most recent step, or 0 before the first), memory per domain, declared and granted caps, last fault, `tainted`, `restart_advice` (a restart recommendation while the process is tainted, otherwise `null`), history summary; the full manifest unless `brief`. |
| `source` | The canonical `.zorn` (`format: "zorn"`) or `ir.json` (`format: "ir"`) of the running generation, with its `ir_hash`. |
| `state` | Typed JSON of the live state or of the sub-value at `path` (`count`, `parts`, `parts[3].pos`), with `offset` / `limit` for arrays and arenas (default limit 64) and optional `depth`. Never unbounded by default. |
| `patch` | §7.3. Blocks until commit or rollback. |
| `rollback` | §7.6: `{ "generation"?, "mode": "code" | "snapshot" }`. |
| `resume` | Leave the parked state after re-checking invariants, or the paused state. |
| `pause`, `tick` | §7.5: stop stepping; run `count` steps while paused. |
| `interrupt` | Request `TRAP_INTERRUPT` at the next safepoint; answered by the RPC thread. |
| `history` | Ordered generation history (§7.6); each entry's `timestamp` is Unix time in milliseconds. With a store, committed entries include `commit_id`, `parent_commit` and `artifact_id` across restarts (§7.8). |
| `eval`, `exec` | §8.6. |
| `checkpoint` | Write a checkpoint now (§7.8). |
| `shutdown` | Graceful stop, in this order: stop ticking; write the final checkpoint when a store is configured; run `destroy` under the guard for a running or paused cell (skip a parked cell, whose state may be mid-update); answer requests still queued with `E_SHUTTING_DOWN`; remove socket and sidecar. `SIGTERM` and `SIGINT` do the same. |

If the final checkpoint fails before journal publication, `shutdown` returns the store error without running `destroy`. The live cell stays paused (or parked); repair the store and retry. A signal reports the same failure on stderr and permits another shutdown request or signal. If the process must exit (`--max-ticks` or `--on-fault exit`), it exits 1 without `destroy` on checkpoint failure. An uncertain append or sync instead stops service without `destroy`, exits 1, and returns `E_STORE_WRITE` with `details.indeterminate: true` to the requesting client. Only journal recovery can determine which checkpoint survived.

Parameters (defaults in parentheses), results, and method-specific errors:

| Method | `params` | `result` | Errors |
|---|---|---|---|
| `ping` | — | `pid`, `cell_name`, `status`, `step_running_ms`, `queued` (number of requests waiting for the cell thread; excludes any request already executing) | |
| `inspect` | `brief` (false) | see above | |
| `source` | `format` (`"zorn"`) | `format`, `text`, `ir_hash` | |
| `state` | `path` (`""` = root), `offset` (0), `limit` (64), `depth` (unlimited) | `type`, `type_hash`, `value`, `truncated`, `total` (arrays and arenas) | `E_PATH_INVALID`, `E_PATH_NONE` |
| `patch` | `so_path`, `ir_hash`, `base_ir_hash`, `base_generation` (none), `frame_guard_nonce` (none), `probation_ticks` (1), `deadline_ms` (200), `snapshot` (`"full"`), `grant` (`[]`), `note` (`""`) | `old_gen`, `new_gen`, `migrated`, `probation_ticks` | gates: `E_LOAD_FAILED`, `E_ABI_MISMATCH`, `E_CELL_MISMATCH`, `E_BUNDLE_MISMATCH`, `E_PATCH_STALE_BASE`, `E_STATE_HASH_MISMATCH`, `E_IMPORT_UNAVAILABLE`, `E_CAP_NOT_GRANTED`, `E_NAVIGATION_STALE_SELECTION`; then `E_MIGRATION_TRAP`, `E_MIGRATION_TIMEOUT`, `E_INVARIANT_VIOLATION`, `E_PROBATION_TRAP`, `E_PROBATION_TIMEOUT`, `E_STORE_WRITE` |
| `trial_protocol` | — | `protocol`, `max_packets`, `max_bytes`, `max_trial_ticks`, `max_catch_up_ticks` | |
| `catch_up` | §7.3 binary pin, `to_cursor`, `catch_up_batches`, `catch_up_ticks` (1) | updated binary trial result | `E_CANDIDATE_UNKNOWN`, `E_PATCH_STALE_BASE`, `E_CATCH_UP_EXCEEDED`, trial errors |
| `trial_output` | §7.3 binary pin | binary trial result and `packets` | `E_CANDIDATE_UNKNOWN`, `E_PATCH_STALE_BASE` |
| `stage` | `candidate_id` (none), `so_path`, `ir_hash`, `base_ir_hash`, `base_generation`, `base_commit` (0), `cursor` (0), `epoch` (0), `trial_ticks` (1, at most 64), `deadline_ms` (200), `grant` (`[]`), `note` (`""`), `trial_batches` (`[]`) | `candidate_id`, `ran_ticks`, `tick`, `cursor`, `epoch`, `submissions`, `invariants`, `state_type_hash`, `state_digest`, `output_digest` | gates: the `patch` load/lineage/import/capability and invariant errors; then `E_TRIAL_TRAP`, `E_TRIAL_TIMEOUT`, `E_INVARIANT_VIOLATION`, `E_CATCH_UP_EXCEEDED`, `E_CANDIDATE_LIMIT` |
| `publish` | `candidate_id`, `base_commit`, `base_ir_hash`, `cursor`, `epoch`, `idempotency_key` (none), `deadline_ms` (200), `catch_up_ticks` (0 = the bound), `catch_up_batches` (`[]`) | `candidate_id`, `ir_hash`, `state_type_hash`, `trial_digest`, `old_gen`, `new_gen`, `commit_id`, `generation`, `base_commit`, `cursor`, `epoch`, `ran_ticks`, `replayed` | `E_PATCH_STALE_BASE` (generation, IR, grants, commit, cursor or epoch), `E_CANDIDATE_UNKNOWN`, `E_CATCH_UP_EXCEEDED`, `E_TRIAL_TRAP`, `E_TRIAL_TIMEOUT`, `E_INVARIANT_VIOLATION`, `E_IDEMPOTENCY_CONFLICT`, `E_STORE_WRITE` |
| `abort` | `candidate_id`, optional `trial_id` guard | `candidate_id`, `released` | `E_CANDIDATE_UNKNOWN`, `E_PATCH_STALE_BASE` |
| `rollback` | `generation` (see §7.6), `mode` (`"code"`), `probation_ticks` (1), `deadline_ms` (200) | `old_gen`, `new_gen`, `mode`, `discarded_ticks` (snapshot mode) | `E_ROLLBACK_NEEDS_MIGRATION`, `E_ROLLBACK_UNAVAILABLE`, `E_STORE_WRITE`, and the probation errors of `patch` |
| `resume` | — | `status` | `E_NOT_PARKED` (the cell is running), `E_INVARIANT_VIOLATION` |
| `pause` | — | `status`, `tick` | |
| `tick` | `count` (1) | `ticks_run`, `tick`, `status` | `E_NOT_PAUSED`; a failing step stops the batch, parks the cell and is returned as `E_STEP_TRAP`, `E_STEP_TIMEOUT` or `E_INVARIANT_VIOLATION` with `details.fault` and `details.ticks_run` (§7.5); `E_STORE_WRITE` with `details.ticks_run` when a periodic checkpoint fails. Completed steps are not undone. |
| `interrupt` | — | `interrupted` (false when no entry was running) | |
| `history` | — | `entries` | |
| `eval` | `so_path`, `base_ir_hash`, `base_generation` (none), `deadline_ms` (200) | `type`, `type_hash`, `value` | `E_LOAD_FAILED`, `E_ABI_MISMATCH`, `E_CELL_MISMATCH`, `E_UNIT_STALE_BASE`, `E_STATE_HASH_MISMATCH` (unit expects a different state type), `E_IMPORT_UNAVAILABLE`, `E_CAP_NOT_GRANTED`, `E_EVAL_TRAP`, `E_EVAL_TIMEOUT` |
| `exec` | as `eval`, plus optional `frame_guard_nonce` | as `eval` when the unit has a result, else empty | same pre-execution gates as `eval`, plus `E_NAVIGATION_STALE_SELECTION`; then `E_EXEC_TRAP`, `E_EXEC_TIMEOUT` or `E_INVARIANT_VIOLATION` with `details.restored` true on snapshot restoration; `E_STORE_WRITE` for record size or publication failure with a store |
| `observation_watermark` | `base_ir_hash`, `base_generation` | `sequence` | `E_UNIT_STALE_BASE`, `E_NAVIGATION_STALE_SELECTION` |
| `checkpoint` | — | `path`, `bytes`, `tick` | `E_NO_STORE`, `E_STORE_WRITE` |
| `shutdown` | — | — | `E_STORE_WRITE` on final checkpoint I/O failure |

An optional `base_generation` (A92) is checked in the cell thread before any other gate of `patch`, `eval` or `exec`: a different active generation is `E_PATCH_STALE_BASE` (recorded as a rejected attempt, like the other patch gates) or `E_UNIT_STALE_BASE` with `details.active_generation` and `details.request_generation`, and nothing runs. With `base_ir_hash` it pins the whole standalone base, including a same-IR repair.

The standalone-only `frame_guard_nonce` is a positive per-channel increasing `u64`. `ZORN_OBSERVATION_GUARD_FD` supplies the host an inherited connected private Unix `SOCK_SEQPACKET` endpoint, consumed and marked close-on-exec. After base and artifact gates and before execution or trial, the host sends one native-endian `u64` nonce and receives exactly three native-endian `u64`s `[nonce, status, sequence]`: status 0 refuses, status 1 accepts; sequence 0 selects ordinary retained-frame policy, otherwise it must equal the observed raw window's last accepted sequence. Replay, malformed packets, transport loss and a one-second timeout retire the channel; a refusal returns `E_NAVIGATION_STALE_SELECTION` with `details.reason: "frame"`. `observation_watermark` reads that authoritative sequence at the cell-thread update point only for a matching base and a live opted-in observed raw window; it does not infer a value from captured or presented frames.

Every method can also fail with `E_BAD_REQUEST`, `E_UNKNOWN_METHOD`, `E_CELL_BUSY`, `E_SHUTTING_DOWN`, or `E_OOM`. Fault-carrying errors put the fault record (trap name, function, line, column, expression text, or the violated invariant's text) in `details.fault`.
For an expression site, `function`, `line` and `column` locate the expression in the canonical source; `expr` carries the single-line UTF-8 prefix specified in §4.8.
A trapping invariant reports the active invariant's zero-based `invariant_index` and `invariant` text alongside the original trap site, including when the trap occurs in a helper.

Managed wire 3 uses bounded control frames and separate byte transfers (§8.5.1). The whole-text `source` and path-based `patch` above are legacy host methods. They are unavailable on a wire 3 channel.

After failed live-state validation, `state`, `resume`, `tick`, `eval`, `exec` (including `call`), `patch`, code-mode `rollback`, and `checkpoint` return `E_STATE_INVALID` before accessing the state. Snapshot-mode `rollback` remains available.

### 8.3 Unified CLI (`zorn`)

Every subcommand supports `--json` and then prints exactly one JSON object on stdout, on success and on failure:

```json
{ "ok": true,  "command": "check", "result": { }, "diagnostics": [ ] }
{ "ok": false, "command": "patch", "error": { "code": "E_…", "message": "…", "details": { } }, "diagnostics": [ ] }
```

Place global options such as `--json` and `--socket-dir` before the `--` separator. After the separator they are passed to the subcommand as positional arguments, so `zorn fmt -- --json` formats a file named `--json` without selecting JSON output.

The envelope requires a writable stdout. A write or flush failure such as a full output device is `E_IO` on stderr, exit 3; no complete artifact or envelope is promised in that case. An intentionally closed consumer pipe retains the command's original exit status. Failure to deliver a reply does not undo a command that already acted.

Standalone exit codes: `0` success; `1` verification or compile diagnostics (nothing was sent for execution); `2` usage error; `3` target not found or transport failure; `4` the process refused the request or rolled it back — a host gate, a migration or probation failure, a restored `exec`, a trapped `eval` — and continues unchanged (`error.details.rolled_back` tells whether new code had already been activated). The exception is `tick`, which is not transactional: steps that ran before the failure and the failing step's writes are kept, and a step fault parks the cell (§7.5); read `details.ticks_run` and `details.fault.tick` before running more steps. For managed commands, including verification on the supervisor, see §8.5.1. A run-once program that ran to its end, or to `exit(code)`, makes `zorn run` exit with the program's own status in both modes, with `ok: true` and `result.exit_status` in JSON mode (§10.6.5); `ok` is what tells that status apart from the CLI's own codes. The compiler never panics on user input.

```bash
zorn check <file.zorn>                     # full static verification
zorn fmt <file.zorn> [--check|--write]     # canonical lossless formatter
zorn ir <file.zorn> [--pseudocode]         # canonical IR + hashes
zorn build <file.zorn> [-o out.zornbundle]   # compile a cell bundle
zorn explain <CODE>                      # what a diagnostic or trap means and how to fix it
zorn doc [<topic> | topics | types [<filter>] | functions [<filter>] | examples [<topic>]]  # the language guide and reference (§8.3.1)
zorn run <file.zorn | bundle | cell> [--detach] [host flags, see below] [-- ARG...]
zorn list                                # discover running processes
zorn inspect <target> [--brief]
zorn source <target> [--ir]              # the code that is actually running
zorn query <target> symbols|calls|accesses|snippet|context ... # navigation without the whole program (§8.8.1)
zorn state <target> [--path P] [--limit N] [--offset N] [--depth N]
zorn eval <target> '<expr>'              # typed, pure query against live state
zorn exec <target> '<stmts>' [--returns T]             # verified one-shot state transaction
zorn call <target> <fn> [json-args...]   # invoke an entry function
zorn repl <target> [program.zorn]          # interactive session over these commands (§8.6.1)
zorn verify <target> <patch.zorn>          # dry-run a patch against the live program
zorn patch <target> <patch.zorn> [--probation-ticks N] [--deadline-ms N] [--snapshot full|none] [--grant caps] [--note TEXT]
zorn apply <target> <program.zorn> (--base HASH | --assume-current) [--migrate m.zorn] [--dry-run] [--emit-patch FILE]
zorn rollback <target> [--gen N] [--mode code|snapshot]
zorn resume <target>
zorn pause <target>
zorn tick <target> [N]                   # single-step a paused cell
zorn interrupt <target>
zorn history <target>
zorn checkpoint <target>
zorn stop <target>
```

The commands above are the qualified standalone surface. The v0.3 local `pack` and `diff` commands and the additional full-program input form are specified in §10.1; they add no managed method.

For offline inspection of a stopped cell's store (§7.8), use `zorn store`:

```bash
zorn store list DIR                  # commits and published checkpoints, including retention status
zorn store state DIR CHECKPOINT_SEQ  # the recorded value at this journal sequence
zorn store diff DIR FROM_GEN TO_GEN  # latest retained checkpoint in each generation
```

The reader takes a shared lock on the existing lock file. It neither repairs `HEAD` or the journal nor loads cell code. Unpublished files and an unterminated journal tail are ignored. `state` and `diff` verify the selected artifact, checkpoint CRC and anchor identity before decoding. A generation with no retained checkpoint has no offline value; the tool never substitutes another generation or runs a migration.

`diff --json` identifies both checkpoints (sequence, commit, generation, tick and hashes). Each `changes` entry has a `path` of field names and array indices, with `before` omitted for additions and `after` omitted for removals. Checkpoint values preserve float bits (`{"bits":"<hex>"}`) and arena allocation history (`free_head`, `slots` in index order with `gen` and, where applicable, `value` or `next`), so changes that affect future allocations remain visible.

The offline reader materializes each selected checkpoint in memory. Its inspection budget per checkpoint is 64 MiB of file data, one million values (including arena slots), and at most 128 nested descents. Exceeding that budget is `E_OOM`, not evidence of store corruption.

A `<target>` is a cell name, `<name>-<pid>`, a pid, or a socket path. An explicit socket path is resolved without scanning the runtime directory. A name that matches several processes is `E_TARGET_AMBIGUOUS` with the candidates listed; no match is `E_TARGET_NOT_FOUND`.

`apply` normally requires the `ir_hash` from the same `source --json` response as the text being edited. Missing `--base` is `E_APPLY_BASE_REQUIRED`, with the live hash; a stale anchor is `E_PATCH_STALE_BASE`. `--assume-current` takes the hash fetched at command start. Standalone submission detects a **different current IR hash**, not an intervening same-IR repair or an edit that returned to the original hash; it does not protect edits made before this command. Managed submissions also bind the store commit (§8.5.1). Patch submission options are the same as `patch`. `--dry-run` verifies without building or submitting; `--emit-patch` writes the verified canonical patch. Results report definitions changed, added and removed, the migration plan, and whether merge order differs from the edited source.

If the edit changes file footer comments, cell declaration comments, or a `caps` member other than by replacing the last one or adding the first, `apply` returns `E_APPLY_UNREPRESENTABLE` (exit 1) before emitting or submitting a patch, including on dry runs. Diagnostics point to the edited cell name or end of file and identify the edit in `details.edit` (`cell_comments`, `file_footer`, or `caps_members`). Keep the unsupported parts unchanged and put new comments on a definition or cell member instead. To request an empty capability ceiling, keep the last `caps` member and write `caps: [];`; this does not revoke existing grants. `E_INTERNAL` is reserved for a compiler invariant failure, not an edit outside the patch grammar.

`apply --migrate m.zorn`: `m.zorn` is an ordinary `patch <cell> base #HASH { … }` file that contains only `migrate` blocks and matches the live base. The blocks are added to the derived patch and verified normally (§§4.9, 5.6). If the edited source is identical or differs only in order that the merge does not preserve, `apply` returns `E_PATCH_NOOP` without a migrate block. With a verified repair it retains the live source order and `ir_hash`, but commits a new generation. `--dry-run` does not run the repair. Resubmitting a repair can run it again because the base hash is unchanged; inspect history before retrying a submission whose outcome is unknown.

**`zorn run` and `zorn-host`.** The host is a separate C binary. `zorn run` builds the bundle when given a source file, starts `zorn-host` with the flags it was given, and waits for the host's ready line (`{"ready": true, "pid", "cell_name", "socket"}` on stdout). In the foreground it stays attached; with `--detach` it returns once the socket is ready.

For `zorn run`, the private host option `--cli-launch foreground|detached` reports `{"initializing":true,"run_once":true}` after loading a run-once descriptor and before executing it; a detached launch instead fails with `E_USAGE` before execution. The CLI waits without a ready timeout after this notification. Other host invocations retain the existing ready-line contract.

```text
zorn-host [<cell.so>]                      (the cell may be omitted with --store: run the stored HEAD)
    [--tick-ms 16] [--dt nominal|measured] [--max-ticks N]
    [--socket-dir DIR] [--grant a,b]            (default grant: the cell's declared caps)
    [--step-deadline-ms N] [--on-fault park|exit|restore] [--check-invariants never|tick|N]
    [--snapshots 1] [--mem-limit BYTES] [--request-timeout-ms 5000]
    [--paused] [--store [DIR]] [--restore] [--checkpoint-every N]      (DIR is the cell's store directory itself)
    [--expect-cell NAME]                        (with --store and no cell: the stored head must be cell NAME, §7.8)
    [--stdout-fd N]                             (program output descriptor, default 1, §10.6.1)
    [--arg VALUE]...                            (one program argument each, in order, §10.6.5)
zorn-host --print-platform
```

#### 8.3.1 Language guide and reference: `zorn doc` (A111)

`zorn doc` answers questions about the language from the installed CLI alone. The catalog is compiled into the binary, so it needs no checkout, network or environment variable, and its answers describe that compiler.

```bash
zorn doc                          # the guide: every topic in order with its rules and examples
zorn doc <word> [<word>]          # one topic, function list or type list (resolution below)
zorn doc topics                   # topic ids, titles and summaries
zorn doc types [<filter>]         # type rows: integer, float, bool, text, container, declared, stdlib
zorn doc functions [<filter>]     # built-ins, standard-library functions and platform imports
zorn doc examples [<topic>]       # the guide's examples with the commands that reproduce them
```

**Catalog.** A topic has a stable lowercase `id`, a title, a summary, aliases (common terms such as `loop`, `variable`, `borrow` or `ffi`), rules, examples, related topics (`see`) and the diagnostic codes it explains. Ids and aliases are unique across topics and never equal a form word (`topics`, `types`, `functions`, `examples`). An example has a stable id, a kind (`program`, `cell`, `patch` or `binding`, labelled ordinary program, cell, patch or trusted binding), its files with their roles, an entry file, the standard-library directories it copies and one expectation: the output and exit status of `zorn run`, a clean `zorn check`, the first error of `zorn check`, a state value after N ticks, or a state value before and after a patch of another example's running cell. The commands an example shows are derived from its expectation, and the CLI's test suite runs every example that way with the shipped compiler and host.

**Derived reference.** Function and type facts are not written by hand. Built-in names, parameter modes and types come from the checker's built-in table and their capabilities from the IR's effect table. Platform imports, with modes, types, result, capability and the run-once restriction (§10.6.4), come from the base platform catalog (§8.5), each with the `extern "C"` declaration that binds it. Standard-library functions and types come from the library sources installed under `share/zorn/stdlib` (§10.6.1): each library is composed as a project importing it would compose it, with its element type substituted. Sizes and alignments come from the IR layout pass. Handwritten text adds only summaries and restrictions. The tests compare these inventories with the platform catalog and the library sources on disk, and require every lexer keyword to appear in a checked example or rule.

**Resolution.** `zorn doc <word> [<word>]` tries the whole query, then each word in order. A word resolves, ignoring case, to the first of: a topic id; an alias; an exact function name (kind `functions` with one entry, `matched.by` `name`); a diagnostic code a topic lists; a unique topic or alias prefix of at least three characters; a type spelling or its head (`Seq` for `Seq<T>`, kind `types`); the functions whose names contain it (at least three characters, `matched.by` `partial`). A `types` filter keeps the rows whose spelling equals, starts with or contains it, or whose group or topic it names; a `functions` filter keeps the functions whose name or last `::` segment equals, starts with or contains it, or whose origin, library or capability it names. Exact matches come first, then a fixed order. The same CLI prints the same bytes for the same request.

**Results.** In JSON mode `result.kind` is `guide`, `topic`, `topics`, `types`, `functions` or `examples`. A guide has `version`, every topic and `size` (`bytes` and `words` of the human rendering). A topic result has `matched` (`by`: `id`, `alias`, `code` or `prefix`) and the topic with its examples. A function entry has `name` (`lib::name` for a library function), `origin` (`builtin`, `stdlib` or `platform`), `forms` (each with `params` of `name`, `mode` and `type`, a `result` and a `signature`; a generic built-in keeps its placeholders, an overloaded one lists every form), `caps`, `summary`, `restrictions`, `library` and `manifest` for a library function, `declaration` for a platform import, and the `topic` that explains it. A type row has `group`, `spelling`, `range`, `size` and `align` (null when they depend on the instantiation), `ownership` (`copy`, `owned`, `copy-if-elements` or `literal`), `summary`, `restrictions` and `topic`.

**Misses.** An answer exits 0. A query or filter that matches nothing, or an unknown topic for `examples`, is `E_USAGE` (exit 2) with `details.reason` `no_match`, `details.query`, `details.suggestions` (the nearest `topics`, `functions` and `types`) and `details.commands`, at most four commands to try, the last always `zorn doc topics`. An argument after `topics` is `E_USAGE` with `details.reason` `usage`; more than two words are `E_USAGE`.

**Diagnostic links.** Each code appears in at most one topic. When a diagnostic's code is listed by a topic, the CLI adds `doc: {"topic", "command"}` to that diagnostic in its envelope, and the human rendering ends the diagnostic with `= doc: zorn doc <topic>`; `zorn explain` reports the same link in each entry's `doc` (null when no topic lists the code). The host's wire diagnostics are unchanged.

### 8.4 Structured Diagnostics

Every diagnostic has: a stable `code`, `severity`, a one-line `message`, a `span` (`file`, `line`, `col`, `end_line`, `end_col`), machine-readable `details` (expected vs. actual hash, both conflicting borrow paths, the missing capability, …), and optional `fixes` — machine-applicable edits (`span` + `replacement` + `description`) whenever the correction is unambiguous (the right hash, the missing `caps` entry, the missing `in` marker). The CLI adds `doc`, the guide topic that explains the code, when there is one (§8.3.1). All diagnostics of a run are reported, in source order.

Positions are 1-based; columns count Unicode scalar values. Trap names appear in every JSON document and annotation in their `TRAP_<NAME>` spelling.

**Code registry.** Code names are part of the specification, because the parser, the checker, the host, the conformance corpus, and the E2E suite are written independently. Codes named elsewhere in this document keep those names; the remaining ones are:

| Area | Codes |
|---|---|
| Lexer | `E_LEX_UNEXPECTED_CHAR`, `E_LEX_INVALID_UTF8`, `E_LEX_UNTERMINATED_STRING`, `E_LEX_BAD_ESCAPE`, `E_LEX_BAD_NUMBER`, `E_LEX_BAD_HASH`, `E_LEX_BLOCK_COMMENT` (`/* */` does not exist) |
| Parser | `E_PARSE_UNEXPECTED_TOKEN` (generic, with the expected tokens), `E_PARSE_TOO_DEEP`, `E_PARSE_EXPR_STMT`, `E_PARSE_CHAINED_COMPARISON`, `E_PARSE_STRUCT_LITERAL_IN_COND`, `E_PARSE_MISSING_RETURN_TYPE` (`-> void` is mandatory), `E_PARSE_LET_NEEDS_INIT`, `E_PARSE_NO_INCREMENT` (`x++`), `E_PARSE_TAIL_EXPR` (a block's last expression without `return`), `E_PARSE_CELL_MEMBER_SEP` (`,` instead of `;`), `E_NO_REFERENCE_TYPES` (`&T`, `&mut T`, `*T`, `&x` arguments), `E_NO_UPDATE_POINT_STMT`, `E_FILE_KIND` (a file is either a program or exactly one `patch`) |
| Callable dispatch (§10.6.11) | `E_DISPATCH_LIMIT` (the dispatch spelling exceeds a source-expansion bound; `details: {"kind", "limit"}`) |
| Project composition (`zorn-syntax`) | `E_IMPORT_MISSING` (an import of an unlisted library, a use of a module the project does not import, or `import` in a single file), `E_IMPORT_CYCLE`, `E_MODULE_ITEM` (a cell, cell function, extern or top-level statements in a library, a qualified declaration in a project member, `pub` outside a module, an invalid command declaration), §§10.6.6–7 |
| Declarations (`zorn-ir`) | `E_UNKNOWN_TYPE`, `E_DUPLICATE_DEF`, `E_EMPTY_STRUCT`, `E_ARRAY_LEN_ZERO`, `E_OPTION_ELEM_NOT_COPY`, `E_STR_NOT_STORABLE`, `E_TARGET_UNSUPPORTED` |
| Imports | `E_EXTERN_RUN_ONCE` (a run-once-only platform import declared in a live program, §10.6.4) |
| Trusted native bindings (A110) | `E_NATIVE_BINDING` (invalid binding source), `E_CALLBACK_BIND` (startup registration failed), `E_CALLBACK_MISMATCH` (candidate lacks a compatible, already bound target) |
| Types (`zorn-check`) | `E_TYPE_MISMATCH`, `E_TYPE_ANNOTATION_NEEDED`, `E_CAST_INVALID`, `E_UNKNOWN_NAME`, `E_UNKNOWN_VARIANT`, `E_DUPLICATE_FIELD`, `E_ARG_COUNT`, `E_ARG_MODE_MISMATCH`, `E_MATCH_DUPLICATE_ARM`, `E_BREAK_OUTSIDE_LOOP`, `E_DIV_ZERO_CONST`, `E_INDEX_OOB_CONST`, `E_CELL_COUNT`, `E_HOOK_SIG`, `E_MIGRATE_ONLY_SYNTAX`, `E_NOT_COPY` (a by-value use of an `Owned` type where `move` cannot apply), `E_MAIN_SPLIT` (a declaration, or a project member boundary, between two runs of top-level statements, §10.6.1), `E_EXIT_OUTSIDE_MAIN` (`exit` called outside the main block, §10.6.5), `E_VARIANT_PAYLOAD` (a variant constructed or matched with a payload it does not declare, or without the payload it declares, §10.6.3), `E_PRIVATE_ITEM` (a non-`pub` module declaration used outside its module, a root declaration used in a module, or a private type exposed by a `pub` declaration, §10.6.6) |
| Ownership | `E_MOVE_REQUIRED` (an `Owned` place used as a value without `move`) |
| Mutability | `E_MUTATE_IN` covers every write or `inout` borrow through something immutable, including assignment to an immutable `let` |
| Units and tools | `E_UNIT_STALE_BASE`, `E_EVAL_RESULT_NOT_COPY`, `E_CALL_ARG`, `E_CALL_ARG_UNSUPPORTED`, `E_APPLY_BASE_REQUIRED`, `E_APPLY_MIGRATE_FILE`, `E_APPLY_UNREPRESENTABLE`, `E_CC_FAILED`, `E_INTERNAL`, `E_USAGE` |
| CLI (`zorn`) | `E_IO` (a file cannot be read or written; exit 3), `E_TRANSPORT` (no trustworthy reply, including a supervisor unable to confirm a managed mutation: it may or may not have taken effect; exit 3), `E_HOST_NOT_FOUND`, `E_HOST_START` (the host exited before its ready line without a structured error; exit 3), `E_HOST_EXIT` (a foreground host exited non-zero without a structured error; exit 3), `E_FMT_DIFF` (`fmt --check`: not canonical; exit 1), `E_LIBRARY_VERSION` (a `requires` entry is not satisfied by the library it names; exit 2; §10.6.9), `E_PACKAGE` (a package descriptor or recorded input is unusable; exit 3; §10.6.9) |
| Managed transfer (§§8.5.1, 10.4) | `E_PROTOCOL_VERSION` (no common version or the operation requires another version), `E_TRANSFER_STATE` (unknown or unusable transfer, wrong range or incomplete object), `E_TRANSFER_INVALID` (encoding, length, digest or UTF-8 validation failed), `E_TRANSFER_LIMIT` (deployment or local resource budget exhausted) |
| Local project and package input | `E_INPUT_RESOURCE` (an input, composition or build exceeds a required representation, exhausts an available resource or exceeds an operator quota; exit 3; §§10.1, 10.6.9). |
| Patch invariant list | `E_PATCH_INVARIANT_LIST` (repeated clear or clear mixed with replacement predicates) |
| Host state | `E_STATE_INVALID` (structural validation failed after a native signal; restore an independent snapshot or restart from a checkpoint) |
| Retained staging (§7.3) | `E_TRIAL_TRAP`, `E_TRIAL_TIMEOUT`, `E_CATCH_UP_EXCEEDED`, `E_CANDIDATE_LIMIT`, `E_CANDIDATE_UNKNOWN`, `E_IDEMPOTENCY_CONFLICT`, `E_ABORTED` (the recorded rejected-attempt code of an aborted candidate) |
| Navigation (§8.8) | `E_NAVIGATION_DENIED` (view or guard is outside the granted scope), `E_NAVIGATION_STALE_BASE` (pinned live base changed), `E_NAVIGATION_STALE_SELECTION` (display evidence, object lifetime or property binding cannot be revalidated), `E_EDIT_SCOPE_MISMATCH` (an observation-guided edit names another scope than the located owner, or a producer patch changes more than that function), `E_EDIT_UNSUPPORTED` (the located owner, value type or host cannot take an observation-guided edit; `details.reason`), §8.8.2 |
| Native trap reporting (§7.1) | `TRAP_SIGNAL` for a numeric code above `ZORN_TRAP_SIGNAL_BASE` (tier 2: `100 + signo`); `TRAP_UNKNOWN` for an unmapped code at or below that base. These names describe `fault.code`; neither adds a numbered language trap. |
| Warnings | `W_UNUSED_VARIABLE`, `W_UNUSED_PARAM`, `W_CAP_UNUSED`, `W_MIGRATE_UNUSED` |

Runtime error codes are listed per method in §8.2. A ticket that needs a code not listed here or elsewhere in this document adds it to this table in the same change.

Each compiler crate publishes its codes in a table (code, title, explanation, minimal example, typical fix); `zorn explain` prints them. Trap names and RPC error codes are documented the same way. An agent should be able to recover from any diagnostic in one step without guessing.

### 8.5 Trust Model, Platform Manifest & Capability Grants

**v0.1 trust model (stated, not hidden).** The trusted computing base is the compiler (`zorn-check`, `zorn-codegen-c`), the system C compiler, the host runtime, and the platform providers. The control socket accepts connections only from the same user, and a connected client is *fully trusted*: it submits native bundles, and the host checks only what it can check cheaply (ABI, lineage, imports, capabilities — §7.3). Verification happens in the CLI. This is acceptable for a prototype whose client is the user's own toolchain. It is **not** the security boundary of an agentic OS.

**v0.2 changes who may introduce code, not what native code is safe.** The operator owns the compiler, supervisor, host and store. The agent gets one source-only channel to one cell. The managed interface is specified below; the standalone v0.1 interface remains trusted and must not be handed to the agent.

**Platform manifest.** The host exports a fixed table of imports; each has a name, a canonical signature string, and a capability or none. `zorn-host --print-platform` emits it as JSON, and the copy checked into `runtime/platform/base.zornplatform.json` is what the compiler verifies `extern` declarations against (a test keeps the two in sync). The v0.1 base platform:

| Import | Capability |
|---|---|
| `zorn_clock_now_ns() -> u64` (monotonic) | `clock` |
| `zorn_log_str(in str)`, `zorn_log_i64(i64)`, `zorn_log_f64(f64)` | `log` |
| `zorn_sqrt_f32 / f64`, `zorn_floor_f32 / f64`, `zorn_ceil_f32 / f64` | none (pure, exactly rounded) |
| `zorn_stdout_line(in str)` (the lowering of `println`, §10.6.1) | `stdout` |
| `zorn_stdin_read(inout Bytes, usize, usize) -> i64` (§10.6.4) | `stdin` |
| `zorn_stdout_write(in Bytes, usize, usize) -> i64` (§10.6.4) | `stdout` |
| `zorn_stderr_write(in Bytes, usize, usize) -> i64` (§10.6.4) | `stderr` |
| `zorn_arg_count() -> usize`, `zorn_arg_len(usize) -> usize`, `zorn_arg_byte(usize, usize) -> u8` (the lowering of `arg_count` and `arg`, §10.6.5) | `args` |
| `zorn_event_open`, `zorn_event_add`, `zorn_event_take`, `zorn_event_close` (nonblocking Linux event counter, §10.6.10) | `event` |
| `zorn_sound_open`, `zorn_sound_write`, `zorn_sound_close` (bounded Linux PCM output, §10.6.13) | `sound` |
| `zorn_poll_watch_event(Handle<EventCounter>, u64) -> i64` (§10.6.14) | `event` |
| `zorn_poll_timer(u64, u32) -> i64`, `zorn_poll_cancel(u64) -> bool`, `zorn_poll_next() -> i64`, `zorn_poll_wait(u32) -> void` (§10.6.14) | `poll` |
| `zorn_tcp_*`, `zorn_poll_watch_tcp_*` (nonblocking IPv4 loopback TCP, §10.6.15) | `tcp` |
| `zorn_window_open`, `zorn_window_next`, `zorn_window_present`, `zorn_window_relative`, `zorn_window_watch`, `zorn_window_close` (Linux windows, input and frames, §§10.6.16–10.6.17) | `window` |
| `zorn_files_*` (run-once file and directory operations, §10.6.20) | `files` |

**Clock observations.** Each `zorn_clock_now_ns` call samples `CLOCK_MONOTONIC` at the operating system's resolution and publishes the sample. On failure it returns the latest published reading, or zero if none exists. Linux uses a clock syscall rather than the vDSO on the cell stack, so native-service qualification still bounds that stack (§6). The host also refreshes the published reading for poll timers and deadlines without adding a clock syscall to each activation. A replay supplies each observed clock result; there is no resource to restore or release.

**Log delivery.** A log import never calls the external sink on the cell stack: the sink formats and writes (stdio, or a replaceable callback), which has no native stack bound (§7.4, A28). Each call instead appends one record to a fixed 64 KiB staging buffer of the executing cell thread. A record costs 5 bytes plus its payload (the string's bytes, or 8 for a number) and is committed atomically with respect to a trap or a tier-2 landing: an interrupted call leaves no partial record. The host delivers the staged records after **every** guarded activation (`init`, `step`, `migrate`, invariant checks, `destroy`, `eval` / `exec` units), on return, trap, timeout and native signal alike, and before it acts on the outcome (history entry, park, rollback, reply). Then the buffer is empty for the next activation.

- *Visibility:* at the end of the activation that issued the line, never during it. An entry that logs and then runs until its deadline or an `interrupt` shows its lines when it is stopped.
- *Delivery:* each accepted call is one sink line, exactly once, in issue order (integers in decimal, floats with `DBL_DECIMAL_DIG` significant digits).
- *Overflow:* the first record that does not fit is dropped, and so is every later record of the same activation, even one that would fit. The delivered lines are therefore always a gap-free prefix of the issued ones. If any record was dropped, the prefix is followed by exactly one line `zorn: <N> log records dropped`, where N counts the dropped calls.

Adding functionality to the base platform means adding a reviewed provider. A standalone operator may instead select project native sources and link libraries (A109). Each additional binding requires `caps [native]`; its adapter is fixed at startup, outside the verified cell bundle. Borrowed strings and byte buffers use a pointer and a `size_t` byte count (no implied terminator, call-duration only). Scalar `inout` maps to an output pointer. Opaque native pointers map to nominal, generation-checked handles; replacement through `inout Handle<T>` invalidates aliases. A patch cannot introduce new native code. Managed and store-backed hosts do not load these adapters.

**Standalone grants.** A process starts with the capabilities granted at launch (`--grant`; by default exactly the cell's declared `caps`). A patch may not need more than is granted. Extending the grant set requires an explicit `--grant` on the request, which is recorded in the history and the journal.

#### 8.5.1 Managed single-cell updates (v0.2 release contract)

**Qualified v0.2 baseline.** On the tested x86-64 Linux/glibc profile, a less-privileged agent can read one live program, submit `.zorn` patch text (including `migrate`), observe the result and continue after a host restart. The operator, not the agent, can grant new capabilities. One `zornd` instance serves one cell, one logical agent and one store. Both modes use the same language, canonical program IR, ABI 1 and checkpoint format. Standalone RPC remains v1. A87 specifies managed wire 3 and its qualification gate below.

**Principals and entry points.**

- An operator-controlled launcher runs `zornd --cell NAME --store DIR --runtime-dir DIR --agent-fd FD [--initial FILE] [--grant a,b]`. It hands the agent **only** the other end of an already-connected Unix stream. The qualified deployment runs an actual different unprivileged Unix UID for the agent, without access to operator files, processes or descriptors. Possession of that stream authorizes the agent role, not the operator role. The peer credentials of a pre-created socket pair identify its creator, not whoever later inherits it. A native process with the operator's OS permissions is outside the threat model.
- The operator uses `operator.sock` in the operator-owned `0700` runtime directory; socket `0600`, §8.1 path and peer-UID checks. Roles are fixed by endpoint; JSON never selects a role or a cell. The host receives a *different* connected stream (`zorn-host --control-fd FD`), creates no listener or discovery sidecar, and quiesces/exits on loss of its supervisor. An invalid descriptor aborts startup; there is no fallback to discovery. No agent, operator or host-control descriptor leaks into a build job.
- Bootstrap requires an empty private store and a verified program from operator `--initial`; grants default to **empty** and must cover the seed's declared caps. Create a durable managed-store identity bound to `NAME` before publishing the root; retry interrupted bootstrap only against the recorded seed identity and grants. On reopen use the recorded root/head, grants and `--restore --expect-cell NAME`; never import an unmarked nonempty store (it may contain native artifacts supplied by a v0.1 client). Never reinitialize a damaged store. The host remains the only writer of its §7.8 journal.
- `DIR/control/` holds the daemon's ledger/identity; `DIR/cell/` holds only the unchanged host store. Managed hosts set a 200 ms steady-step deadline, 64 MiB **per allocation domain**, and `--on-fault park`; an agent cannot disable these. These are service limits, not claims about total process memory or denial of service.
- The runtime directory, like the store, has a single owner while the service runs. A second daemon must not remove the first daemon's socket, seed or in-flight build. Wrong operator cell, seed or grant selection is a mismatch, not evidence that the store needs repair. Complete corrupt control records or missing referenced source are `E_STORE_CORRUPT`, not an empty store or an unknown proposal.

**Legacy public protocol (wire 2).** NDJSON as in §8.2 with `v: 2` on agent/operator channels. The qualified legacy backend uses private host wire 1 and the original one-shot worker job. A wire 3 backend can also serve the public wire 2 methods below. Forms list the entire `params` object. Unmarked fields are required.

For every managed version, reject duplicate decoded keys, unknown fields and incorrect JSON types before side effects (`E_BAD_REQUEST`). An unavailable method returns `E_UNKNOWN_METHOD`. The endpoint selects the role. No raw RPC forwarding. One outstanding request per stream. The `id` correlates transport frames. Proposal receipts have their own identity.

| Endpoint / method | Parameters | Result |
|---|---|---|
| Agent `inspect` | `{}` | `cell`, service `status` (`starting`, `ready`, `recovering`, `crash_loop`), host status, last fault, restored tick and skipped-exec report when available, current `commit_id`, `ir_hash`, `state_type_hash`, `granted` when known. No native paths. |
| Agent `source` | `{}` | `text` (canonical `.zorn`), full `ir_hash` and `commit_id` from the **same published generation**. |
| Agent `state` | optional `path`, `offset`, `limit`, `depth` | §8.2 projected state result; same pagination defaults. |
| Agent `verify`, `submit` | `base_commit` (u64), `base_ir_hash` (64 lowercase hex), `source` (UTF-8 patch text); `submit` also requires `nonce` (32 lowercase hex) | `verify` returns checked candidate `ir_hash` and sorted `added_caps` without native build, journal or mutation. `submit` returns a proposal receipt; `pending` is not installation. Syntax and verification errors retain the compiler diagnostics. |
| Agent `proposal` | `proposal_id` (64 lowercase hex) | Latest receipt for that ID, including any terminal error; unknown ID: `E_BAD_REQUEST`, `details.reason: "unknown_proposal"`. |
| Agent `navigation_base`, `navigate` | as in §8.8.3 | the published §8.8 base; one static §8.8 answer (A93). Also on public wire 3. |
| Operator `review`, `approve`, `deny` | `proposal_id` | `review` returns exact submitted text, cell, base, candidate hash, added caps and decision. `approve`/`deny` operate on that pending proposal only; terminal repeats report the recorded decision. |
| Operator `checkpoint`, `resume`, `restart` | `{}` | §7.8 checkpoint result, §7.5 invariant-checked resume result, or current service status following an explicit restart. Serialize with mutation/recovery; none resubmits work. |

`zorn managed --fd FD METHOD --json` and `zorn operator --socket PATH METHOD --json` read one params object from stdin, use the appropriate channel and render §8.3's CLI envelope. No unmanaged fallback. Exit 0 for a valid result including `pending`, 1 for compiler diagnostics even though the source reached the supervisor, 2 for usage, 3 for transport/untrustworthy replies (outcome unknown), 4 for service refusal, denial or rollback. The `proposal` query itself succeeds for known terminal receipts. Agent submissions do not accept a bundle, path, raw IR, `grant`, toolchain/configuration, note, snapshot override or native unit. Managed `eval`, `exec`, `call`, `apply`, generic host control and provider installation are **not** release features.

For either public version, the CLI computes the proposal ID before sending `submit` (obtain `cell` with `inspect` on that channel). Include it in `E_TRANSPORT` details if the reply is lost. After stream corruption, query it on a fresh delegated channel. Managed requests are limited to 1 MiB per line excluding LF. Public and private host responses are limited to 16 MiB including LF. An over-budget projection returns `E_BAD_REQUEST` with `details.reason: "result_limit"` and no partial result. Enforce the limit during encoding.

The legacy-only backend’s seed and canonical program bound was 1 MiB UTF-8 (`E_BAD_REQUEST`, `details.reason: "source_limit"`). In a wire 3 deployment, the wire 2 request-frame limit still applies. If a wire 2 `source` or `review` would inline more than 1 MiB of text, return `E_PROTOCOL_VERSION` with `details.supported: [3]`. A small wire 2 patch can update a large program through the wire 3 backend.

An unavailable or failed build sandbox or exhausted compiler job limit is `E_CC_FAILED` with `details.reason: "isolation_unavailable"` or `"build_limit"` respectively. A host-dependent operation while recovering returns `E_CELL_BUSY` with the service status and no dispatch.

`E_CELL_BUSY` is a pre-dispatch refusal, never evidence about an earlier attempt. Once the supervisor cannot confirm a proposal write or host dispatch, it returns `E_TRANSPORT` (exit 3) **with the proposal ID**, even if the caller's connection is intact. Query the receipt; do not infer failure or create a new nonce. A definite pre-publication store failure remains `E_STORE_WRITE`. An unconfirmed operator `checkpoint` or `resume` also returns `E_TRANSPORT`, but has no proposal receipt: inspect the service instead of blindly repeating it.

**Build and grants.** Use the existing parser, verifier, merger, code generator, platform manifest, native-symbol and stack qualification. Compute `added_caps = candidate declared caps − current durable grants`; a candidate must pass *all* checks with exactly that hypothetical extension before it can request approval. Run verification and compilation off the cell thread in a disposable Linux worker, including the frontend on untrusted input. The managed deployment requires a functioning bubblewrap sandbox: no network, only its own job channel, no store/runtime/operator home, read-only operator-selected toolchain and headers, only private bounded scratch writable. The supervisor selects executables, flags and a clean environment. Legacy per-job defaults are 1 GiB address space per process, 64 MiB writable scratch and a 10 s wall deadline for the whole job. In wire 3 the operator chooses finite job budgets. Worker reply frames remain bounded to 8 MiB including LF. On failure terminate and reap descendants and discard partial outputs. No unconfined fallback. The system compiler is trusted, not a client service. Package/namespace requirements apply only to managed deployments, not the C runtime or v0.1.

The supervisor obtains base source and grants from its own host, never from client metadata. Check **both** base fields and the patch's embedded base before build and immediately before dispatch under one mutation gate: even a same-IR repair has a different `commit_id` (§7.8). Mismatch is `E_PATCH_STALE_BASE`; do not rebase. No added caps: dispatch directly. Otherwise durably record `pending` without applying; only an operator approval of the **exact** proposal permits one dispatch. Denial uses `E_CAP_NOT_GRANTED`. One pending approval per cell (`E_CELL_BUSY` for a different request needing approval); grant-free proposals may still advance the base. Recheck the base, candidate and cap delta on approval. The host checks its usual gates, uses a full snapshot, one probation tick and its normal 200 ms deadline. Grants become cell grants only with its durable commit. On rollback they remain unchanged. As in v0.1 this does not undo external log effects or promise to sandbox the native tools against a compromised operator.

**Ownership and authority for reuse (A90).** The standalone compiler's cache belongs to the trusted toolchain owner. In managed mode it belongs to the operator's trusted compiler service, in bounded private storage outside live generation and journal directories. Delegated source, workspace files, uploaded objects and wire metadata cannot select cache paths, provide certificates or supply native fragments. Workers retain the existing sandbox, limits and clean toolchain configuration. A bounded private job exchange may supply validated inputs for the job and return results to the trusted publisher. Workers have no writable shared cache or authority to publish objects directly.

Publish completed successful entries immutably via a private temporary file and atomic rename, including format, preimage/key, input identities and payload length/digest. Publish any index only after its objects are complete. Readers verify ownership, regular-file identity, version, lengths, digests and complete current keys from the same opened bytes they consume. Hashes detect corruption and key mismatches. Publisher provenance supplies trust. Missing, truncated, corrupt, incompatible, evicted or unwritable cache data falls back to fresh work within ordinary job limits. Partial and failed jobs publish no certificates. A cache entry carries no host state, proposal receipt, approval or dispatch authority.

Verify the current base, exact patch bytes and current grants through the existing managed path. Recheck the base pair, candidate, capability delta and any required approval before dispatch under the mutation gate. Restarts and retries still reconcile the ledger against durable host commits. A change back to an older program may reuse matching checks or fragments, while the request, exact base, migration, resulting descriptor and outcome belong to the new transition.

**Receipt and restart semantics.** `proposal_id` is lowercase SHA-256 of §3 canonical JSON with exactly `{"zorn":"proposal/v1","cell":NAME,"base_commit":N,"base_ir_hash":H,"source":TEXT,"nonce":NONCE}`. Use the same preimage on both public versions. Feed the exact decoded patch bytes through the canonical JSON string encoder into the hash incrementally. In that encoder, escape quote and backslash, use the short escapes for U+0008, U+0009, U+000A, U+000C and U+000D, use lowercase `\u00xx` for the other U+0000–U+001F scalars, and emit the remaining scalars as UTF-8. Wire escaping, chunking and transfer IDs have no effect on identity. An author chooses one nonce per intent and retains it with the exact base and bytes. A nonce alone grants no authority and is no receipt lookup key. Changing any preimage field names a different proposal. A receipt contains `proposal_id`, `status` (`pending`, `dispatching`, `committed`, `denied`, `failed`, `not_committed`); `committed` includes durable `commit_id` and `generation`. Terminal failures/denials carry their structured error. Look up an existing ID **before** a stale-base rejection. A lost reply is queried by ID, never retried with a fresh nonce automatically.

IDs and approval authority are local to the managed store, not portable credentials. Record an operator approval and its transition from `pending` to `dispatching` in **one** synced ledger record. If it did not survive, the proposal is still pending; if it survived, reconcile it and do not send it again. Time with no supervising process does not count toward the healthy restart-budget reset.

- Use a separate, single-writer, operator-private control ledger. Sync referenced exact source and intent/decision before dispatch or acknowledgement. Store source once by hash. Record cell, logical role, proposal, base, candidate, cap delta, decision and terminal outcome. Journal neither malformed input nor read queries. Use §7.8's complete-line, sync, directory and corruption rules. Bound this store with an operator-provisioned filesystem quota. Keep published approvals and receipts on exhaustion.
- Sync `dispatching` before sending to the private host. Use the existing **host-authored commit** with supervisor-only patch `note = "managed:" + proposal_id` as the cross-journal receipt; check its parent, candidate and grants. No new cell-store format or second writer. After a disconnect, never classify absence while the old host might still commit: finish or reap it, reopen exclusively and recover the §7.8 journal first. A matching commit means `committed`; a proven absent commit means `not_committed`; corruption or inaccessible evidence leaves service in recovery without issuing mutations. Never dispatch an interrupted intent again, even if a repair retained the program hash. `not_committed` says nothing about logs emitted during failed probation.
- Before serving a recovered writer, match its head to the control ledger's last acknowledged transition (or the bootstrap root), permitting an immediate child only for an unresolved dispatch. Counters and `ir_hash` alone are not identity: also check the managed note, parent, candidate and grant delta. A stale or forked host journal is not a successful restore.
- Restart at the last durable commit using the newest valid checkpoint on its parent chain and the existing lineage replay. Report the restored tick and skipped `exec` information from §7.8; do **not** promise every live tick survived. A normal parked language fault remains inspectable and repairable. Unexpected host exit or `tainted` triggers serialized recovery; retry after 100 ms, 1 s and 5 s, then latch `crash_loop` if the third restart fails before 60 s continuously ready. Persist this budget/latch across daemon restart; only operator `restart` or 60 s healthy resets the budget. A fresh daemon needs a fresh agent channel. Operator `review` and agent receipt/status queries remain available in recovery.

**Release gate.** With real, distinct OS principals and production binaries: read → verify → live migration; deny and scoped approval; direct native/operator access refused; competing/same-hash updates; closed connection after a committed repair; injected failures on both sides of each journal sync; restart and crash-loop recovery. Check state, durable generation/grants and receipts, not only exit codes. Repeat v0.1 qualification on the integrated revision. Report build, host commit and agent round-trip times separately against the [measured baseline](tests/verification/README.md#integrated-v01-handoff-to-v02); no new latency promise or waiver of safety checks.

**§2.3 admission:** no new cell values, layouts, borrows, safepoints or effects; reuse IR/IDL and ABI 1. Host mutation still runs at quiescence. Authority moves to a narrower endpoint, results remain structured, and recovery follows durable identities rather than inferred success.

##### Managed wire 3 byte transfers (A87)

**Negotiation and framing.** On a fresh public stream, the first request can be `{"v":2,"id":"n","method":"negotiate","params":{"versions":[3,2]}}`. The offer is a nonempty array of distinct positive u32 versions in preference order. The reply uses `v:2` and returns `result:{"version":3}` when 3 is selected. Select the first supported offer. If none match, return `E_PROTOCOL_VERSION` with `details.supported:[3,2]` on a wire 3 deployment, then close. After selection every frame uses that version. A first ordinary `v:2` request selects legacy wire 2 for the stream. A wire 3 request before negotiation, a second negotiation or a frame at another version returns `E_PROTOCOL_VERSION` with `details.supported` listing the allowed version(s) for the phase, then closes the stream. A wire 3 client offers `[3]` for streaming operations. A legacy peer’s `E_UNKNOWN_METHOD` for `negotiate` means streaming is unsupported. Report `E_PROTOCOL_VERSION` for that case. Use a fresh channel with explicit wire 2 selection for an inline operation.

Use §8.2’s request/response envelopes and the managed frame ceilings above. Wire 3 IDs are 1–128 ASCII characters from `[A-Za-z0-9._-]`. All byte counts, offsets and commit IDs are exact u64 JSON integer tokens (decimal digits, without sign, fraction or exponent). Check ranges with subtraction before addition and before converting to local file or memory sizes. A receiver must cap frame bytes before decoding and bound JSON parser work and memory. An oversized request with no trustworthy correlation ID closes the stream. Over-budget or malformed frames never enter a mutation queue.

**Objects and transfers.** An artifact descriptor is exactly `{"length":N,"sha256":H}` with the byte length and lowercase SHA-256 of the entire decoded byte sequence. For native code its `sha256` is the code byte digest used for `artifact_id` (§7.8). For source it hashes the text bytes independently of canonical IR (§3). All source, seed and patch bytes are strict UTF-8. Never normalize newline, BOM, Unicode or whitespace while transferring or hashing. Length and digest cover bytes even when a chunk splits a UTF-8 scalar. Binary private code uses the same descriptor with no UTF-8 requirement.

A successful open binds an unguessable `transfer_id` (32 lowercase hex digits) to a direction, object, service instance, cell and authorized endpoint role. Check the role on every call. Read opens pin an immutable artifact and its metadata. In particular `source_open {}` captures the published `commit_id`, `ir_hash` and canonical `.zorn` from one generation under the publication gate; the private IR form captures the canonical IR and the same metadata (A96). Pin its private file/object or generation reference there. Hash, copy and serve the pinned bytes off the cell thread. A change of head, including a same-IR commit, cannot change the contents or base of that handle. A review open binds the exact persisted patch and checked intent for its proposal plus the decision and receipt as of the open. Query the receipt separately for subsequent status. Neither a hash nor a guessed handle authorizes lookup of a blob, commit or cell.

The verbs below are shared by all negotiated wire 3 links. A chunk is exactly `{"offset":O,"length":N,"sha256":H,"data":B}`. `B` is RFC 4648 standard base64 with required padding, canonical zero pad bits and no whitespace. `H` hashes the decoded chunk. `1 <= N <= 65536` decoded bytes. Offsets are zero-based. `get_chunk` returns the exact requested slice and may be repeated or used in any order. Request only ranges within the pinned object. An empty object needs no chunks. On uploads, a range must start at the current accepted prefix length, or be wholly within that prefix and byte-identical to the staged bytes. Accept such a duplicate without writing or charging its bytes again. Reject gaps, overlapping extensions, out-of-bounds ranges and conflicting duplicates without moving the prefix. Concurrent operations on a handle serialize.

| Verb | Parameters | Result |
|---|---|---|
| `get_chunk` | `transfer_id, offset, length` | chunk object |
| `put_chunk` | `transfer_id, chunk` | `next_offset` (accepted prefix length, also after duplicates) |
| `put_status` | `transfer_id` | `next_offset, sealed` |
| `put_seal` | `transfer_id` | `artifact` |
| `transfer_close` | `transfer_id` | `{}` (release pin or abort staged upload, idempotent for a well-formed ID) |

A seal before the complete prefix returns `incomplete` and retains progress. At seal validate exact length, whole-object SHA-256 and, for text kinds, strict UTF-8 through EOF. A failed whole-object check discards the upload. A successful seal makes the staged object immutable. Repeating the seal returns its descriptor. Further writes to that handle fail. Receivers likewise check the whole object before use or publication, with bounded buffers and a UTF-8 decoder that carries state across chunks. A seal alone creates neither an intent nor a cell update.

**Public wire 3.** `inspect`, `state`, `proposal`, `deny`, `resume` and `restart` keep their wire 2 forms and roles. Operator `checkpoint {}` returns `bytes,tick`. Use these forms for the other operations. All listed fields are required.

| Endpoint / method | Parameters | Result |
|---|---|---|
| Agent `source_open` | `{}` | `transfer_id, artifact, commit_id, ir_hash` |
| Agent `patch_open` | `base_commit, base_ir_hash, patch` (artifact descriptor) | `transfer_id` for a text upload (offset 0) |
| Agent `verify` | `transfer_id` | wire 2 checked candidate `ir_hash` and sorted `added_caps` |
| Agent `submit` | `transfer_id, nonce` | the shared proposal receipt |
| Operator `review_open` | `proposal_id` | `transfer_id, cell, approval, decision, receipt` |
| Operator `approve` | `approval` | the shared proposal receipt |

Here `approval` is exactly `{proposal_id,base_commit,base_ir_hash,patch,candidate_ir_hash,added_caps}`. A wire 3 approval must match these durable fields exactly, including the sorted grant delta. A mismatch returns `E_BAD_REQUEST` with `details.reason:"approval_mismatch"` before any decision. The operator’s authenticated decision authorizes only this checked proposal. A wire 2 approval by proposal ID still selects the same immutable ledger intent. Repeat decisions on terminal receipts follow the existing rules. The review descriptor is `approval.patch`, and `decision` is one of `not_required`, `pending`, `approved`, `denied`. `patch_open` allocates staging without checking whether the base is current. This permits uploading an old proposal to recover its receipt. A submit must first have a sealed patch, compute the specified proposal identity, return any durable receipt for it before testing staleness, and otherwise follow the build and approval rules above. Verify always checks the supplied base and yields no receipt. An operation that has acquired sealed bytes keeps its own reference until completion. Closing the handle releases only the transfer’s reference. Approval rechecks the ledger’s durable object independently of upload lifetime.

**Private wire 3.** The supervisor negotiates first with offer `[3]` on its inherited host and disposable worker channels, using the same bootstrap envelopes and shared verbs. Private peers support only 3 on these links. Their roles and cell are fixed at launch. Before serving public wire 3, confirm host support and negotiate with a startup worker, which can be the seed worker. Negotiate again on each replacement host and new job. An incompatible peer fails startup or the job. No downgrade to the old whole-text job, path RPC or standalone listener. One disposable worker per job. Its request lines use the managed 1 MiB ceiling and its replies the 8 MiB ceiling, enforced during encoding. Candidate source, IR, generated C and native binaries may grow independently of any one frame. Worker and host control results carry bounded metadata, projections and diagnostics. An over-budget worker result returns `E_CC_FAILED` with `details.reason:"build_limit"`. A host projection uses the `result_limit` error above.

- **Supervisor → worker.** `job_open` once per worker. For a seed its params are `{kind:"seed",seed,granted,build}`. For an edit they are `{kind:"patch",base,base_commit,base_ir_hash,patch,granted,build}`. `seed`, `base` and `patch` are descriptors. `build` is boolean and `granted` is the sorted set from the host or bootstrap operator. The supervisor checks that every returned upload ID belongs to this job and accepts output only from the same job that consumed the sealed inputs. The result maps exactly the supplied input roles (`seed`, or `base` and `patch`) to text upload IDs. The supervisor gets the base and grants from the same authoritative host commit, never from public metadata alone. Seed ingress is the operator’s existing launcher. Open its explicit local `--initial FILE` as a regular file, snapshot it into bounded private staging and validate it before opening the job. Its path never crosses a wire. The worker starts checking only on `job_finish {}` after all inputs seal. It checks the base IR hash and embedded patch hash against the compiled base. On success it returns `ir_hash,state_type_hash,added_caps` and, only for `build:true`, `native:{transfer_id,artifact}` for the one qualified, immutable `.so`. A successful seed requires an empty delta. Compiler failures use §8.4 diagnostics in `error.details.diagnostics` within the reply limit. Worker input and output storage is confined to the sandbox and job lifetime. EOF before output is collected or a job timeout aborts the job. Neither side starts a second job on this channel.
- **Supervisor ↔ host.** The private `source_open {}` pins canonical `.zorn`; `source_open {"format":"ir"}` pins canonical IR from the same published generation (A96). Both return the public result plus `granted` from the pinned commit. For IR, the artifact digest must equal the pinned `ir_hash`. The supervisor validates the pinned commit, hash, chunks and whole-object digest before use, treating any contradiction as an untrustworthy link. `code_open {artifact}` returns `transfer_id` for a binary upload. After the worker output and host upload are validated and sealed, `install_seed {transfer_id,ir_hash,granted}` installs the root only during bootstrap of the empty marked store and returns `commit_id,generation,ir_hash`. The host negotiates and receives the initial code before servicing the cell. Reopen a committed store from its own durable head. `patch {transfer_id,proposal_id,base_commit,base_ir_hash,ir_hash,added_caps}` supplies the exact checked candidate and approved delta. It returns the §7.3 success fields plus durable `commit_id`. The supervisor prepares the code before recording dispatch, then rechecks the exact base and authorization under its mutation gate. The host checks both base fields again at the actual update point before invoking candidate code. Apply §7.3 and §7.9 using a host-private immutable copy of the sealed bytes and `note = "managed:" + proposal_id`. The host keeps the normal full snapshot and probation policy. No caller path or extra grant parameter. Private `ping`, brief `inspect`, `state`, `checkpoint`, `resume` and `shutdown` use the host forms in §8.2 and obey the same frame limit. The `state` path selects a typed sub-value. The checkpoint result omits the private file path in wire 3, including on the operator channel. The supervisor uses the private local journal under the existing reconciliation rules. History reconciliation must stream bounded records or use verified disk-backed metadata, never require the entire journal in a private reply.

**Budgets, interruption and errors.** Transfers have no fixed aggregate program-size policy on wire 3. Operator-set finite budgets govern storage (including reserved staging, retained objects, journals, compiler scratch and native output), memory (frames, parser, compiler, host buffers and mappings), elapsed time (idle and absolute transfer lifetime and job deadline), and in-flight work (streams, handles and jobs). Account cumulatively across streams, roles and private copies, including retained snapshot pins and resources reserved by concurrent opens. Reserve declared upload length against staging before admitting a handle. Account actual bytes and reservations separately from resident memory. Never allocate a buffer sized from peer metadata or queue frames ahead of capacity. Budget compiler working sets and local offsets against the deployment before use. A bounded compiler can hold needed inputs and IR in memory within those budgets. Streaming transport alone gives no constant-memory compilation promise.

Within the issuer’s lifetime, a reconnect on the same authorized role can continue a read at a byte offset or a write at `put_status.next_offset`. Retain handles only within the configured budgets and lifetimes. Expiry, explicit close and issuer restart invalidate handles and clean staging or pins. Reload a source snapshot after losing its handle and reuse partial local bytes only when the commit, IR hash and artifact descriptor all match. Retrying a review requires the same proposal and artifact. Restarting a worker or host aborts its private transfers. Upload or download recovery is separate from submission recovery. A process recovering under its owner lock removes only staging and provably unreferenced objects. A referenced object, an active job or a pinned snapshot is ineligible for cleanup.

Use the following structured errors on transfer operations (exit 4 for service refusals). Check handle scope before its state. A known storage I/O failure uses `E_STORE_WRITE` and leaves the previous upload prefix intact or closes and discards the handle. No transfer error starts a build, publishes an intent, changes cell state or extends grants.

| Code | Stable details |
|---|---|
| `E_PROTOCOL_VERSION` | `supported` (version array). For an explicit CLI request to a legacy peer without negotiation support, use `[2]` for public wire 2. |
| `E_TRANSFER_STATE` | `reason:"unknown_transfer"` (including expired, restarted or foreign), `"wrong_direction"`, `"sealed"`, `"incomplete"`, `"range"` (including gaps and overlapping extensions), or `"conflict"` (nonidentical duplicate). Include `next_offset` for upload `incomplete`, `range` and `conflict`. |
| `E_TRANSFER_INVALID` | `reason:"encoding"`, `"length"`, `"digest"` or `"utf8"`. For a chunk check base64, decoded length and chunk digest before writing. At whole-object validation check length, digest and text encoding in that order. |
| `E_TRANSFER_LIMIT` | `resource:"storage"`, `"memory"`, `"time_ms"` or `"in_flight"`, `limit` (configured bytes, milliseconds or count). Use `E_CC_FAILED` with `reason:"build_limit"` for compiler job budget failures. |
| `E_PATCH_STALE_BASE` | For managed head mismatch include `base_commit,base_ir_hash,commit_id,ir_hash` for the supplied and current pairs, even when the hashes agree. An embedded-base mismatch also uses this code, with `expected` (bound hash) and `actual` (embedded hash). |

Before dispatch, a known resource or store refusal leaves the active commit, state and grants unchanged. After a decision or dispatch may have occurred, apply the uncertainty rule (`E_TRANSPORT`, exit 3, with `proposal_id`), even if quota or I/O loss prevented a terminal receipt write. If the caller cannot trust the `submit` or `approve` reply, it queries by ID and keeps the original nonce. A read-only query on an unknown ID cannot authorize a dispatch. An explicit resubmission of that exact intent may be its first dispatch if no intent ever survived. Never automatically resubmit an interrupted intent. Query again after journal reconciliation if still `dispatching`.

**Wire 3 durability.** Before first enabling wire 3 on a store, sync a `{"op":"transfer_contract","version":3}` control event (inside the existing sequenced record envelope). A fresh store records it before the bootstrap identity. Upgrade a legacy store under the owner lock after its bootstrap and any uncertain dispatch have been reconciled. This marker is sticky. A reader without support for it must fail closed on the unknown event. Upgraded readers accept legacy records and their inline-era bounds without rewriting them. After the marker, new intent records add `source_length` (u64) alongside the existing `source_hash`. A wire 3 bootstrap identity adds `seed_source_length` and `seed_source_hash` for the exact seed bytes in addition to the checked seed IR hash and grants. An interrupted wire 3 bootstrap can retry only with that descriptor, checked hash and grants. An already committed legacy root keeps its original identity.

Stage exact patch and bootstrap seed bytes in private regular files. Stream their validation, compare any pre-existing same-digest file byte for byte, and sync and publish the immutable object by digest before the referencing record, with directory sync (§7.8). Reserve space for the object and required control and host records (including decision/receipt) before dispatch. Store only bounded metadata in control rows, at most 16 MiB plus 4096 bytes including LF. Use the existing approval/dispatch and receipt sync boundaries and host commit note. On replay validate reference length, digest and UTF-8 while streaming, and verify the proposal ID against the stored preimage. Legacy intent length is measured on its validated file. Reconstruct lookup from bounded records with a budgeted memory cache or disk index. Missing or corrupt referenced bytes fail recovery with `E_STORE_CORRUPT`, including for terminal receipts. Resource exhaustion fails closed without truncating valid history. Tear repair, quota accounting and orphan cleanup must preserve the recovered journal’s references. Upload offsets and read handles are transient and never reconstructed from the ledger.

**CLI.** `zorn managed --fd FD --wire 3 METHOD` and `zorn operator --socket PATH --wire 3 METHOD` select the streaming form. With `source --out FILE` or `review --out FILE`, stream into a private temporary file, validate length, digest and UTF-8, then atomically publish the requested local file and close the handle. Write one §8.3 envelope in JSON mode. The `source` result is exactly `{format:"zorn.managed-source/v3",commit_id,ir_hash,artifact}`. The `review` result is the `review_open` result without `transfer_id`. With `verify --in FILE` or `submit --in FILE`, stdin is the patch metadata from §10.4, at most 1 MiB including whitespace, as a raw params object or the successful `prepare --json` envelope. Stage the exact local file, verify its descriptor and UTF-8 before upload, send bounded chunks, seal and then send the requested operation. For local file validation, use `E_TRANSFER_INVALID` (exit 2) for length, digest or UTF-8 mismatch and `E_IO` (exit 3) for open/read failures. A downloaded object that fails these checks returns `E_TRANSFER_INVALID` (exit 4). Local budget exhaustion returns `E_TRANSFER_LIMIT` (exit 4). Compute the submit ID before sending that operation. `submit` requires a nonce, and `verify` accepts the same metadata with an optional nonce that it does not transmit or use. Wire 3 `managed source` reads empty params, and `operator review` reads `{proposal_id}`. Wire 3 `operator approve` reads `{approval}` as params. Local paths belong to CLI arguments only. Text mode emits metadata JSON on success for these file operations. In either mode chunk frames and tokens stay off stdout. Failure before artifact publication removes the temporary file. The CLI closes transfers when possible, and expiry handles lost connections. §8.3 stdout failure rules still apply. Legacy CLI forms and their envelopes stay intact.

**A87 gate.** Use the [independent protocol oracle](tests/projects/managed-large-contract/) to pin the wire and failure cases. Production qualification requires the existing two-UID gates plus a seed, base, derived patch and review above the former ceiling, negotiated legacy behavior, bounded private traffic, quota and disconnect injection, and cold recovery across both journal boundaries. Demonstrate a large managed edit on the FIFO workload with large retained source trivia. Quiescence, second-class borrows, IR/IDL and ABI 1, capability checks, defined traps and checkpoint semantics retain their existing admission. Transfers expose only existing cell objects and keep failure and recovery keyed to exact durable transitions.

### 8.6 The Live REPL: `eval`, `exec`, `call`

Typed evaluation against a live process uses the same pipeline as a patch.

- **`eval '<expr>'`** — the expression is wrapped as a pure function of the read-only state (`state` names it) and type-checked against the live program; it may call the program's pure functions. The CLI compiles a self-contained **unit** (`zorn_unit_describe`, containing the reachable definitions) and submits it. The host checks `base_ir_hash` and `state_type_hash`, runs it at an update point under the guard with a deadline, serializes the result with the reflection tables, and unloads the unit. Nothing is modified. The result type must be `Copy` (`E_EVAL_RESULT_NOT_COPY`). A unit built against another generation is refused with `E_UNIT_STALE_BASE`.
- **`exec '<stmts>'`** — the statements are wrapped as a function with `inout` access to the state and capabilities within the cell's ceiling. The wrapper returns `void` unless the caller names a `Copy` result type (`--returns T`), in which case the statements must `return` a value of that type. The host takes a snapshot, runs the unit, checks invariants, and on a trap or violation restores the snapshot. A successful `exec` is recorded in the history and journal with its source text. It does not create a new code generation.
- **`call <fn> args…`** — sugar: the CLI synthesizes a unit that makes that call, with arguments parsed from JSON by the parameter types (§8.7). It is an `eval` when the entry takes the state by `in`, is pure, and returns a `Copy` value; in every other case it is an `exec` whose result type is the entry's return type. Because the language has no expression that constructs a handle from raw numbers, parameters whose type contains a `Handle` cannot be passed in v0.1 (`E_CALL_ARG_UNSUPPORTED`); read the handle from state inside an `exec` instead.

A legacy unit is a shared object exporting one symbol, with its descriptor fixed by ABI 1:

```c
const zorn_unit_descriptor_t *zorn_unit_describe(void);

typedef struct zorn_unit_descriptor {
    uint32_t abi_version, descriptor_size;
    uint32_t kind;                                       /* ZORN_UNIT_EVAL = 1, ZORN_UNIT_EXEC = 2 */
    const char *cell_name, *base_ir_hash, *state_type_hash, *source;
    const zorn_type_desc_t *types;      uint32_t type_count, result_type;   /* UINT32_MAX: no result */
    const zorn_trap_site_t *trap_sites; uint32_t trap_site_count;
    const zorn_import_t *imports;       uint32_t import_count;
    void (*run_eval)(zorn_ctx_t *, const void *state, void *result_out);    /* kind == ZORN_UNIT_EVAL */
    void (*run_exec)(zorn_ctx_t *, void *state, void *result_out);          /* kind == ZORN_UNIT_EXEC; result_out unused when there is no result */
} zorn_unit_descriptor_t;
```

**Reusable pure call units (A102).** A trusted standalone frontend may prepare a pure entry call once and supply different scalar arguments on each invocation. The compiler checks the synthesized call against the live IR and qualifies the resulting native object exactly as for an ordinary unit. The entry must borrow the state with `in`, have no capabilities and return a `Copy` value; it has 1–128 remaining parameters, all by-value `u64` or `i64`. Other calls use the existing path. The checked wrapper is a direct call of the form `cell.entry(in state, arg0, arg1, ...)`, with one parameter per argument; no source text or native instructions are changed between invocations.

The ABI 1 descriptor above is unchanged. The additive form keeps it as an exact prefix, sets its `descriptor_size` to the size of the extended descriptor, its kind to `ZORN_UNIT_EVAL`, and both legacy run pointers to null:

```c
typedef union zorn_unit_arg { uint64_t u64; int64_t i64; } zorn_unit_arg_t;
enum { ZORN_UNIT_ARG_U64 = 1, ZORN_UNIT_ARG_I64 = 2 };
typedef struct zorn_param_unit_descriptor {
    zorn_unit_descriptor_t base;
    uint32_t param_count;
    const uint8_t *param_types;
    void (*run_eval_params)(zorn_ctx_t *, const void *state,
                            const zorn_unit_arg_t *args, void *result_out);
} zorn_param_unit_descriptor_t;
```

For these units, standalone wire 1 provides three update-point methods:

| Method | Parameters | Result |
|---|---|---|
| `eval_prepare` | `so_path`, `base_ir_hash`, `base_generation` | `unit_id` |
| `eval_run` | `unit_id`, `base_ir_hash`, `base_generation`, `args`, optional `deadline_ms` (default 200) | `type`, `type_hash`, `value`, `truncated` |
| `eval_release` | `unit_id` | empty object |

`eval_prepare` copies the qualified unit into the host's private generation directory, loads it, checks the descriptor, cell, base, state type and pure import table, and retains that image under an opaque random 128-bit host-incarnation-scoped ID. The ID never names a result or a mutable executable. `eval_run` requires the exact pinned generation and base and repeats the descriptor, state, import and capability gates before every guarded execution. It reads the then-current live state and returns that invocation's result. `eval_release` unloads the image; host shutdown unloads all retained images. A host retains at most 64 prepared images; a successful preparation at capacity evicts the oldest prepared image, so abandoned clients cannot exhaust the registry permanently. A released, evicted, unknown or other-host ID returns `E_BAD_REQUEST` with `param: "unit_id"` and `reason: "unknown"` without dispatch, including after a restart. Requests and release execute serially at update points.

`args` is an array with exactly the descriptor's count and order. Each element must be an integer JSON number in the full range of its declared signed or unsigned type; floats, strings, wrong counts, out-of-range values and duplicate decoded request fields are `E_BAD_REQUEST` before entry dispatch. No rounding, narrowing, shared argument buffer or last-field-wins interpretation is permitted. On this wire `-0` is parsed as a float and rejected; the supported `call` frontend normalizes that accepted integer spelling to `0` before submission. Invalid or stale generation/base is `E_UNIT_STALE_BASE`; loading, descriptor, import, state and guarded execution failures retain the corresponding `eval` error codes. A trap or timeout carries the same function, line, column and expression text as an ordinary call with the actual typed argument literals; sites in live functions remain in canonical live source. Results and faults are never cached.

**Admission (§2.3).** This improves the live sandbox's repeated picking of changing frame and coordinates without rebuilding a checked unit. Arguments are transient values, not state or escaping borrows; quiescence, migration, canonical IR and schema are unchanged. Only pure, checked code runs through the existing import table and guard; execution returns the ordinary value or synchronous trap with structured diagnostics. No new cell effect or authority is introduced, and replay supplies the same input values and existing capability observations. Host handles and loaded code are transient resources, discarded on release, reclamation or restart; they are neither checkpointed nor restored.

Interactive expressions and edits pass verification before execution.

#### 8.6.1 Interactive session: `zorn repl` (A64)

`zorn repl <target> [program.zorn | project.zornproj]` attaches to one running process and reads one command per line from standard input until `:quit` (also `:exit`, `:q`) or end of input. It resolves the target once; every later line addresses that socket, so another process with the same cell name cannot take over the session. Empty lines and lines starting with `//` are skipped.

| Line | Runs |
|---|---|
| `<expr>` (no leading colon), `:eval <expr>` | `eval <socket> <expr>` |
| `:exec [--returns T] <stmts>` | `exec` |
| `:call <fn> [json-args...]` | `call`; the arguments are a sequence of JSON values, so a string may contain spaces |
| `:state [path] [--limit N] [--offset N] [--depth N]` | `state`, the first word as `--path` |
| `:source` | `source` |
| `:source <file.zorn>` | writes the running canonical source to the file (temporary file and `rename`) |
| `:apply [program] [--migrate FILE] [patch options]` | `apply <program> --base <session base>` |
| `:inspect`, `:history`, `:tick [N]`, `:pause`, `:resume` | the command of the same name |
| `:help` | lists these forms |

Each line runs exactly as the standalone command of §8.3 against that process: the same verification, request, diagnostics and errors. The session adds no host method, no authority and no gate bypass. A line that fails — a usage error, a diagnostic, a refused or rolled-back request, an unreachable process — is reported and the session continues, so the author can correct the input in the same session.

**Exact base.** The session holds an optional *program* file and a *base* hash. At attach the base is the live `ir_hash`. A program named at attach must check and have exactly that `ir_hash`; otherwise the session does not start (`E_PATCH_STALE_BASE`, exit 1, `details.expected`, `details.actual`, `details.program`). `:source FILE` takes the text and its `ir_hash` from one `source` reply and makes FILE the program and that hash the base; FILE is one `.zorn` file, not a project manifest (`E_USAGE`). `:apply` defaults to the session program; `--base` and `--assume-current` are `E_USAGE` in a session. A committed `:apply` makes the applied file the program and the committed `ir_hash` the base; a diagnostic, a refusal or `--dry-run` changes neither. A change by another writer after attach is therefore `E_PATCH_STALE_BASE`, never silently reverted; after reviewing the live program, `:source FILE` rebases the session. Without a program, the first `:apply FILE` uses the hash read at attach, as `--assume-current` at attach would.

**Output.** In text mode each line prints exactly what its standalone command prints in text mode: results on stdout, diagnostics and errors on stderr. The attach line and warnings about the program go to stderr, and the prompt `<cell>> ` goes to stderr only when standard input is a terminal. In JSON mode there is no prompt and the session prints exactly one envelope when it ends: `command` is `"repl"`, and `result` has `cell_name`, `pid`, `socket`, `program`, `base_ir_hash`, `lines`, `failed` and `entries`. Each entry is the §8.3 envelope of that line's command plus `line` (the 1-based input line number) and `input`. A session that ends with `:quit` or end of input exits 0 whatever its lines reported; read `failed` and the entries. An attach failure exits with its error's code, and a read error on standard input is `E_IO` (exit 3). Ending the session never stops or changes the process. An agent that needs each reply before choosing the next command runs the separate commands instead.

**Admission (§2.3).** (1–2) No runtime mechanism: units and patches are the existing ones. (3) No new representation. (4) Effects and grants follow the existing `exec`, `call` and `apply` paths. (5) One envelope per line with registered codes, collected into one session envelope; no new code. (6) No new operation or trap. (7) Each mutation is recorded exactly as its standalone command records it.

### 8.7 JSON Value Encoding

One normative encoding of values is used by `state`, `eval`, and checkpoint metadata:

| Type | JSON |
|---|---|
| `bool` | `true` / `false` |
| integers | number, exact decimal (all 64 bits; consumers must not parse them as doubles) |
| floats | shortest decimal that round-trips; `"NaN"`, `"Infinity"`, `"-Infinity"` as strings |
| enum | variant name string |
| payload enum (§10.6.3) | unit variant: its name string; payload variant: `{"<Variant>": v}`, an object with exactly that one member |
| struct | object, fields in declaration order |
| `[T; N]` | array |
| `Seq<T>` | array of live elements in sequence order (§10.6.8) |
| `Option<T>` | `null` or `{"some": v}` |
| `Handle<T>` | `{"index": i, "gen": g}` |
| `Bytes` | `{"len": n, "hex": h}`. `h` is the lowercase hexadecimal spelling of the bytes of the requested page, two digits per byte. A buffer is a container: offsets and limits count bytes. |
| `String` | `{"chars": n, "text": t}`. `n` counts the code points of the whole string; `t` is the JSON string of the requested page. A string is a container: offsets and limits count code points (§10.6.18). |
| `Arena<T>` | `{"len": n, "slots": s, "items": [ {"handle": {…}, "value": v}, … ]}`. `len` counts occupied slots; `slots` is the high watermark (zero if never used, otherwise one past the highest index ever used), not allocated capacity. `items` lists occupied slots in index order, paginated. |

In typed `call` arguments, object fields may arrive in any order, but each decoded name must occur exactly once. Duplicate struct fields or `some` members at any depth are `E_CALL_ARG` before entry dispatch, including equivalent JSON escapes; there is no last-value-wins rule.

Every `state` reply states the value's type name and `type_hash`. The first array, arena, byte buffer, sequence or string visited in declaration order supplies `total` and takes the requested `offset` and `limit`. Arena offsets count **occupied values**, not slot indices or holes. Later containers, including nested ones, start at offset 0 with the default limit of 64.

At remaining `depth` zero, emit `null` instead of expanding a struct, array, arena, byte buffer, sequence, string or `Some` value. Set `truncated` if depth cut any value or any container returned fewer than its total items. A last page that omits earlier items, and an empty page beyond the end of a nonempty container, are therefore both truncated.

### 8.8 Generation-scoped navigation (A86)

This is the JSON payload contract for read-only navigation and the preconditions on any later edit using a visual selection. It reserves no CLI flags or wire methods. The existing `source` command still returns the complete canonical program.

**Scope and encoding.** A request is `{schema, base, query, offset?, limit?}` with `schema: "zorn.navigation/v1"`. The `base` is `{target, generation, ir_hash, commit_id}` obtained from one authorized observation of the published live program. `target` is an opaque host-incarnation ID supplied by the serving view. It is never reused on restart or inferred from a PID, name or socket path. `generation` is the published §7.6 `u64` generation. `commit_id` is the `u64` managed commit or `null` for standalone. `ir_hash` and all other hashes in this section are full lowercase SHA-256 hex. All integers use exact JSON decimal encoding. Opaque IDs are 1–64 ASCII letters, digits, underscores or hyphens. Objects have exactly the named fields, with `?` marking an optional field. Duplicate keys, unknown fields, wrong types, versions or ranges give `E_BAD_REQUEST`.

Use the existing wire and CLI envelopes (§§8.2–8.3, 8.5.1) when exposing a view. Check permission before resolving identities or reporting a live base. Compare every member of `base` against the current published base in one coherent read. A mismatch gives `E_NAVIGATION_STALE_BASE` with `details: {expected, actual}` containing the requested and current bases, respectively. Never silently retarget a query. An authorized result echoes the pinned `base`. Static facts are scoped to that program. A visual query also pins one immutable published observation of a frame. A later page repeats the same base and query and uses the returned offset. Refuse a stale base or missing frame on continuation just as on the first page.

**Static queries.** `def` is the §3 `{kind, name}` identity, where `kind` is `cell`, `type`, `field`, `variant` or `function`. Functions include hooks, entries and extern declarations. Member spellings append `.<member>` to the canonical owning cell or type. A function without a body has no outgoing sites. Locations are canonical spans (§3), with no authored path in these payloads.

| `query` | `items` element or snippet | Semantics |
|---|---|---|
| `{kind: "symbols", name, def_kind?}` | `{def, span}` | Exact, case-sensitive qualified spelling or, if `name` has neither `::` nor `.`, exact leaf spelling. `def_kind` optionally limits the definition kind. Each row represents a declaration. |
| `{kind: "calls", def, direction}` | `{caller, callee, span, role}` | `def` must be a function. `direction` is `incoming` (match `callee`) or `outgoing` (match `caller`). `span` is the call site in `caller`. `role` is `direct` for a resolved call or `possible` for each checked dispatch alternative at its canonical dispatch site. Intrinsics without declarations have no callee row. These are static edges, including unreached sites. |
| `{kind: "accesses", def, mode}` | `{function, field, span, role, access}` | `def` must be a field. `mode` is `read` or `write` and equals the returned `role`. Each row is a checked field projection in a function, with the projected place as its span. A load (including `move`) or a store is `access: "direct"` for the corresponding role. A compound assignment contributes both. An `in` argument contributes a `possible` read. An `inout` argument contributes a `possible` read and write. A projection through a borrow in a function body is classified by the operation at that site. These rows describe accesses to the declared field, with no claim about which runtime instance was accessed. |
| `{kind: "snippet", def}` | `span`, `text` | Byte page of the canonical declaration span, including its body where present. |

Sort static rows by span start, then end, then the byte order of the §3 canonical JSON row. Return distinct rows. A symbol search returns `ok` for one definition, `ambiguous` for several, and `no_match` for zero. Calls and accesses return `ok` for one or more matching sites and `no_match` for zero or a missing definition. A wrong definition kind for the query is `E_BAD_REQUEST`.

**Displayed frames.** A `frame` is `{window, present}` under the requested target. `window` is an opaque window-lifetime ID, freshly assigned on open. `present` is a `u64` increasing for each confirmed presentation in that window. Exhausted identity spaces must be retired before reuse. An observation binds that pair to the published `base`, the width and height in framebuffer pixels, and the renderer's immutable semantic evidence for the presented image. Submission, queue acceptance and trial activation are insufficient to establish this evidence. Admit at most the eight most recent recorded presentations per opted-in window. Evict old observations on overflow and discard them on window close or view loss. A provider may impose a tighter published bound, including a byte budget, and must drop an entire oversized observation. A missing, dropped, pending, evicted or different-base observation gives `frame_missed`. Never use the nearest or latest frame in its place.

`at` is `{x, y}` with `u32` coordinates, origin at the top left of the recorded framebuffer, before window scaling. The client must know the mapping from its selection to this framebuffer, including which presentation it observed. An out-of-frame point gives `no_match`. A client unable to confirm a pick because its target window is obscured or the window, transform or presentation is unknown must report `frame_missed` without submitting a guessed coordinate. An explicitly identified pixel in a retained frame is queryable even after the window becomes obscured. The view neither captures the desktop nor infers compositor visibility. For an authorized window, an unrecognized window lifetime gives `frame_missed`. A recognized window with semantic observations disabled gives `unsupported_renderer` before frame lookup. Raw RGBA submission supplies no semantic evidence by itself.

**Raw framebuffer observations (A98).** A trusted standalone frontend may opt one raw window into a private observation connection by passing one end of a Unix `SOCK_SEQPACKET` pair to the host in the inherited `ZORN_WINDOW_OBSERVATION_FD` descriptor. The next successfully queued raw open consumes that endpoint; it cannot attach to or authorize another window. An invalid or absent endpoint leaves raw windows unobserved. The frontend keeps the other endpoint private and authorizes each query for that window. If the view is lost, the window continues rendering but its observations are discarded.

The renderer supplies an immutable depth-tested ID plane, its object/role/owner bindings and the published `base` from the exact render that supplied the RGBA bytes. Zero denotes background; every other ID indexes a binding or an explicitly unattributed contribution. The frontend associates that evidence only with a successful submission and its exact per-window transport sequence, tracking the sequence independently of cell state across rollback. A failed or `EAGAIN` submission creates no association. The provider reports a fresh presentation only after the backend accepts the complete image, together with the sequence and SHA-256 of those exact RGBA bytes; a resize redraw has a new presentation ID but the same sequence and digest. Evidence resolves only when the sequence, digest, framebuffer size, window and published base all match. A digest match alone does not establish an ID plane: its origin remains a trusted-frontend responsibility. An absent, wrong, trial, lost or evicted association is `frame_missed`, never a later frame.

The frontend must retain the exact accepted render outside rollback and establish its association with the transport sequence. A confirmed sequence by itself, the latest pixels, or a cell counter that rollback can rewind cannot identify an ID plane. If concurrent submissions, a lost notification or rollback makes the association uncertain, do not register it. One valid alternative is exclusive single-in-flight submission: retain the accepted render at acceptance, wait for its provider confirmation before submitting another, and abandon the association on any uncertainty.

The provider keeps at most eight presentation records. The frontend keeps at most eight submitted observations and 64 MiB total, with at most 16 MiB for one pair of RGBA/ID planes, 32 KiB of binding metadata, 128 ID entries and 128 total role bindings. Exceeding any bound drops the whole observation while leaving presentation unchanged. Each nonzero ID indexes either an explicitly unattributed contribution or a nonempty list of role/owner bindings for one object. Point and whole-frame visual queries use the winning pixel IDs, not rectangular overlap or colors. At a point only the winning ID's object and declared roles are visible; an unattributed winner makes the result ambiguous. An absent role has no owner. Pixel-ID evidence alone does not establish original draw geometry, opacity or uniform draw color.

**Admission (§2.3).** The view and its bounded snapshots are external, explicitly reclaimed resources, not cell state, borrows or update points. Existing IR, Live Schema IDL, `window` imports and capability checks are unchanged. The inherited endpoint is supplied by the trusted frontend, not by cell code. Missing evidence yields the existing structured `frame_missed` result; other window errors retain their existing values. A replay of visual selection must supply the recorded confirmed presentations, their bases, ID evidence, transforms and missing/lost outcomes as well as ordinary window events and import results. Rollback cannot retract a displayed frame; restored or trial state must not be attributed to an earlier base. A restored process reacquires windows and observation channels.

An `object` is `{space, index, gen}` under the target and window lifetime. `space` identifies the renderer's object namespace or backing arena instance, `index` is `u32`, and `gen` is a nonzero `u64` lifetime counter. Reuse an index only with a fresh generation, retire the index before wrap, and use a fresh space when the backing collection is replaced, including replacement from a snapshot. A state-backed binding must also validate the underlying live handle (§5.4) or equivalent checked lifetime under its current schema. A slot number, draw order, color or memory address is insufficient. A `role` names an observable property channel registered by that renderer, such as `fill_color` or `stroke_color`. Its spelling uses the opaque-ID character and length constraints.

| `query` | `items` element | Semantics |
|---|---|---|
| `{kind: "visible_objects", frame, at?}` | `{object, roles}` | Distinct objects with proven visible contributions at the point, or anywhere in the frame if `at` is absent. `roles` lists distinct registered property roles for those visible contributions, sorted by ASCII byte order. |
| `{kind: "property_owners", frame, at, role, object?}` | `{object, owner}` | Candidate owners for that role on the visible contributors at the point. Optional `object` explicitly selects one lifetime. |

The `owner` sum type describes where an explicit change would belong:

| `owner.kind` | Complete object | Meaning |
|---|---|---|
| `instance` | `{kind: "instance", field, place, type_hash}` | `field` is the last checked field declaration projected by `place`. The path starts at the selected object's root and uses field names joined by dots and fixed-array indices in brackets, in decimal without leading zeroes. A descendant reached through recycled storage needs its own object lifetime. `type_hash` identifies the schema of the value at `place`. One object's value is the edit scope. |
| `shared_asset` | `{kind: "shared_asset", asset, revision, member}` | `asset` and `member` are logical IDs. `revision` hashes the exact asset bytes for an external asset or the renderer's declared deterministic encoding for a shared in-memory material. This scope can affect every user of that asset or material. It is neither an IR identity nor a file path. |
| `producer` | `{kind: "producer", function}` | `function` is the checked function definition under `base.ir_hash` that produces the property. Its span is available through static queries. A code edit can affect other callers or objects. |

Count only contributors with visible coverage after renderer clipping and occlusion. An object fully covered at the point by an opaque foreground object is excluded, even when named explicitly. A known empty point, absent role or proven absence of an owner gives `no_match` unless the hit is ambiguous. If the renderer cannot resolve visibility (including the selected object's visibility) or cannot establish the candidate set for a visible role, return `ambiguous` with only the proven rows, possibly zero. For a point with several proven contributors and no explicit object, return `ambiguous` even if only one contributor has the requested role. An explicit object may resolve such an overlap only with proof that it is visible. Distinct owners for the same object and role also give `ambiguous`. Never break a tie by array order, draw order, nearest color, or current state. Sort and deduplicate visual rows by the byte order of their §3 canonical JSON. A whole-frame visible-object list can have several objects and still be `ok` when coverage is resolved.

**Result bounds.** List results are `{base, status, total, items, next_offset}`. `offset` is a `u32` row offset into the sorted result (default 0). `limit` is in `1..=64` (default 16). `total` is the full `u32` count before paging and `next_offset` is the next row offset or `null` at or beyond the end. Compute `status` before paging. `no_match`, `unsupported_renderer` and `frame_missed` have zero total, empty items and `null` next offset. `ambiguous` can carry candidate pages and never carries an edit guard. A unique `property_owners` result with its item on the page additionally carries `guard`, as defined below.

Snippet results are `{base, status, span, text, next_offset}`. Here `offset` is a `u32` byte offset relative to the declaration's start (default 0) and `limit` is in `4..=4096` (default 4096). The result `span` is the absolute canonical range of `text`. Start on a code point boundary or give `E_BAD_REQUEST` with `details.reason: "snippet_offset"`. End at the largest code point boundary within the byte budget. At or beyond the declaration end return `ok`, an empty string, the empty range at the declaration end, and `null` next offset. A missing declaration gives `no_match`, `span: null`, empty text and `null` next offset. Else `next_offset` is relative to the declaration start, or `null` at the end. Enforce §8.2's 1 MiB request-line bound and a 64 KiB encoded result-object bound for navigation, in both modes. An unrepresentable count, declaration byte length above `u32` or over-budget result is `E_BAD_REQUEST` with `details.reason: "result_limit"`. Return each row and field whole.

**Authorization and mutation precondition.** A trusted standalone owner can use its existing local authority for canonical queries. Visual reads require explicit opt-in for the selected application's own window and renderer evidence. A delegated view exposes only explicitly authorized read-only projections of its one cell and, separately, projections for specifically authorized window IDs. The delegated view contains no local maps, native paths, provider connection or host control descriptor. Out-of-scope access is `E_NAVIGATION_DENIED`. A view or its IDs cannot grant caps, acquire a capture channel, run a unit or install code. Delegation does not widen §8.5.1.

A `guard` is `{base, selection, object, owner}`, where `selection` is the exact `property_owners` query including its optional explicit object selector. It records the unique frame selection without an authority token. A frame-guided edit requires an explicit scope matching that owner and must carry the guard to the existing verified mutation path. Standalone uses `apply`/`patch` with the exact base or verified `exec` for a state-only edit. Managed uses the source-only proposal and approval path with the exact commit and hash. An external asset write is outside this contract. A path without atomic guard enforcement cannot submit a frame-guided edit. In particular a client-side requery followed by today's unguarded submission is insufficient.

At the mutation gate, while serialized with state and generation changes and before any edit executes, authorize the guard in the same scope, then compare the entire `base`. On a mismatch return `E_NAVIGATION_STALE_BASE`. A guarded edit always uses the pinned base. Revalidate that the retained frame and point still establish the same selection, that the selected object lifetime is live in that target and window, and that its current role resolves uniquely to the same typed instance place, shared asset and revision, or producer definition. A newer presentation alone does not invalidate a still-retained selection. If validation fails, return `E_NAVIGATION_STALE_SELECTION` with `details.reason` equal to `frame`, `object` or `owner`, testing those conditions in that order. The frame check repeats `selection` without paging and requires a unique result matching the guard's object and owner. A guarded proposal checked earlier must repeat these checks at dispatch, including after approval. Keep the guard bound to the exact proposal through approval and retry. If the current binding and revision cannot be checked under the mutation gate, refuse with reason `owner`. Refusals make no edit. Existing verification, layout checks, grant approval, probation and rollback still apply. The selected owner guides authoring and supplies a precondition. The verifier still checks the entire explicit edit.

#### 8.8.1 Standalone query command (A91)

`zorn query <target> <query> [--base JSON | --ir-hash HASH] [--offset N] [--limit N] [--workspace PROGRAM] [--index-dir DIR]` is the trusted standalone owner's view of the static queries. `<query>` is `symbols NAME [--def-kind KIND]`, `calls FUNCTION (--incoming | --outgoing)`, `accesses FIELD (--read | --write)`, `snippet KIND NAME`, `context NAME [--def-kind KIND]`, or `--request JSON` with a complete request of §8.8. A request carries its own base and page, so `--request` excludes `--base`, `--ir-hash`, `--offset` and `--limit`. The other forms build exactly that request: `calls` names a `function`, `accesses` a `field`. The command adds no wire method and executes no cell code. `zorn help query` reports its usage, options and flags, as `help <command>` does for every command.

**Base.** One `inspect` with `brief: true` supplies `generation` and `ir_hash`; `commit_id` is `null`. The CLI is the serving view. It derives `target` from the kernel identity of the connected socket peer: `t` followed by the first 32 hex digits of the SHA-256 of the boot ID, the peer's pid from `SO_PEERCRED` and that process's start time. A restart or a reused pid therefore gives a different target. `--base` takes a base object, such as the `base` of an earlier result. `--ir-hash` pins only the hash. A mismatch with the observed base is `E_NAVIGATION_STALE_BASE` (exit 4). Without a pin the request uses the observed base. A malformed request is `E_BAD_REQUEST` (exit 2). No window opts into observations through this view, so `visible_objects` and `property_owners` are `E_NAVIGATION_DENIED` (exit 4).

**Published index.** The store is `--index-dir`, else `$XDG_CACHE_HOME/zorn/navigation`, else `$HOME/.cache/zorn/navigation`. It is created `0700` and must be a real directory owned by the user and not writable by group or others. It holds `<ir_hash>.zornnav` (§6) and the canonical `.zorn` rendering `<ir_hash>.zorn`, each written by temporary file and `rename`. An index is verified against its decoded IR when it is built, before publication. To serve a published index the CLI checks the file checksum, format, version and `ir_hash` against the base, the digest and length of the canonical source, that every span lies on code point boundaries inside its declaration, and that the reverse tables equal those implied by the rows. It neither fetches nor decodes the IR. A missing, corrupt, mismatched or untrusted entry causes one `source` request with `format: "ir"`. Those bytes must hash to the observed `ir_hash`; otherwise the CLI observes the base again, at most three times in all, and then refuses with `E_NAVIGATION_STALE_BASE`. The index is then rebuilt, reusing unchanged declarations from the newest other `history` generation with a published index, and published. An untrusted store is never written; the rebuilt index serves only that command.

**Result.** `result` has `request`, the exact request answered; `response`, the exact §8.8 result object; `matches`; `index`; `transfer`; and `workspace`. `matches` has one entry per item of `response`, and for a snippet one entry describing the whole declaration. A match has `reason`, `canonical` and `location`. `reason` is `qualified_name` or `leaf_name` for a symbol, `direct_call` or `possible_call` for a call, `<access>_<role>` (such as `possible_write`) for an access, and `declaration` for a snippet. `canonical` has the `span` and its 1-based `line`, `column`, `end_line` and `end_column` in Unicode scalars of the canonical source. `index` reports `outcome` (`loaded`, `built` or `updated`), `ir_hash`, `rejected` (why the published entry could not be served without the IR, or `null`), `previous` (the generation that supplied reused declarations), the `units`, `definitions`, `calls` and `accesses` counts, `recomputed` (the declarations computed by this command), `reused`, `elapsed_us`, `disk_bytes`, `published` and `publish_error`. `transfer` lists the `method`, `sent_bytes` and `received_bytes` of each request, counting whole request and reply lines, their totals, and `index_bytes_read` and `source_bytes_read` from the store. A `context` query is a `symbols` query. For a unique match `result.context` is `{def, pages}`. Its pages are `snippet` (the first page of the declaration) and, for a function, `callers` and `callees` (the first `incoming` and `outgoing` call pages) or, for a field, `reads` and `writes`. Each page is `{request, response, matches}` under the same base. Otherwise `context` is `null`. `ambiguous` and `no_match` are successful results.

**Workspace locations.** `--workspace PROGRAM` names a local `.zorn` or `.zornproj` complete program. The CLI reads and checks it as §10.1 specifies, in a private context whose diagnostics do not enter the envelope. Locations are returned only when its `ir_hash` equals the base's and its canonical rendering equals the served source. A canonical span maps when every formatter node with exactly that output range has the same authored range, in a file under the program's directory. `location` is then `{path, span}`: the `/`-separated path relative to that directory and the half-open UTF-8 byte range in that file. Otherwise `location` is `null`. `workspace` is `null` without the option, else `{status, ir_hash}`. `status` is `verified`, `stale` (a different `ir_hash`), `unmapped` (a different rendering) or `invalid` (unreadable or failing its check, with `error.code` and `error.message`; `ir_hash` is `null`). A workspace never changes `response`.

#### 8.8.2 Observation-guided edits (A92, A99, A103, A104, A105)

A trusted application frontend that holds an opted-in frame view (§8.8, the window provider's observation connection) and a standalone host connection can turn a request such as "the left sprite's fill" into exactly one owner and apply the smallest edit of the scope the requester names. The resolver is a library of the `zorn-cli` crate (`zorn_cli::observation_edit`), linked by that frontend. It adds no CLI command; the private host guard and watermark methods are for that trusted frontend, not a CLI view or cell code. A requester needs no file, line or object ID; it never receives the observation connection, the host socket or a native path.

**Bindings.** The trusted frontend declares, beside its renderer, how object namespaces and shared materials map to typed live state. A fixed-array *space binding* `{space, root, lifetime}` says that objects of `space` are the elements of the fixed array at state path `root` (§8.2), and that element field `lifetime` (a `u64`) holds the object's §8.8 `gen`; zero means no live object. The object `{space, index, gen}` is live when `root[index].lifetime == gen`. A *named space* instead maps each `index` to a distinct fixed state-field path, such as `world.car`. Its identity is that slot, not a replaceable occupant; the frontend may declare it only if the slot cannot be removed or reused during the pinned generation. Its `gen` is that generation, whose lifetime is checked at the host gate. Recyclable objects need an explicit lifetime counter and cannot use a named slot binding. A space cannot have both forms.

A *material binding* `{asset, path}` says that in-memory shared material `asset` is the struct at state path `path`, `member` naming one of its fields. Its §8.8 `revision` is the SHA-256 of the `state` JSON value of `path` (§8.7). A named object's shared-material binding also supplies a nonempty list of `{path, value}` ownership predicates per asset, with each path relative to the object and the value in its declared type's §8.7 JSON encoding. These must establish that the object still uses that asset; for example, both a material enum and a `None` override. Fixed-array shared bindings without predicates are valid only when their asset association is stable for the whole object lifetime. An owner without the necessary binding is located but is `unsupported` for editing.

A named slot may also bind a role to one producer function. The trusted frontend may declare this only when that role resolves to that function for the entire pinned generation, regardless of state changes. A producer edit needs this binding and an existing named-slot path; a missing binding is `unsupported` with reason `no_producer_binding`, a different bound function is `no_match` with reason `owner_changed`. Recyclable array slots are `unsupported` with reason `producer_lifetime`: the ordinary patch gate cannot check their lifetime atomically. The patch's generation precondition then protects both the named slot and its declared producer until the gate.

For a raw winner the renderer may declare distinct roles for an inactive instance override, the owner actually supplying its visible material, and its producer rule. An inactive override is an editable place, not the current source of the visible color. A shared-material role may name that material only while the object actually uses it, and its predicates must establish that fact. Role bindings are semantic facts supplied by the trusted renderer, not deductions from sampled pixel colors.

An editable value is a `bool`, integer or finite `f32`, or a struct, fixed array or `Option` recursively containing those values. An `Option` may be replaced as a whole, including `None` to `Some`; its payload is not addressed through an inactive option. Every material leaf must have the same supported types. The whole old value is compared, including option tags and every active leaf. An ownership predicate may also compare an enum. Values outside this subset are unsupported.

For `f32`, the host's finite §8.7 JSON number identifies the exact binary32 value obtained by nearest-even conversion. The old-value test distinguishes both zeros and compares all other finite values exactly; a NaN or infinity in an old value is unsupported, since JSON does not carry a NaN payload. Replacements accept finite JSON numbers parsed as binary64, converted to binary32 with nearest-even rounding. Reject nonfinite strings, magnitudes greater than the largest finite `f32`, and nonzero inputs that round to zero (`E_EDIT_UNSUPPORTED`, reason `value`). Preserve the sign of zero. The result's `value` reports the exact binary32 value widened to binary64, so a rounded replacement is visible to the caller.

**Request.** `{schema, base, frame, select, scope?, guard?, change?}` with `schema: "zorn.observation-edit/v1"`, the §8.8 `base` and `frame`, and the §8.8 encoding rules (duplicate keys, unknown fields, wrong types or ranges give `E_BAD_REQUEST`). `select` is `{role, at?, region?, color?, object?}`: `role` is a registered property role; `at` is a framebuffer point; `region` is `left`, `right`, `top`, `bottom` or a framebuffer rectangle `{x, y, width, height}`; `color` is `#rrggbb` or `#rrggbbaa`, the color the renderer drew; `object` is an explicit §8.8 object. `at` excludes `region` and `color`. `scope` is `instance`, `shared_asset` or `producer`. `change` is `{value}` (a JSON value, §8.7, of the edited place) for a state scope or `{patch}` (complete patch source, §4) for `producer`. A request without `change` is a *locate*; with `change` it is an *edit*, which also requires `scope` and `guard`.

**Locate.** Authorize the window first (`E_NAVIGATION_DENIED`), then compare `base` with the current base observed on the host connection (`E_NAVIGATION_STALE_BASE`). With `at`, the selection is exactly the §8.8 `property_owners` query, with its statuses. Otherwise the candidates are the draws of the pinned frame that are proven visible somewhere in it and bind `role`, restricted by `color` (exact match of the drawn RGB, and alpha with `#rrggbbaa`), `object` and `region`. A draw is in a region when the center of its clipped bounds is inside the rectangle; a named half is the half of the framebuffer on that side, and a center exactly on the middle line is in both halves. A proven-visible draw without semantic binding that passes the same filters means the candidate set is unknown: `ambiguous`. Several candidate objects, or several distinct owners of the one object's role, give `ambiguous`; none gives `no_match`; a proven absence of an owner gives `no_match`. Ties are never broken by position, draw order or current value. A unique owner with a requested `scope` of another kind gives `scope_mismatch`. A unique owner without a binding, or whose value or material is not editable, gives `unsupported` with `reason`.

The result is `{base, status, reason, candidates, target, scope, current, affected, source, persistence, guard}`. `status` is a §8.8 status, `scope_mismatch` or `unsupported`. `candidates` lists up to 64 `{object, owner, bounds, rgba}` rows sorted by canonical JSON (an unbound draw has `object: null` and `owner: null`). For a unique owner `target` is `{object, role, owner, bounds, rgba}` and `scope` is the owner's kind. `current` is `{path, type, type_hash, value}` of the edited place, read from live state, or `null` for a producer. `affected` lists the objects in the frame whose `role` binds the same owner: only the target for `instance`, every visible user of the same asset and member for `shared_asset`, and every visible object drawn by the producer for `producer`. `source` is the canonical declaration of the producer function, served from the published navigation index (§8.8.1) without the whole program, and `null` for state scopes. `persistence` is `state` (the change alters live cell state, and the store's checkpoints when the host has one, never the program or project source) or `code` (a new generation). `guard` is `{base, frame, select, object, owner, current}` with `current` the value of `current` or `null`; it is present only with `status: "ok"`. Every other field is `null` or empty when not established. A locate makes no change.

For a raw frame, only `at` selections are supported. Each candidate and target has `bounds: null` and `rgba: null`; these fields do not contain a synthetic one-pixel rectangle or a sampled shaded pixel. Without `at`, including region or color filters, return `unsupported` and no guard. A renderer with independently proven draw bounds and uniform draw color may instead use the ordinary scene evidence contract. Raw producer edits follow the generation-stable named-slot binding above. Instance and shared-material edits retain the existing cell-thread guards.

**Edit.** Require the guard's `base`, `frame` and `select` to match the request; a mismatch is `E_BAD_REQUEST` with reason `guard`, and a guard without `frame` is `E_BAD_REQUEST`. Rerun the locate against that exact `base`, `frame` and `select`. A changed base gives `E_NAVIGATION_STALE_BASE`; a frame that is no longer retained, or no longer yields a unique target matching `guard.object`, gives `E_NAVIGATION_STALE_SELECTION` with reason `frame`; a different owner gives reason `owner`. A requested scope other than the owner's gives `E_EDIT_SCOPE_MISMATCH` with `details: {requested, resolved}`. A state scope requires `change.value`, a producer `change.patch`, otherwise `E_BAD_REQUEST`. An unsupported owner, value type or base with a `commit_id` gives `E_EDIT_UNSUPPORTED` with `details.reason`.

- **State scopes** (`instance`, `shared_asset`) are a verified `exec` unit (§8.6) built against the live IR and submitted with `base_ir_hash` and `base_generation` equal to the pinned base, on the connection whose peer identity defines `target`. The host checks both in the cell thread before the unit runs (§8.2), so the base comparison, the remaining checks and the write are one transaction serialized with ticks, patches and other units. The gate checks a named slot's generation; for an array the unit first checks `root[index].lifetime == gen` (failure gives reason `object`). For a named shared owner, the unit then checks every declared ownership predicate. It checks the guarded old place for both scopes and, for `shared_asset`, every leaf of the material whose hash is the located revision (failure gives reason `owner`). Only then does it assign `change.value`. A failed check returns without writing. The application's next step and presentation draw the new value through its normal path; the resolver neither ticks nor redraws.
- **Producer** is an ordinary patch. It is verified against the live program, then must change exactly the located function, may add functions, and must not remove a definition, change a type, migrate state or request a grant; otherwise `E_EDIT_SCOPE_MISMATCH` with `details.changed`, `added` and `removed`. It is built and submitted with `base_ir_hash` and `base_generation`, under the existing verification, probation and rollback.

A successful edit returns `{base, scope, target, persistence, source_changed, durable, generation, ir_hash, previous}` and the members of its kind. A state edit has `source_changed: false`, the unchanged `generation` and `ir_hash`, `previous` (the replaced value), `path` and `value` (the written place and value) and `unit` (the generated statements, also recorded in history). A producer edit has `source_changed: true`, `generation` and `ir_hash` of the committed program, which the author's workspace files do not yet contain, `previous` (the replaced `ir_hash`), and `changed`, `added` and `owner`. `durable` is whether the host has a store (its history entries carry `commit_id`); a state edit survives a restart exactly then. The host's errors keep their codes, except that `E_UNIT_STALE_BASE` and `E_PATCH_STALE_BASE` for a guarded edit are reported as `E_NAVIGATION_STALE_BASE` with the observed base as `actual`.

**Managed hosts.** A base with a `commit_id` is refused before any connection is used: `E_EDIT_UNSUPPORTED` with reason `managed_source_only` for a state scope and `managed_proposal` for a producer, whose `details.proposal` is `{patch, base_ir_hash, commit_id}` for the managed proposal path (§8.5.1). That path does not yet carry a guard to dispatch, so it is an ordinary unguarded source proposal; this library does not submit it.

**Recorded frames.** For a renderer whose output does not go through the window provider, and for tests, `RecordedFrames` retains the same evidence for up to eight presentations per window and answers like a frame view: an evicted presentation is `frame_missed`.

**Admission (§2.3).** (1–2) No runtime mechanism; observations stay outside cell state, and edits are ordinary units and patches at update points. (3) Bindings name typed state paths and Live Schema fields; there is no new representation. (4) The edit uses only the owner's existing `exec`/`patch` authority, with no grant; managed hosts receive only a source proposal. (5) Ambiguous, empty, unsupported and stale outcomes are structured, with two new registered codes. (6) The checks and the write are defined operations of a verified unit. (7) A state edit is recorded in history and the journal as any `exec`; a producer edit is a generation.

**Named-slot and material admission (§2.3).** Editing the sandbox car's optional color or a shared trunk material uses ordinary typed state and a verified `exec` unit. (1–2) No new allocation mechanism, escaping borrow or update point. (3) Named slots and predicates project existing reflected fields, options and scalar layouts; canonical IR and schema are unchanged. (4) No new capability or ambient authority. (5) Existing structured stale and unsupported outcomes distinguish failed guards and invalid values. (6) Finite comparisons, signed-zero tests and construction use defined language operations; invalid inputs are refused before submission. (7) The unit is journaled as an ordinary state edit, and its values retain existing checkpoint and replay semantics.

**Raw point-edit admission (§2.3).** This lets the sandbox edit a selected object's inactive override, active shared material or generation-stable producer without fabricating a rectangle or color. (1–2) Evidence remains bounded outside cell state; no borrow or update point changes. (3) Bindings refer to existing schema fields and functions; no canonical representation changes. (4) Existing authorized `exec` and `patch` paths add no capability. (5) Unknown, ambiguous and stale facts remain structured results. (6) No operation relies on unverified geometry. (7) Replay supplies the same confirmed frames, role bindings and missing outcomes; edits use the existing journal and generation lineage.

#### 8.8.3 Delegated managed navigation (A93)

A delegated agent can answer the static §8.8 queries for its one managed cell on the stream it already holds (§8.5.1). It reads no operator file, does not enumerate other cells, and gets no local index. The supervisor is the serving view. Two agent methods join both public tables (wire 2 and negotiated wire 3). The operator endpoint does not have them. They add no host method or mutation path; A96 adds a private wire 3 IR read form for the existing `source_open`.

| Endpoint / method | Parameters | Result |
|---|---|---|
| Agent `navigation_base` | `{}` | `{base}`: the published §8.8 base of the cell |
| Agent `navigate` | exactly one complete §8.8 request | the exact §8.8 result object |

**Base.** In one coherent sample, under the mutation gate, the supervisor takes the durable head's `commit_id` and `generation` and the active `ir_hash` from a host inspection that matches its verified host journal. This is the same check as `inspect` and `source`. `commit_id` is never `null`. `target` is `m` followed by the first 32 hex digits of the SHA-256 of `zorn.managed-target/1:<instance>:<launch>`. Here `<instance>` is a random 128-bit value drawn when the supervisor opens its host, and `<launch>` counts the hosts that supervisor has installed as ready. A recovery relaunch, an operator `restart` or a new daemon therefore yields a new target, even for the same durable commit. The agent then observes the base again. A host that is not ready gives `E_CELL_BUSY`, as for other host reads.

**Checks.** The request is decoded first. Wrong schema, duplicate keys, unknown members (including any patch, path, grant or proposal field), wrong types or out-of-range pages give `E_BAD_REQUEST` with `details.reason: "invalid_params"`, before any host access. A request line above the managed 1 MiB ceiling closes the stream like any oversized frame. No window is authorized on a delegated managed stream. So `visible_objects` and `property_owners` give `E_NAVIGATION_DENIED` (`details.reason: "no_authorized_window"`) before the base is sampled, and that refusal reports no live base. Next, the whole `base` is compared with the sample. A mismatch gives `E_NAVIGATION_STALE_BASE` with `details: {expected, actual}`. A same-IR repair changes `commit_id` and is stale. A failed, rolled-back, denied or still-pending proposal publishes nothing, so the earlier base still answers. Answers follow §8.8: statuses, sorting, `offset`/`limit` pages, the 64 KiB result-object bound (`result_limit`) and snippet code point rules. The 16 MiB managed reply frame is never the binding limit.

**Index.** An answer depends only on the sampled `ir_hash`. The supervisor keeps the verified indexes of at most the two most recently used `ir_hash` values in its own memory. After a rollback or a refused proposal, the current program is served without a rebuild. On a miss, still under the gate that took the sample, it reads that generation's canonical IR from its private host with the host wire 1 `source` form (`format: "ir"`), or with the private wire 3 pinned `source_open {"format":"ir"}` and shared chunk verbs. The wire 3 transfer uses a private file and the supervisor's transfer budgets; the pinned `commit_id` and `ir_hash` must match the sample. The bytes must hash to the sampled `ir_hash`, or the private link is treated as untrustworthy (§8.5.1 recovery). The supervisor releases the gate and builds the index as in §6 (Optional navigation projections). It decodes only checked canonical IR whose digest it compared. It never runs the frontend on agent-supplied text. It writes no index file and uses no client path or store. The legacy backend's 1 MiB canonical source bound keeps that IR well inside the private reply frame.

**Scope.** Results contain only §3 definition identities and canonical spans of the published program of this one cell. They contain no native path, grant set, proposal, receipt, other client's transfer object, ledger or store reference, and no workspace location. Navigation journals nothing, starts no build, records no intent and dispatches no host call that changes state. A base is no authority. An agent that has located and read a definition authors an ordinary patch. The patch is anchored at `base.commit_id` and `base.ir_hash` and goes through the exact-base `verify` and `submit` of §8.5.1. Those recheck the pair under the gate. Added capabilities still wait for operator approval. Managed `exec`, `eval`, `call`, `tick` and `apply` remain unavailable. Without frames there is no §8.8 guard on this path.

**CLI.** `zorn managed --fd FD navigation_base --json` and `zorn managed --fd FD navigate --json` read their params from stdin like every managed method. The CLI decodes the request locally with the same checks: a malformed request is a usage error (exit 2) and is not sent. Service refusals exit 4.

**Admission (§2.3).** (1–2) No cell value, borrow or update point. The index lives in supervisor memory outside cell state. (3) Static facts come from the canonical IR named by `ir_hash`. (4) No effect, capability or host method is added, and the delegated view stays one cell and read-only. (5) Structured envelopes with registered codes. (6) No operation or trap. (7) Queries are pure functions of the sampled base and leave no durable record.

---

## 9. Implementation Stack & Repository Layout

### Chosen Stack
- **Compiler, Verifier & CLI (`compiler/`):** **Rust** (stable Cargo workspace) — exhaustive ADTs for AST/IR/borrow states, memory safety in the TCB, future integration with **Cranelift**.
- **Runtime (`runtime/`):** **C17** with zero third-party dependencies — portable, trivially auditable, and a clean path to a freestanding port.
- **v0.1 code generation:** C17 compiled by the system `cc` into `.so` bundles under the contract of §6.

### Repository Layout

```text
zorn/
├── README.md
├── DESIGN.md                  # this document
├── AGENTS.md                  # agent workflow rules + hard invariants
├── Makefile                   # top-level build, test, ASan/UBSan & E2E targets
├── research/                  # foundational papers + annotated index
├── .tickets/                  # backlog (managed via agenticket)
├── compiler/                  # Rust workspace
│   ├── Cargo.toml
│   └── crates/
│       ├── zorn-syntax/         # lexer, parser, AST with trivia, lossless formatter, Diagnostic type
│       ├── zorn-ir/             # typed IR, canonical JSON, hashing, layout engine, manifest, source rendering
│       ├── zorn-check/          # types, ownership/borrows, caps, platform check, patch merge, migration planning
│       ├── zorn-codegen-c/      # C17 generator, layout proofs, reflection tables, bundle builder
│       └── zorn-cli/            # the `zorn` binary
├── runtime/                   # zero-dependency C17 host runtime
│   ├── Makefile
│   ├── include/zorn_rt.h # the ABI (§7.1)
│   ├── platform/base.zornplatform.json
│   ├── src/
│   │   ├── domain.c           # allocation domains
│   │   ├── arena.c            # generational Arena<T>
│   │   ├── guard.c            # traps, safepoints, deadline watchdog, signal backstop
│   │   ├── json.c             # JSON writer + minimal reader
│   │   ├── reflect.c          # type-table walker: JSON, paths, clone, destroy
│   │   ├── platform.c         # base platform providers + import registry
│   │   ├── host.c             # cell runner, swap state machine, history, parking
│   │   ├── rpc.c              # Unix-socket NDJSON server + registry sidecar
│   │   ├── unit.c             # eval/exec units
│   │   ├── store.c            # generation store, journal, checkpoints
│   │   └── main.c             # `zorn-host`
│   └── tests/                 # C17 unit tests under ASan + UBSan
├── examples/                  # counter, live_sim
├── tests/
│   ├── conformance/           # executable language specification (.zorn + expected outcomes)
│   └── e2e/                   # end-to-end tests against real processes
├── bench/                     # overhead and latency benchmarks
└── skill/zorn/SKILL.md   # operating guide for AI agents
```

---

## 10. Linux language roadmap

| Milestone | Scope | Key Unlock |
|-----------|-------|------------|
| **v0.1 — User-Space Living Prototype** *(qualified baseline)* | One cell; verifier, C17 codegen and host; live inspection, edits, migration, probation, rollback and durable restart. [Qualification and limits](tests/verification/README.md#integrated-v01-handoff-to-v02). | Proves the live path with a **trusted** native client. |
| **v0.2 — One supervised cell** *(qualified baseline)* | Source-only single-cell updates, separate operator approval, qualified builds and crash recovery. [Release evidence and limits](tests/verification/README.md#v020-release--qualified); [completed queue](HISTORY.md#v02-implementation-queue). | Proves an agent with **less OS authority** can change the running program without gaining the operator's authority. |
| **v0.3 — Reproducible multi-file programs** *(qualified baseline)* | Local project composition, member-level diagnostics, and offline derivation of an ordinary patch against an exact base. [Release evidence and limits](tests/verification/README.md#v030-release--qualified); [completed queue](HISTORY.md#v03-implementation-queue). | An author can organize a stateful application across files and deliver a live edit without handing the supervisor a filesystem path. |
| **v0.4 — Fixed-array extents** *(qualified baseline)* | Read the extent of an array place and inherit it in a repeat initializer (§10.3). No general constants, array views or runtime resize. [Release evidence and limits](tests/verification/README.md#v040-release--qualified); [completed queue](HISTORY.md#v04-implementation-queue). | Grow the live FIFO by editing one declared extent; migrate a wrapped queue using its **old** extent. |
| **v0.5 — Exact-base managed handoff** *(qualified baseline)* | Local preparation of existing verify/submit params from one saved `source` reply, a pristine program and its edited copy (§10.4). [Release evidence and limits](tests/verification/README.md#v050-release--qualified); [completed queue](HISTORY.md#v05-implementation-queue). | Detect a stale authoring workspace before it can silently revert an unrelated change; preserve the exact commit number without hand-assembling JSON. |
| **v0.6 — Disk-backed cold restart** *(qualified baseline)* | Reopen one managed cell on its original ext4 disk after orderly shutdown and after loss of the Linux guest (§10.5). [Release evidence and limits](tests/verification/README.md#v060-release--qualified); [completed queue](HISTORY.md#v06-implementation-queue). | Establish which acknowledged state and decisions survive beyond the lifetime of an OS instance. |
| **1.0 — General-purpose Linux language** *(active development target)* | Local tools, libraries, interactive development, live server, playable game and measured application performance (§10.6). | An ordinary user can install, write and live-edit their own applications. |
| **Long-term research — proof-carrying patches and a freestanding runtime** *(no release assigned)* | Verifiable patch certificates, a small verifier, and an isolated runtime/driver experiment on QEMU. | Investigate an agent-evolvable kernel without making it a prerequisite for using the language in user space. |

**Unscheduled ideas, not a release queue.** The [supervisor sketch](.tickets/tk-92844c.md) is superseded by §8.5.1. These historical sketches supply background. §10.6 admits specific Linux application outcomes from a subset of them: [multi-cell and atomic patch sets](.tickets/tk-549aab.md), [native providers and desktop I/O](.tickets/tk-955a52.md), [payload enums](.tickets/tk-ef6eae.md), [collections and slices](.tickets/tk-8ac186.md), [modules, generics and closures](.tickets/tk-19b2b0.md), [record/replay and shadow probation](.tickets/tk-f05561.md), [MCP](.tickets/tk-60de4e.md), [object caching](.tickets/tk-0355a2.md), [host self-upgrade](.tickets/tk-c10e10.md). Only an admitted amendment and dependent implementation tickets schedule an idea. A roadmap direction is not an instruction to claim work.

### 10.1 v0.3: Reproducible multi-file programs

**Release criterion:** edit a multi-file application locally, produce the same checked program as its single-file equivalent, then change the running cell using only an ordinary source patch. The deliverable is an authoring toolchain for **one cell**, not namespaces, imports, a package registry or separately linked compilation units.

**Project input.** An explicitly supplied `.zornproj` is a UTF-8 JSON object, for example `{"format":"zorn.project/v1","sources":["types.zorn","queue/operations.zorn","cell.zorn"]}`. Both keys are required exactly once; there are no other keys. Format `zorn.project/v2` additionally accepts `name` and `libraries` (§10.6.6, A67); a v2 manifest without them composes exactly like v1. Format `zorn.project/v3` additionally accepts `version` and `requires` (§10.6.9, A70). `sources` is a nonempty array of distinct strings in declaration order. Each directory component and the final filename stem match `[A-Za-z0-9_-]+`, separated by `/`, with literal `.zorn` as the suffix. Membership is explicit: no absolute paths, `.`/`..`, backslashes, globs, nested manifests, directory scanning or lookup relative to the process cwd.

Open the selected manifest as a regular file, refusing a symlink at its final component. Resolve each member relative to that manifest's directory, refusing symlinks at **every** member component and non-regular leaves without blocking or reopening a checked name unsafely. Read each listed member once per program input and use those bytes in every later stage. There is no atomic snapshot promise if another process edits several files concurrently.

**Local input size (A94).** Trusted local operations have no fixed byte ceiling on a manifest, member, or complete project, and no fixed ceiling on the number of source members, library edges, reachable library projects, or version requirements. This applies to every path that consumes a complete project, including `check`, `pack`, `ir`, `build`, `run`, standalone `apply`, both project operands of `diff` and `prepare`, and offline `package` and package use (§10.6.9). Standalone request frames (§8.2), managed frames, transfers, source and build budgets (§8.5.1), and the saved reply and patch limits of `prepare` (§10.4) apply at their own boundaries. Use ordinary packed source at the managed boundary.

- **Representation.** Check lengths, offsets, counts, indexes, aggregate arithmetic and allocation-size calculations before using or narrowing them. A value must fit the representation that consumes it, such as a native buffer length, package unit index, source position or fixed-width ABI table count. Reject at the first unrepresentable operation. No wrapping, truncation or substitution of a format-wide byte or count cap for a narrower representation check. Existing syntax, type and layout rules still apply.
- **Resources and operator quotas.** Use fallible resource acquisition and report recoverable exhaustion, including memory, descriptors or scratch space. Operators may impose documented quotas on a local invocation, for example on bytes read, graph entries, memory or scratch usage. Such quotas are policy for that invocation and are never encoded in the project or package format. An implementation must avoid process aborts on detectable exhaustion and leave room to report the failure.
- **Accounting and publication.** Charge a byte-read quota on bytes actually obtained from the pinned input files, including JSON whitespace and members of listed but unimported transitive libraries. File metadata may inform allocation but cannot decide whether a read fits. Maintain checked totals across the operation. For a count quota on library projects, a manifest reached repeatedly counts once; member entries and library edges remain counted individually when quotas measure those dimensions. On a representation, resource or quota failure, discard staged output and preserve any pre-existing destination. Finish these checks before emitting a result artifact or submitting an update or launching a host. The error envelope is still returned under §8.3. The stdout delivery rules of §8.3 apply once publication starts.

| Input failure | §8.3 outcome |
|---|---|
| Bad descriptor encoding, JSON, keys, format or empty `sources`; invalid member spelling; repeated member spelling | `E_USAGE`, exit 2. `error.details` has the manifest `path`, `reason` (`schema`, `path`, `duplicate` respectively), and zero-based `index` for a bad member. Duplicate JSON keys are `schema`. |
| Unrepresentable size, resource exhaustion or exceeded operator quota | `E_INPUT_RESOURCE`, exit 3. `error.details` has `path` (affected input, or the root input for an aggregate failure without a specific entry), `reason` (`representation`, `resource` or `quota`), and `kind` naming the representation or resource measured (for example `abi_trap_site_count`, `file_descriptors` or `input_bytes`). Include `limit` and `observed` when known and the zero-based `index` when a list entry is responsible. An exceeded quota reports the configured maximum and the amount observed at detection, as exact integers in the measured units. |
| Manifest/member cannot be opened or read as specified (including a link or non-regular file) | `E_IO`, exit 3, with the path that failed. |
| Invalid member source, a patch as a member, or an invalid combined program | Existing compiler diagnostics, exit 1: e.g. `E_LEX_INVALID_UTF8`, `E_FILE_KIND`, `E_DUPLICATE_DEF`, `E_CELL_COUNT`. A `.zornproj` is not a way to turn a parser error into a filesystem error. |

**Composition and locations.** Parse each member as zero or more *complete* top-level program declarations; a token or declaration cannot straddle files. Append items in list order, retaining the language's existing name resolution and exactly-one-cell check across the whole program. Carry a fragment's unattached EOF comments before the next item's own leading comments, across empty/comment-only members; any remainder is the program footer. Inline trailing comments stay on their original node. Do not insert source markers. Lexing/checking diagnostics and fixes use the manifest parent joined with the member spelling and that member's original byte offsets and 1-based Unicode positions. A whole-program diagnostic without a more precise location anchors at the last member's EOF. Runtime and inherited-patch sites still refer to canonical source (§3).

Relocating, renaming or repartitioning members while preserving ordered declarations and attached trivia must preserve packed source bytes, canonical IR bytes, IR/type/body hashes, Live Schema IDL and, on the same target/profile, generated C and `bundle_hash`. Changing declaration or comment order is **not** guaranteed to preserve `ir_hash`. The manifest, file paths and authored spans are not serialized into the live program. No claim about identical native binaries across toolchains.

| Local command | Qualified v0.3 contract |
|---|---|
| `check`, `ir`, `build`, `run`, standalone `apply` | Accept an explicit `.zornproj` wherever a **complete program** is accepted. `build queue.zornproj` defaults to `queue.zornbundle`. Existing `.zorn`, bundle, stored-cell and `apply --base` behavior stays intact. `fmt` remains single-file; patch and migration inputs remain individual patches. |
| `zorn pack <project.zornproj>` | Statically check and emit canonical `.zorn` verbatim to stdout. With `--json`: `result.text`, `result.ir_hash` (hash of canonical IR, **not** of text). No rewriting the project, build, or host needed. |
| `zorn diff <base> <edited> [--migrate FILE]` | Both operands are checked full programs (`.zorn` or `.zornproj`). Derive against the full base IR hash; reparse and verify the emitted patch and its migration against the base; check that it represents the edit under the existing `apply` merge-order rules. Model the edited declared caps as a hypothetical ceiling **only for local verification**. Text stdout is solely the ordinary patch; JSON `result` has `text`, `base_ir_hash`, resulting **merged** `ir_hash`, and `reordered`. Same unrepresentable edits, no-op/repair distinction and migration-file rules as `apply`. No live target, grant, receipt, commit ID, compiler subprocess or filesystem write. |

`build` must not replace a descriptor, source member or single-file input with a bundle artifact. Likewise `apply --emit-patch` must not replace its edited source, descriptor, member or migration input. Check output aliases against recorded paths and opened file identities, including hard links. Refuse an alias with `E_IO` before writing any artifact or submitting. Overwriting independent output from a previous build or emit remains valid. This is not a workspace transaction (§10.1).

**Managed handoff.** The operator may `pack` an initial program; `zornd --initial` still consumes ordinary source. The agent saves the text and exact commit/hash pair from one managed source snapshot (§8.5.1), uses that text as its `diff` base, checks `base_ir_hash` against the saved hash and supplies the saved pair to managed `verify`/`submit`. Do not fetch a newer commit ID to go with an old edit: even the same IR hash can refer to a different state. Patch input to the service consists of ordinary patch bytes and the handoff metadata. Local verification cannot authorize a capability, skip probation, increase frame limits or bypass the supervisor's independent checks. No managed `pack`, `diff`, `apply`, project paths or native payloads.

When editing a separate project, first compare the **pristine** project's checked `ir_hash` with the saved live hash. A `diff` from saved live text to a stale workspace can otherwise describe a valid patch that also reverts a colleague's work. On mismatch reconcile the pristine project before reapplying the intended edit. The service cannot infer an author's intent from the resulting patch.

**Admission (§2.3) and proof.** (1–2) No new runtime allocation, borrow, entry or update point. (3) One existing canonical IR and schema. (4) Imports and capability approval stay on the existing path. (5) Structured diagnostics name the authored member, or the canonical live source where appropriate. (6) No new runtime operation or trap semantics. (7) File ordering is explicit; state, checkpoints and replay do not depend on the authoring tree. [The qualification record](tests/verification/README.md#v030-release--qualified) covers the independent FIFO oracle, both live modes, retained v0.1/v0.2 gates and exact tested revision: **0.3.0 / ABI 1 / wire 2**.

**Size amendment admission (§2.3).** An author can grow the Linux word counter with generated sources and shared libraries, then pack it, distribute it and rebuild outside the checkout. (1–2) Only local tooling acquires additional resources, with the same runtime lifetimes, borrows and update points. (3–4) Composition yields the existing canonical IR and Live Schema IDL, and the same verifier checks all capabilities. (5–6) Checked representation and resource failures report a structured cause before publication. (7) On success the same inputs yield the same artifacts across resource budgets, with unchanged checkpoint and replay semantics. [Contract vectors](tests/projects/large-input-contract/README.md) cover the retired bounds, path-independent identity, offline inputs and failure atomicity.

### 10.2 Choosing what follows

- **Linux 1.0 selection: data-carrying enum variants.** The Linux I/O and parser workloads need typed success and error payloads. Specify exhaustiveness, `Copy`/`Owned` and borrow behavior, tag/payload layout and hashing, reflection, migration of active variants and checkpoint round trips. Splitting declarations across files is not an implicit admission of modules, generics or closures.
- **Backend candidate: faster verified builds.** The [qualified v0.2 latency run](tests/verification/README.md#cold-managed-patch-latency) measured 117.13 ms median agent round trip and 103.09 ms median confined verify/build on its 1 MiB case. These are different intervals, not a forecast. Before selecting Cranelift or a cache, repeat the workload on a common revision and compare against C17. An alternate backend must first demonstrate one target with equivalent traps, safepoints/stack bounds, layouts, artifact identity and isolated loading/restore. A second architecture needs its own ABI/profile and qualification. W^X, replacing `cc`, and end-to-end **<15 ms** are research goals, not v0.3 acceptance criteria.
- **Beyond one cell.** A second cell is not just another source file. Require a concrete need for communication, durable mailbox state and failure-atomic patch sets before scheduling multi-cell work. Keep the existing constraints below and the archived sketches; none is a release assignment.

### 10.3 v0.4: Fixed-array extents

**Why now.** Growing the qualified FIFO from four to eight slots required five program edits in three members: array type, capacity helper, two invariants and initializer. Its migration separately hard-coded the old modulus. One missed edit can still type-check and change which jobs are visible. Make the field declaration the single source of capacity. The array and matrix benchmarks also repeat declared bounds. Neither a payload enum nor a new backend solves this problem.

| Expression | Meaning and limits |
|---|---|
| `p.len` for a fixed-array place `p: [T; N]` | A read-only computed `usize` equal to `N`. A place starts at a live binding (including `state` or `old`), followed by existing field/index projections. Resolve the place exactly once in ordinary evaluation order, including all index effects, bounds, handle-generation, ownership and borrow checks; do not copy, move or scan its elements. Valid with `Owned` elements. For `rows[i].len`, an invalid `i` still traps. An array-valued temporary is not a place (`E_TYPE_MISMATCH`). Ordinary struct fields named `len` are unchanged; arena population still uses `arena_len(in a)`. |
| `[e; _]` in a value expression | An expected **concrete** `[T; N]` supplies the count; check `e` against `T`, evaluate it **once** and repeat its `Copy` value as for `[e; N]`. Use the same expected-type propagation as other contextual expressions (typed binding, assignment, field, parameter, return or nested repeat). No expected type: `E_TYPE_ANNOTATION_NEEDED`; known non-array: `E_TYPE_MISMATCH`; non-`Copy` element: `E_NOT_COPY`. A later use cannot supply a missing type. This is not `[T; _]` in a type or an inference rule for arbitrary declarations. |

`p.len` is a value, not addressable array storage: `in p.len` borrows a scalar temporary, assignment or `inout` is `E_MUTATE_IN`, and `move p.len` is `E_TYPE_MISMATCH`. No global name is reserved. The rules apply in normal functions, invariants, live units and user migrations. In a migration `old.items.len` reads the **old** type even when the new field has the same name; `[0; _]` in the replacement struct takes the **new** field type. For example, initialize `let mut next = QueueState { items: [0; _], head: 0usize, ..old };`, fill `next.items[i]` from `old.items[(old.head + i) % old.items.len]` for `i < old.len`, then `return next;`. No mutation of `old`; changing the extent still changes the concrete state layout and requires a valid migration.

**Identity and compatibility.** `p.len` uses the ordinary typed `field` node. `[e; _]` retains its authored spelling in the surface and uses an additive `context_repeat` expression tag in `ir/v1`: its `value` is the one child expression; its `type` is the resolved concrete array, never `_`. Preorder visits parent then child. No second stored count. Reject inconsistent type annotations/element or contextual extents before using imported IR for code generation. Explicit `[e; N]` retains its original node, bytes and hashes. Explicit and contextual spelling have the same schema for the same `[T; N]`, but are distinct program/body identities; `source` must not turn `_` into a literal. Until the rename to Zorn (A95), old-source builds, stored v0.3 artifacts and checkpoints remained readable with their old identities. New expressions need a v0.4-aware compiler; no downgrade claim. ABI 1, wire 2 and the checkpoint layout are unchanged.

**Admission (§2.3) and release gate.** (1–2) Fixed layout, no GC, allocation mechanism, escaping reference or update point. (3) Concrete reflected array and type hash; canonical source and typed IR as above. (4) Extent adds no effect; existing index/element effects are checked, ordered and evaluated once. (5–6) Existing structured diagnostics and traps, including for discarded lookup results. (7) No new nondeterminism, durable values or grants. Retain the frozen v0.3 oracle independently of the v0.4 spelling. Prove a one-literal capacity change with a wrapped nonempty FIFO, old/new layout hashes, full/drain/refill, rollback, checkpoint/restart and a source-only managed transition under two real UIDs. Keep §10.2 as research, not a promise of v0.5. [Completed queue](HISTORY.md#v04-implementation-queue); [release evidence](tests/verification/README.md#v040-release--qualified).

### 10.4 v0.5: Exact-base managed handoff

**Scope.** `zorn prepare <source-reply.json> <before> <edited> [--migrate FILE] [--nonce HEX]` is an offline authoring command, not a managed method. Keep the unedited revision of the workspace that the edit actually started from; `<before>` and `<edited>` are complete `.zorn` programs or `.zornproj` projects (§10.1). The [existing manual procedure](examples/work-queue/README.md#managed-editing-operator-and-agent) remains valid. No auto-rebase or merge.

1. In the legacy inline form, read one explicit regular file (at most 16 MiB including whitespace). Accept exactly a successful CLI `managed source --json` envelope: `command:"managed"`, `ok:true`, `diagnostics:[]`, `result:{text,ir_hash,commit_id}`. Validate keys, types, UTF-8, the full lowercase hash, exact `u64` commit and 1 MiB UTF-8 source bound; no duplicate or extra fields or trailing JSON. Missing/unreadable/nonregular file: `E_IO`, exit 3. Bad envelope, encoding or bound: `E_USAGE`, exit 2.
2. Check `<before>` normally. Its **canonical IR hash**, not a digest of its text, must equal the recorded hash; otherwise `E_PATCH_STALE_BASE`, exit 1 (`expected`: saved hash, `actual`: pristine hash). At equal hash its canonical source must equal the saved text byte for byte; otherwise `E_USAGE`, exit 2. Compare before deriving or reading the edit. The commit is copied, never inferred from the hash: equal source at two commits is possible. This is a consistency check, not authentication or proof of the edited file's history.
3. Derive and verify the edit using the ordinary `diff` path, including migration, member diagnostics, no-op/repair and merge-order rules. Without `--nonce`, emit **only** `{base_commit,base_ir_hash,source}` for `managed verify`; with one explicit 32-lowercase-hex nonce, emit the same fields plus `nonce` for `managed submit`. `source` is the canonical ordinary patch, not the edited program. Patch text is limited to 1 MiB; oversized text or a malformed/repeated option is `E_USAGE`, exit 2. Text stdout is the params JSON; `--json` wraps the same object once as §8.3 `result`. Failures produce no params. Identical inputs produce identical output; the command never generates a nonce.
4. No socket, target discovery, native compilation, file writes, grants, receipts or operator actions. Only the existing service decides current pair, encoded-frame limits, caps, probation and commit. Retain the submitted params: a lost reply uses the **same nonce**, not another call with a new one. Local preparation can succeed for an old commit; managed verification/submission must still refuse it.

`verify` is not a reservation. To submit what was verified, retain the exact decoded base pair and patch bytes and add only the nonce. Re-deriving a patch from editable files, or comparing only candidate hashes, does not identify a reviewed migration. After a lost reply, `proposal` on a known ID is read-only. Resending retained params to the same store is idempotent for a recorded proposal but may dispatch a previously unseen one for the first time.

**Streaming handoff (A87).** Use `zorn prepare <source-reply.json> <before> <edited> --base-source FILE --patch-out FILE [--migrate FILE] [--nonce HEX]` for wire 3. Both file options are required together. Read the bounded metadata file (at most 16 MiB including whitespace). Accept exactly the successful wire 3 `managed source --out FILE --json` envelope specified in §8.5.1. Validate the keys and exact types including the artifact descriptor. `--base-source` points to the companion canonical source. Read it once into a private byte snapshot within local resource budgets and verify the whole-object length, digest and strict UTF-8 before deriving anything. Missing or nonregular files are `E_IO`, exit 3. Bad metadata or flag combinations are `E_USAGE`, exit 2. A mismatching companion file uses `E_TRANSFER_INVALID` (exit 2) with the same reasons as the wire. Reject mismatches before reading the edit.

Check the pristine IR hash and compare the checked canonical source against the saved bytes, as in step 2. Derive and check the same ordinary patch as step 3. Write only the patch bytes to `--patch-out` using private temporary staging and atomic publication. Refuse an output alias of any input (including project members, manifests, the companion file and migration) with `E_IO`. Emit exactly `{format:"zorn.managed-patch/v3",base_commit,base_ir_hash,patch}` where `patch` is the output artifact descriptor. Include `nonce` only when explicitly supplied. Text mode prints this metadata object. JSON mode emits it once as the successful `prepare` envelope's `result`. Complete and validate the output before publishing it. On failure before publication remove staging and emit no successful params. Local storage, memory and elapsed-time budget exhaustion returns `E_TRANSFER_LIMIT`, exit 4. File names never appear in successful metadata. The CLI file operations in §8.5.1 use the saved metadata and patch file as the submission inputs.

The streaming form has no inline source or patch ceiling. Its local budgets cover scratch, snapshots, project input, compiler working sets and generated patch output. For `.zornproj` operands in this form, these budgets are §10.1 resource limits and operator quotas; there is no fixed raw member byte cap (A94). Manifest and membership rules still apply. The saved commit travels unchanged even when a newer commit has the same IR hash. Retain the successful descriptor, patch bytes and nonce for receipt lookup. Preparation is offline and grants no live authority.

**Admission (§2.3).** No runtime allocation, borrow, ABI, IR, checkpoint or new effect. Existing structured diagnostics and defined failures cover the local operation. Deterministic output depends only on explicit inputs; neither a workspace path nor a native artifact enters the params. Release gate: compare to the independent ordinary-patch oracle, then prove stale-workspace refusal, same-hash/different-commit refusal, approval and durable receipt recovery under two real UIDs. Keep v0.4's controls. [Completed queue](HISTORY.md#v05-implementation-queue); [release evidence](tests/verification/README.md#v050-release--qualified).

### 10.5 v0.6: Disk-backed cold restart

**Why now.** The [managed qualification](tests/verification/README.md#limits-of-this-qualification) kills processes but keeps the kernel and its tmpfs alive. Operators are told to use a quota-bounded durable store. Before extending the language or adding another cell, demonstrate that this store can be reopened when the OS itself is gone.

**Acceptance.** Use production binaries and two distinct unprivileged UIDs on the supported x86-64 Linux/glibc userland. Put the entire managed store on a separate, bounded ext4 virtual disk with flushes enabled. Record one orderly shutdown and one externally stopped guest (no final guest sync or shutdown hook), then boot anew on the **same** disk. Record the boot IDs, filesystem UUID, mount/cache settings and the selected host/profile. A tmpfs, live guest snapshot or daemon restart is not this experiment.

The controller retains the acknowledged checkpoint, exact proposal params and observed receipts outside the guest. Reopen without `--initial`, with a fresh agent channel. Compare `source`, `inspect`, typed state, grants, proposal status and the host journal's parent/commit with an independent oracle. Acknowledged commits and decisions survive; an acknowledged pending proposal grants nothing. A same-IR repair whose reply was lost but whose commit was published appears **once**, even after another reopen. Look up before resubmitting. For an unconfirmed write, only the surviving valid journal prefix decides (§§7.8, 8.5.1); neither silence nor `HEAD` proves an outcome. State is recovered from the applicable checkpoint/lineage, not from uncheckpointed ticks.

**Admission (§2.3).** This qualifies existing semantics: no new allocations, borrows, update point, IR, ABI, wire method, privilege, trap or disk format. Keep the existing structured failures and deterministic recovery. QEMU is test equipment, not a runtime dependency. A pass establishes recovery only for the recorded guest/filesystem/virtual-disk combination, **not** physical power-loss durability, a new libc, a freestanding kernel or general production readiness. An unavailable or failed gate is no-go. [Completed queue](HISTORY.md#v06-implementation-queue); [release evidence](tests/verification/README.md#v060-release--qualified).

### 10.6 Linux language 1.0 acceptance

The table defines release tests for general-purpose Linux development. Other user-space tools, desktop applications and long-running services can expose gaps: record the concrete program, the operation its author needs and how to verify it. Choose language work by the applications it enables. The [implementation queue](HISTORY.md#linux-language-10-implementation-queue) breaks them into dependent tasks. v0.1–v0.6 describe the delivered baseline. New surface forms, platform imports and value layouts below are planned work. Specify their exact semantics, canonical representation, migration, effect grants, failures and conformance cases alongside their implementation under §2.3. Amend §11 explicitly for changes to a prior contract.

| Workload | What must work on the supported x86-64 Linux/glibc profile |
|---|---|
| First program | Install into a user-owned prefix. In a fresh directory, a file containing only `println("Hello, world!");` runs with `zorn run hello.zorn`, prints exactly one line and exits successfully. The author supplies no state type, tick function, project file, daemon setup or managed credentials. A local launch grants the program's declared console output through a documented default. Canonical lowering records the effect. Existing explicit cells retain their lifecycle. In JSON mode stdout carries exactly one CLI envelope (§8.3). |
| Everyday tools | Build a command-line word counter using arguments, stdin, files, directories, stdout, stderr and process exit status. Accept real UTF-8 and binary input, return recoverable I/O errors as values, and run child processes. Store, inspect and migrate text, byte buffers, sequences, maps and variants. Build and reuse local libraries across projects and distribute an application outside its checkout. |
| Interactive programming | From one terminal session, inspect state, evaluate an expression, change a function, migrate stored data, diagnose a failed edit and continue. Inspect a failed job, correct its input and resume processing while preserving completed work. Use verified metaprogramming where it removes repeated declarations in a real project. Type errors in generated code point back to the author’s source. |
| Live server | Write request parsing, handlers and application state in Zorn. Serve simultaneous loopback TCP clients, including partial I/O and a slow peer. Change the handler, then the state schema, under traffic. Keep PID, listener, an established connection and request count. A rejected edit leaves the prior service answering. |
| Live game | Open a real Linux window. Use input, timing, graphics and sound providers, with update, collision, scoring and drawing logic in Zorn. Play, change a rule and migrate state in the running process. Preserve the window, player and score. Test frame behavior on recorded input and show an interactive playthrough. |
| Speed and distribution | Publish reproducible workloads and numeric budgets before tuning. Measure steady execution, tail frame and request times, memory, startup and edit-to-visible-effect separately. Run the same inputs on the recorded machine before and after a change, check equivalent output and report the measurements against the budgets. Release evidence includes budget results, clean installation, runnable examples and measured limitations. |

The core runtime retains its zero-dependency C17 contract. Linux adapters may use system libraries in separately built providers. All external effects pass through declared imports. Native resources stay in the host behind typed handles. Define handle lifetime for close, swap, failed migration, rollback and restart. File writes, sent bytes and displayed frames have observable effects that a memory rollback cannot retract. Keep blocking waits outside cell activations so an idle server or game can accept an edit.

The first ready task delivers the one-line program. Each later ticket must name a runnable example or comparison, the files it owns and a verification command. A new platform, approval service or VM recovery experiment cannot displace these outcomes. A 1.0 release requires the final qualification ticket, with working applications, verified live edits and measurements within the published budgets.

#### 10.6.1 First program: the main block (A61)

**Surface.** Top-level statements form the program's *main block* (`main_block` in §4.5): `println("Hello, world!");` alone is a complete program. A program has at most one main block; its statements are contiguous, and a declaration or project member boundary followed by more top-level statements is `E_MAIN_SPLIT` at the first statement of the second run. A program with a main block declares no `cell` (`E_CELL_COUNT`, `expected: 0`); a program with neither remains `E_CELL_COUNT`. A patch file contains no top-level statement (`E_FILE_KIND`). Struct, enum, function and extern declarations may precede or follow the main block. The block is checked as the body of a function without parameters that returns `void`: the existing statement, binding, ownership, evaluation-order, trap and frame rules apply, `return;` ends it, and its bindings are not visible inside functions.

**`println(s)`.** A reserved built-in with one by-value argument of type `str`, written without a marker; in 1.0 a `str` value is a string literal. It returns `void` and writes the UTF-8 bytes of `s`, then one LF, to the program's standard output. It is an effect with capability `stdout`: a function that calls it declares `caps [stdout]` (`E_CAP_MISSING` with the usual fix otherwise); invariants, migrations and `eval` units reject it with their impurity codes; an `exec` unit needs `stdout` in the cell's ceiling. `println` lowers to the platform import `zorn_stdout_line(in str) caps [stdout] -> void` (§8.5). The manifest lists that import whenever a program calls `println`; an explicit `extern` of the same import is still accepted.

The distinct `println(in t)` accepts a stored `String` under the same capability (§10.6.18).

**Effects and canonical lowering.** The main block has no `caps` clause. Its requested capabilities are exactly the union of the capabilities of the effectful calls written directly in it: `println` contributes `stdout`, a user function its declared `caps`, an import its capability. A callee's own effects are already bounded by its declaration. In `ir/v1` the main block is one item, `{"main": <block>}`, at its source position (an additive item tag); expression preorder follows item order and the canonical source is the block as formatted, without an implicit declaration. The compiler lowers a program with a main block to a **run-once program**: an implicit cell named `main` whose manifest `caps` are the inferred set, whose state is the program's exit status, a `u8` (0 unless `exit(code)` ends the block, no invariants; A66 replaced the placeholder `bool`), whose `init` hook runs the main block, and which has no `step` or `destroy` (descriptor `step == NULL`, ABI 1). The `ir_hash` covers the main block and therefore determines the inferred capabilities.

**Grant.** The standalone default grant is the requested ceiling (§8.5), so a local launch grants `stdout` exactly to a program that prints. Nothing writes to standard output without that capability; `--grant ''` refuses the program at gate 2 with `E_CAP_NOT_GRANTED` before any statement runs.

**Running once.** The host accepts `step == NULL` only for the initial program; a patch candidate without `step` remains `E_LOAD_FAILED`, and a host older than this amendment refuses such a bundle the same way. The host runs `init` under its guard, delivers the staged output, shuts down in order without a tick and exits with the status the main block chose (§10.6.5). Its ready line, printed after `init`, adds `"run_once": true`. A trap or deadline in the main block is `E_INIT_FAILED` with `details.fault` (host exit 1, `zorn run` exit 4); output staged before the trap is still delivered. `--store`, `--restore` and `--paused` are `E_USAGE` for a run-once program. `zorn run` refuses `--detach` (`E_USAGE`) and waits without the 60-second ready timeout for a run-once program, whether launched from source, a package, a bundle or a shared object. Cells keep their lifecycle, including `println` from a hook or entry.

**Routing.** `zorn_stdout_line` stages one record in the activation's buffer under the rules of §8.5 *Log delivery*: the same 64 KiB budget, atomic records, delivery after every guarded activation in issue order together with log records, and the gap-free prefix rule. The one drop notice counts both kinds and goes to the log sink. The host writes each output record as its bytes followed by LF to its **output descriptor**: standard output, or the descriptor named by `zorn-host --stdout-fd N`; a write failure, including a closed pipe, is ignored. `zorn run` always passes a descriptor: in text mode its own standard output, in JSON mode its standard error, and with `--detach` the launch log. JSON mode therefore leaves exactly one envelope on stdout (§8.3). In text mode a successful run-once program adds nothing else to stdout; the CLI's own messages go to stderr. Binary-safe streams, stdin, partial writes and per-stream errors are specified by the streams task, not here.

**Installation.** `make install PREFIX=DIR` (default `~/.local`; `DESTDIR` stages a package) builds the release CLI and installs it with the production host, the host's stack-qualification record and evidence (§6, A28) and the platform manifest: `bin/zorn`, `bin/zorn-host`, `bin/zorn-host.profile`, `share/zorn/zorn-host.evidence.json`, `share/zorn/platform/base.zornplatform.json`, the agent skill for that CLI, `share/zorn/skill/zorn/SKILL.md` (from `skill/zorn/SKILL.md`), and the standard library sources, `share/zorn/stdlib/<library>/…` (from `stdlib/`, file by file), which `zorn doc` describes and its examples copy into a project. The CLI finds the host next to itself and the host reads its record as `<exe>.profile`, so an installed toolchain uses no build-tree path and needs no environment variable. Installation refuses a host without its record or one whose `--print-platform` differs from the installed manifest. `share/zorn/install-manifest` lists each installed file with its SHA-256 and each directory the install created; `make uninstall PREFIX=DIR` removes only listed files that still have that content, then those directories if empty, and reports any changed file it keeps. Registering the skill with an agent is opt-in: `SKILLS_DIR=DIR` (absolute, not with `DESTDIR`) adds the one symbolic link `DIR/zorn` to the installed skill directory, refuses before any write when `DIR/zorn` exists and is not that link, and records the link and any directories it created in the manifest; uninstall removes the link only while it still points at this prefix. Files are written by temporary file and `rename`, so a running host keeps its executable. `tests/e2e/linux-language/install.sh` is the acceptance test.

**Admission (§2.3).** (1–2) No allocation mechanism, borrow or update point: the block runs inside the initial activation. (3) One canonical IR item; the exit-status state has a reflected scalar layout. (4) Output is the explicit `stdout` capability resolved through the import table. (5–6) Registered diagnostics and existing traps. (7) No new nondeterminism; output, like a log line or a sent byte, cannot be retracted by a memory rollback.

#### 10.6.2 Byte buffers (A62)

**Type.** `Bytes` is a reserved type name: an owned, growable sequence of `u8` values. Its canonical spelling is `Bytes`; its `ir/v1` type node is `{"type_kind": "bytes"}` (an additive tag). Its layout kind is `bytes`: 16 bytes, alignment 8, not `Copy`, with the `type_hash` of `{"zorn": "type/v1", "kind": "bytes"}`, identical in every program. A buffer can be a struct field, an array element, a local, a parameter (`in`, `inout`, `move`) or a return value. The ownership rules of §5.2 apply: a move transfers the buffer, assignment destroys the previous buffer first, and a live binding is destroyed at scope exit. A buffer cannot be an arena element (`E_ARENA_ELEM_NOT_COPY`) or an option payload (`E_OPTION_ELEM_NOT_COPY`), and buffers are not comparable. An `eval` cannot return one (`E_EVAL_RESULT_NOT_COPY`), and `call` cannot pass one as an argument (`E_CALL_ARG_UNSUPPORTED`).

**Operations.** The built-ins `bytes_new`, `bytes_push`, `bytes_len`, `bytes_get`, `bytes_set` and `bytes_clear` (§4.7) are pure. An index is a `usize`, a value a `u8`; literals take these types from context. Zero is an ordinary byte: a buffer has no terminator and no text encoding. `bytes_push` appends one byte. The capacity grows from 0 to 16 and then doubles, saturating at 2³² − 1. A buffer holds at most 4,294,967,295 bytes (its length is a `u32`). A push at that limit, a growth that the quota of the allocation domain (§7.7) does not admit, or a failed allocation raises `TRAP_OOM` at the call, and the failed push leaves the buffer and its contents unchanged. `bytes_clear` sets the length to 0 and keeps the capacity.

**Representation.** `zorn_bytes_t` (§7.1) points to one block of the state's allocation domain. Growth reallocates that block through `api->bytes_grow`; generated code otherwise reaches the buffer only through the inline helpers of `zorn_rt.h`, which bounds-check every index and make no host call on the hot path. The reflective walker visits byte buffers to clone a state (snapshot, `exec` scratch), to reclaim after a trap (§7.7) and to validate one (`len <= cap`, `data == NULL` iff `cap == 0`).

**Inspection and checkpoints.** `state` encodes a buffer as `{"len", "hex"}` (§8.7); ZRSTATE1 stores its length and exact bytes (§7.8). Capacity is not part of the value: two buffers with the same bytes have identical encodings.

**Migration.** Every buffer has the same type hash, so a derived conversion is the identity: the new state receives a copy of the old buffer with capacity `len` (rule 2 of §4.9, including `..old` and `migrate(in old.f)`). A user migration reads the old buffer through `in old.f` with `bytes_len` and `bytes_get` and builds a new one; the old state stays read-only. A trap, including `TRAP_OOM` while copying, rejects the patch, and the old generation continues with the complete old contents.

**Native ABI.** The host services `bytes_grow`, `bytes_destroy` and `bytes_clone` are appended to `zorn_host_api_t`; `ZORN_RT_ABI_VERSION` stays 1 and `api_size` covers them on a host that provides them. Like every native service they are bounded by the host profile (§6, A28).

**Admission (§2.3).** (1) Region allocation in the state's domain and no collector; clone and destroy are one copy and one free. (2) A buffer is reached only through second-class `in` and `inout` borrows; update points are unchanged. (3) A canonical type node and the fixed manifest layout `bytes`. (4) Pure operations without capabilities. (5) Existing registered diagnostics. (6) Every operation yields a value, `TRAP_INDEX_OOB` or `TRAP_OOM`. (7) No address enters an encoding; checkpoints carry exactly the bytes.

#### 10.6.3 Data-carrying enum variants (A63)

**Program.** A parser returns a number or the position of its first error; a job queue stores a job that is waiting, running or failed with a code. A *payload enum* states this directly and the checker lists every `match` an added variant affects:

```text
enum ParseResult {
    Ok(i64),
    Err(usize),
}

fn describe(r: ParseResult) -> i64 {
    match r {
        ParseResult::Ok(n) => { return n; }
        ParseResult::Err(at) => { return 0 - cast<i64>(at); }
    }
}
```

**Declaration.** `variant := IDENT ("(" type ")")?` (§4.5). A variant without parentheses is a *unit variant*. A payload is exactly one storable type: a primitive, struct, enum, array, `Option`, `Handle`, `Arena`, `Bytes`, `Seq` or `String` (`E_STR_NOT_STORABLE` for `str`). Several fields are carried by a struct payload. Containing the enum itself by value through a payload is `E_LAYOUT_CYCLE`; use a handle. Variant names are unique (`E_DUPLICATE_DEF`). An enum with at least one payload variant is a payload enum; an enum of unit variants only keeps the representation, hash and rules of §4.1 unchanged. A payload enum is `Copy` iff every payload type is `Copy`, otherwise `Owned`.

**Construction.** `Name::V(e)` constructs a payload variant; `Name::U` a unit variant. `e` is checked against the declared payload type like a by-value argument: literals take that type, and an `Owned` place is written `move p` (`E_MOVE_REQUIRED` otherwise). Writing a payload for a unit variant, or omitting the payload of a payload variant, is `E_VARIANT_PAYLOAD` with `details: {"enum", "variant", "payload": <declared payload type or null>}`; a payload of another type is `E_TYPE_MISMATCH`. Inside a `migrate` body, `Name#hash::V(e)` names an old variant as in §4.9.

**Matching.** A payload variant is matched by `Name::V(x)`, which binds `x` to the payload for the arm, or by `Name::V(_)`, which binds nothing. A unit-variant pattern with parentheses, or a payload-variant pattern without them, is `E_VARIANT_PAYLOAD`. Exhaustiveness and duplicate arms are decided per variant name exactly as for C-like enums (`E_MATCH_NOT_EXHAUSTIVE` lists the missing variants, `E_MATCH_DUPLICATE_ARM`). `x` is an immutable binding of the payload type under the usual scope and shadowing rules (`E_SHADOW`).
- A `Copy` payload is copied into `x`, whatever the scrutinee is.
- An `Owned` payload can only be bound by a *consuming match*, whose scrutinee is `move p` of a whole local binding or `move` parameter. The match owns the scrutinee value: `x` owns the payload, is destroyed at the end of its arm unless moved, and an unbound payload (`V(_)` or a `_` arm) is destroyed when its arm begins. `move p` counts as a move of `p` for `E_USE_AFTER_MOVE`, `E_CONDITIONAL_MOVE` and `E_MOVE_IN_LOOP`.
- Binding an `Owned` payload in a match whose scrutinee is not `move p` — a place, a borrow, `old` or `state` — is `E_PARTIAL_MOVE` at the binder; `V(_)` and `_` remain allowed there.

**Operators and conversions.** `==` and `!=` apply to C-like enums only; on a payload enum they are `E_TYPE_MISMATCH`, like structs. `cast` between a payload enum and `u32` is `E_CAST_INVALID`. A payload enum may be an `Option` payload or arena element when it is `Copy`; otherwise `E_OPTION_ELEM_NOT_COPY` / `E_ARENA_ELEM_NOT_COPY` apply. Assigning to an `Owned` payload-enum place destroys its previous value first; destroying a payload enum destroys the payload of its active variant.

**Layout and hash.** Discriminants are `0, 1, …` in declaration order. The tag is a `u32` at offset 0. With `A` the largest alignment and `S` the largest size among the payload types: `payload_offset = round_up(4, A)`, `align = max(4, A)`, `size = round_up(payload_offset + S, align)`. Every payload starts at `payload_offset`; a unit variant has no payload bytes. Generated C declares

```c
typedef struct zorn_t_ParseResult { uint32_t tag; union { int64_t v0; uint64_t v1; } payload; } zorn_t_ParseResult;
```

with one union member `v<discriminant>` per payload variant, and asserts `sizeof`, `_Alignof` and `offsetof(…, payload)` against the manifest. The type hash preimage is `{"zorn": "type/v1", "kind": "payload_enum", "name", "copy", "size", "align", "payload_offset", "variants": [{"name", "payload": <payload type_hash or null>}, …]}`. The manifest entry has `kind: "payload_enum"`, `variants` (all names in order), `payload_offset`, and one `fields` entry per payload variant: the variant name, payload type, its `type_hash`, `offset == payload_offset` and size.

**Reflection (ABI 1, additive kind).** The type descriptor kind is `ZORN_K_PAYLOAD_ENUM` (20, after `ZORN_K_BYTES`); the layout of `zorn_type_desc_t` is unchanged. `count` is the number of variants, `variants` their names, `payload_offset` the common payload offset, and `fields` has `count` entries indexed by discriminant: `name` is the variant name, `type` the payload type index or `UINT32_MAX` for a unit variant, `offset == payload_offset`. The host refuses a bundle or unit whose type table contains an unknown kind or an inconsistent payload-enum entry (`E_LOAD_FAILED`); a host older than this amendment refuses such a bundle the same way. The reflective walker reads the `u32` tag and visits only the active variant's payload when it validates (a tag `>= count` is invalid), clones, collects arenas, writes JSON and encodes or decodes a checkpoint. Inactive payload bytes are never read or written.

**JSON and checkpoints.** §8.7: a unit variant is its name string; a payload variant is `{"<Variant>": v}`. At remaining depth zero a payload variant is written `null` and the reply is truncated. A `state --path` field segment that names the active variant of a payload enum descends into its payload; any other variant name is `E_PATH_INVALID` with reason `inactive variant`. Typed `call` arguments use the same encoding: a payload variant is an object with exactly one member naming a payload variant, otherwise `E_CALL_ARG`. `ZRSTATE1` (§7.8) writes the `u32` discriminant followed by the active payload's encoding; decoding rejects a discriminant `>= count` as `E_CHECKPOINT_INVALID`.

**Migration.** Rule 4 of §4.9 maps variants by name and converts the active payload with `M(P, Q)`; for example a struct payload that gains a field needs a `migrate` block for that struct, and the enum conversion is then derived. Adding or reordering variants, or turning a C-like enum into a payload enum while keeping its unit variants, is derived. Removing a variant, giving a unit variant a payload or dropping a payload requires a `migrate` block for the enum, otherwise `E_MIGRATE_UNDERIVABLE` (`E_PATCH_MISSING_MIGRATE` for the root state) with `details.variants` listing the variants that cannot be mapped. A `migrate` body can match on `old` and copy `Copy` payloads; an `Owned` payload of `old` cannot be bound there (`E_PARTIAL_MOVE`), so its conversion must be derived.

**Canonical IR (additive).** Existing programs keep their bytes and hashes. In `ir/v1` a unit variant declaration stays the string node; a payload variant's node kind is `{"name": V, "payload": <type>}`. A payload construction is the expression `{"expr": "variant_payload", "value": [<named type>, V, <payload expr>]}`, whose slot precedes its payload's in preorder; a payload pattern is `{"pattern": "variant_payload", "value": [<named type>, V, <binder or null for _>]}`. The canonical source writes `Ok(i64)`, `ParseResult::Ok(n)` and `ParseResult::Ok(_)` without inner spaces.

**Admission (§2.3).** (1) The value is stored inline; an `Owned` payload follows single ownership, so destruction, cloning and migration remain deterministic without a collector. (2) Binders copy or own their payload; no borrow into a payload exists. (3) One canonical declaration, expression and pattern form; an explicit tag/union layout in the Live Schema IDL and a hash over variant names and payload hashes. (4) No effect. (5) One new registered code; missing arms are listed per variant. (6) A corrupted tag is `TRAP_INVALID_STATE` in generated code and an invalid state or checkpoint in the host. (7) Checkpoints encode the discriminant and the active payload only.

#### 10.6.4 Binary standard streams (A65)

**Program.** A run-once filter reads arbitrary input into a reusable `Bytes`, writes the received range to stdout without text conversion, and can write diagnostics to stderr. An import takes `(buffer, start, count)`, with `start` and `count` of type `usize`. The read takes `inout Bytes`; writes take `in Bytes`. A valid window satisfies `start <= bytes_len(in buffer)` and `count <= bytes_len(in buffer) - start`. Invalid windows return `-EINVAL` (Linux `errno` 22), with no I/O. Empty windows return zero without accessing the descriptor or buffer.

**Transfer and errors.** A nonempty window requests exactly one Linux `read` or `write`. The `i64` result is the actual byte count (which may be short), zero at EOF on a read, or the negated Linux `errno` on failure, including `-EINTR`, `-EAGAIN` and `-EPIPE`. A closed pipe does not signal the program or trap. Read overwrites only the returned prefix of the window, without changing the buffer length or touching other bytes. Write never changes the buffer. A caller that wants to complete a short write advances `start` and reduces `count` by the returned length. No retries, allocation, terminator or decoding are implicit.

After `-EAGAIN`, a run-once program can call `zorn_stdout_wait_writable(timeout_ms: u32) -> i64` or `zorn_stderr_wait_writable(timeout_ms: u32) -> i64` with the corresponding stream capability. Each call polls that stream for up to the supplied number of milliseconds. It returns `1` when a write can be attempted, including on hangup or a descriptor error that the write can report, `0` on timeout, or a negative Linux errno on poll failure. An invalid descriptor returns `-EBADF`, and a timeout above `INT_MAX` returns `-EINVAL`. Readiness can change before the next write, so callers still handle `-EAGAIN` on retry.

**Effect and execution mode.** Each import uses its stream's capability (`stdin`, `stdout` or `stderr`), with the usual inference for the main block, explicit grants and `E_CAP_NOT_GRANTED` (§§8.5, 10.6.1). A platform import may declare `"run_once": true` in its catalog (omitted means false). A matching declaration outside a program with a main block is `E_EXTERN_RUN_ONCE` at the import name. Gate 2 returns `E_IMPORT_UNAVAILABLE` for these imports outside fresh run-once initialization or with a nonzero `--step-deadline-ms`. Calls may wait on the inherited Linux descriptor (or return `-EAGAIN` for a nonblocking descriptor); interactive live cells cannot wait this way, holding an update point. `println` is unchanged and remains staged; binary writes happen immediately, before any staged records from the same activation are delivered.

**Routing.** A foreground launch inherits stdin. In text mode its binary stdout and stderr go to the corresponding CLI descriptors, independent of the host's ready and diagnostic readers. In JSON mode both output streams go to the CLI's stderr; stdout is reserved for exactly one CLI envelope. Detached launches still use `/dev/null` for stdin and the launch log for output. When starting the host directly, its program stderr defaults to descriptor 2; `--stderr-fd N` routes it to the given open descriptor without changing host diagnostics. `--stdout-fd N` applies to the stdout imports.

**Admission (§2.3).** These imports borrow existing buffers only until a synchronous transfer returns. No new layout, pointer value, update point, schema, checkpoint format or IR node is introduced. Existing canonical import signatures carry the modes and capabilities. Every operation returns a count or an error value; all nondeterminism enters through the host import table, and bytes already sent cannot be retracted.

#### 10.6.5 Program arguments and exit status (A66)

**Program.** A command-line tool reads the words it was started with and tells its caller whether it succeeded:

```text
if arg_count() != 1 {
    println("usage: tool FILE");
    exit(2);
}
let path = arg(0);
```

`zorn run tool.zorn -- "two words" ""` gives the program two arguments, `two words` and the empty argument.

**Arguments.** `arg_count()` and `arg(i)` are reserved built-ins with capability `args`. Index 0 is the first argument after the program; the program path is not an argument. `arg(i)` takes a `usize` and returns a new, owned `Bytes` buffer (§10.6.2) with the argument's exact bytes: no terminator, no decoding, any byte except NUL, empty for an empty argument. `i >= arg_count()` raises `TRAP_INDEX_OOB` at the call; a growth that the domain quota does not admit raises `TRAP_OOM` like `bytes_push`. A function that calls either declares `caps [args]` (`E_CAP_MISSING` otherwise); invariants, migrations and `eval` units reject them with their impurity codes; an `exec` unit needs `args` in the cell's ceiling. The main block requests `args` when it calls either directly (§10.6.1).

**Lowering and grant.** The built-ins lower to three platform imports with capability `args` (§8.5): `zorn_arg_count() -> usize`, `zorn_arg_len(usize) -> usize` and `zorn_arg_byte(usize, usize) -> u8`. The last two return 0 out of range and never fail; `arg(i)` checks `i` against `zorn_arg_count` first and then appends the bytes through the checked byte-buffer helpers. The manifest lists the imports a program's calls need; an explicit `extern` of one is accepted like any scalar import. The standalone default grant is the requested ceiling, so a local launch grants `args` to a program that reads its arguments; `--grant ''` or a grant without `args` refuses the program at gate 2 with `E_CAP_NOT_GRANTED` before any statement runs. The imports are not `run_once` (§10.6.4): an explicit cell may read the arguments of its launch, for example a port in `init`. Each launch supplies its own arguments. A cell restored from a store reads those of the restarting launch; state that the program derived from earlier arguments is kept as state. A launch by the managed supervisor passes no arguments, so `arg_count()` is 0.

**Passing arguments.** `zorn run TARGET [host flags] [-- ARG...]`: every positional after the target is a program argument, in order. After `--`, an argument may start with `-` or be empty, and its bytes are passed exactly even when they are not UTF-8; before `--`, a non-UTF-8 argument remains `E_USAGE`. The CLI passes each argument as one `zorn-host --arg VALUE` pair, before `--stdout-fd` and the final `--socket-dir` pair, so a value never becomes a host flag. The host keeps them in order for the providers.

**Exit status.** `exit(code)` is a reserved built-in with one by-value `u8` argument (a literal outside 0–255 is `E_LITERAL_RANGE`). It may be called only in the main block, as a statement; anywhere else, including a function, hook, invariant, migration or unit, is `E_EXIT_OUTSIDE_MAIN` at the callee name. A function returns a status or a variant to the main block instead. `exit(code);` ends the main block like `return;`: live owned bindings are destroyed, and code after it is unreachable. `return;` and the end of the block give status 0. The run-once program stores the status as its `u8` state (§10.6.1); after `init` the host delivers the staged output, shuts down in order and exits with that status. A bundle built before A66 has the `bool` placeholder state and exits 0.

**Reporting.** After the ready line a run-once host exits only with the program's status, so `zorn run` returns it as its own exit status in text and JSON mode; the JSON envelope is `ok: true` with `result.exit_status`. A compile failure (`ok: false`, exit 1), a refused grant (exit 4) and a trap or deadline in the main block (`E_INIT_FAILED`, exit 4) are `ok: false`, so JSON mode tells a program that chose status 1 or 4 from a failure of the toolchain. In text mode a status equal to a CLI code is indistinguishable by the number alone, and the diagnostics on stderr tell them apart. A signal that ends the host after its ready line remains `E_HOST_EXIT`. Explicit cells keep their exit reporting.

**Admission (§2.3).** (1–2) `arg` builds an ordinary owned buffer in the activation's domain; `exit` is an early return with a drop plan; no borrow escapes and no update point is added. (3) No new IR node: the built-ins are calls, the canonical state type is `u8` and the imports are listed in the manifest. (4) Arguments are read only through the `args` imports of the host table under an explicit grant; the exit status is the run-once program's result, like its output. (5) One registered diagnostic, `E_EXIT_OUTSIDE_MAIN`. (6) Every call yields a value or `TRAP_INDEX_OOB` / `TRAP_OOM`. (7) Arguments are the launch's input and enter only through capability calls.

### Constraints retained for future multi-cell and desktop designs

- **Nothing may assume one cell per process.** Context passing instead of globals, per-instance allocation domains, and per-instance guards exist for this reason.
- **A cell's mailbox will be part of its root state.** In-flight messages are then covered by snapshot, migration, rollback, and checkpoint without a new mechanism (*No State Spill*). Delivery happens at update points.
- **A cell has an interface hash** (its entries and message types). A patch that changes it is only committable together with patches for every peer that depends on it: a *patch set* is an atomic transaction over several parked cells. v0.1's single-cell swap is the one-element case.
- **External resources will be host-owned and referenced by handles**, never by pointers in state. After a restart every resource handle is stale and code must reacquire — the same discipline as arena handles.
- **No code address may ever become data.** When function values arrive, they are content-addressed function ids resolved per generation.

---

#### 10.6.6 Named libraries and modules (A67)

**Program.** A word counter and a log filter share text helpers. Each lives in its own project; the helpers live in a third project that both list. Two libraries, and the program itself, may each declare a private `helper` without a clash:

```text
// textlib/textlib.zornproj: {"format":"zorn.project/v2","name":"text","sources":["text.zorn"]}
pub fn count(spaces: u64) -> u64 { return helper(spaces); }
fn helper(spaces: u64) -> u64 { return spaces + 1; }

// wc/wc.zornproj: {"format":"zorn.project/v2","sources":["wc.zorn"],"libraries":["../textlib/textlib.zornproj"]}
import text;
fn helper() -> u64 { return 4; }
if text::count(helper()) > 3 { println("several words"); }
```

**Manifests.** Format `zorn.project/v2` accepts the v1 keys and two optional keys. Format `zorn.project/v1` rejects both (`reason: "schema"`).
- `name`: an identifier `[A-Za-z_][A-Za-z0-9_]*`. A project with a name is a *library*. A library is not a complete program: selecting its manifest as program input is `E_USAGE` with `reason: "library"`.
- `libraries`: an array of distinct relative paths to library manifests, each `(".." | segment) ("/" (".." | segment))* "/"? segment ".zornproj"` with `segment = [A-Za-z0-9_-]+`; no absolute path, `.`, empty segment or backslash (`reason: "path"` or `"duplicate"`). Unlike a member, a library path may leave the project through `..`; it is resolved relative to the listing manifest's directory with the member rules of §10.1 (no link at any component, a regular leaf, read once). A listed manifest without `name` is `reason: "library"` at the listing manifest, with `index`.
- A program input reads its manifest and every listed library manifest transitively. Identify each manifest by device and inode of the pinned file, so a manifest reached through several paths is read once. Two different manifests with the same `name`, or one list that reaches the same name twice, is `E_USAGE` with `reason: "conflict"` or `"duplicate"`. The local size and actual-read rules of §10.1 apply across the entire graph, and every manifest and member is recorded for the output-alias checks.

**Imports.** `import NAME;` is a top-level declaration of a project member (`import` is contextual: it is a declaration only when followed by an identifier and `;`). It makes library `NAME` available in **every member of the same project**, and only there; repeated imports are allowed. `NAME` must be the name of a library listed by that project's own manifest, otherwise `E_IMPORT_MISSING` at the declaration, with `details: {"module", "available"}`. A use of `NAME::…` in a project that does not import `NAME` is `E_IMPORT_MISSING` at the use. Imports form an acyclic graph: an import that closes a cycle is `E_IMPORT_CYCLE` at that declaration, with `details.cycle` the library names from the first repeated library back to it. Only imported libraries are composed; a listed but unimported library is read and parsed but contributes nothing. A single file imports nothing: `import` there is `E_IMPORT_MISSING` from the checker with `available: []`.

**Composition.** Each library reachable through imports is copied into the program once as the *module* `NAME`: its struct, enum and free-function declarations are renamed `NAME::item`, every reference in it to its own declarations is qualified the same way, and its `import` declarations are removed (their comments are carried like end-of-file comments, §10.1). Modules come first, in depth-first post-order of import declarations in member order, then the program's own items. A library contains only structs, enums and free functions: a cell, a cell function, an extern declaration or top-level statements in a library, and a module-qualified declaration name in any project member, are `E_MODULE_ITEM` with `details: {"module", "item"}` (`item` is `cell`, `cell_function`, `extern`, `main` or `qualified_name`).

**Canonical form.** The composed program is an ordinary single-file program; `pack` emits it and it checks to the same IR. A module declaration is spelled with its qualified name and an optional contextual `pub`: `pub fn text::count(spaces: u64) -> u64 { return text::helper(spaces); }`. Qualified names appear wherever a declaration or type is named: `struct text::Tally`, `text::Tally { words: 0 }`, `text::Kind::Word(n)` in expressions and patterns, `remove fn text::helper;` and `migrate text::Tally#… -> text::Tally (old)` in patches. A module path has one level (`module::item`); `a::b::c` is variant `c` of enum `a::b`. `a::b(e)` with a single by-value argument is spelled like a payload variant: lowering reads it as a call of `a::b` when the program declares function `a::b` and no enum `a`, so canonical IR names a call and the canonical source of that IR reparses to it. Library names, manifests and paths never reach the IR: moving a library checkout and updating only the listing path preserves packed source, canonical IR, every hash and generated C.

**Visibility.** A declaration named `m::x` belongs to module `m`; every other declaration (including cells, cell functions, externs and the main block) belongs to the root. A reference from one module, or the root, to a declaration of another module requires that declaration to be `pub`; root declarations are never visible in a module, so a library cannot depend on the program that imports it. A violation is `E_PRIVATE_ITEM` at the reference, with `details: {"name", "module", "from"}`. A `pub` struct field type, enum payload, parameter or return type naming a non-`pub` type of the same module is `E_PRIVATE_ITEM` with `details.exposed_by`. `pub` on a root declaration or a cell function is `E_MODULE_ITEM` with `item: "pub"`. A module name equal to a root declaration name (type, function, extern or cell) is `E_DUPLICATE_DEF` at the root declaration; so is a declaration in a project member named like a library that project imports, or like the project's own library name. `a::b(e)` therefore has one reading. In IR, `pub` is the field `"public": true` on a struct, enum or function declaration and is absent when false, so every existing program keeps its hashes.

**Live edits.** `diff` and `apply` treat module declarations like any other: changing a library function yields `fn text::helper(…)` in the derived patch, a hand-written patch may replace, add or remove qualified declarations, and the checker applies the visibility rules to the merged program. A patch replaces a declaration whole, including `pub`. Imports are not part of a patch; they are checked when the edited project is composed.

**Admission (§2.3).** (1–2) No runtime allocation, borrow, entry or update point is added: composition is static copying. (3) One canonical IR; a library is copied by content into each program that imports it, so two programs may hold different versions of a library without skew, and a module type keeps its usual layout, Live Schema IDL entry and type hash under its qualified name. (4) A library declares no extern and no cell; its effects remain the `caps` of its functions, granted to the importing program as before. (5) Composition and visibility failures are registered diagnostics at the authored member location. (6) No new operation or trap. (7) Import order and manifest graph are explicit; state, checkpoints and replay do not depend on the authoring tree. Generated C mangles module names injectively (§6).

#### 10.6.7 Derived command registrations (A68)

A named v2 library may set `"commands": true` in its manifest. Each `pub fn NAME() caps [...] -> u8` declares one command; private helpers and types are not commands. Composition appends `pub fn MODULE::dispatch(in word: Bytes) caps [...] -> Option<u8>`. It compares `word` with the exact bytes of each command identifier in member and declaration order, invokes only the matching handler and returns `Some(status)`, or `None` if none matches. An empty command set always returns `None`. A CLI can pass `arg(0)` and choose its own unknown-command status. A running cell can use the same library without reading process arguments.

The dispatcher's capabilities are the sorted union of the handlers' declared capabilities. Its name `dispatch` is reserved within an opted-in library. A conflicting declaration or a public function with parameters or a return type other than `u8` is `E_MODULE_ITEM` at the authored declaration, with `item: "command"`, `module` and `name`. `commands` is optional (default false), must be boolean and is only accepted on a named v2 library (`E_USAGE`, reason `schema`).

**Admission (§2.3).** The dispatcher is ordinary source in `pack` and the live image: its signature, body, calls, checks and hash follow the existing rules. No project code runs during compilation. There is no runtime registry, stored code address, new IR tag, allocation domain, grant, ABI or checkpoint format. Editing the library and applying the rebuilt project changes the dispatcher and its handlers in one checked patch.

#### 10.6.8 Typed sequences (A69)

A job queue can store owned records in insertion order, grow without a fixed bound in source, and take a job out for processing without copying its resources. `Seq<T>` is always `Owned`, including when `T` is `Copy`. Its element must be storable and its layout hash must be computable under the usual cycle rules. Empty construction allocates nothing. A push grows capacity from zero to 16 elements and then doubles it, saturating at `u32::MAX`. A length or size overflow, quota exhaustion or allocation failure traps with `TRAP_OOM` without changing the existing sequence. `seq_get` and `seq_remove` trap with `TRAP_INDEX_OOB` when `i >= seq_len(in s)`, including on empty sequences.

Traverse with `for i in 0..seq_len(in s) { … }`. `s[i]` is an element place: for example `bytes_len(in s[i].data)` inspects owned data without transferring it. The ordinary call exclusivity rules reject a nested mutation of the sequence while an element is borrowed (`E_ALIAS_CONFLICT`); no reference can escape a call. A `Copy` element can also be read with `seq_get`. Removing an element with `seq_remove` transfers its ownership once; destruction visits only the remaining live elements.

The canonical generic type node has `type_kind: "seq"`. The type hash preimage is `{"zorn":"type/v1","kind":"seq","elem":<element type_hash>}`. Manifest kind `seq` and reflection kind `ZORN_K_SEQ` (21) carry the element type; size 16, alignment 8. The runtime keeps the data block in the state's allocation domain. Capacity and addresses are not part of the value. Inspection renders an array in order; as with `Bytes`, a sequence or a type containing one has no `call` argument literal (`E_CALL_ARG_UNSUPPORTED`). `ZRSTATE1` writes a little-endian `u32` length followed by each element's ordinary encoding. Clone and migration build independently owned elements in the destination domain. `Seq<A>` converts to `Seq<B>` when the element conversion `M(A,B)` exists, preserving order and leaving the old state untouched, including on failure.

**Admission (§2.3).** No collector, escaping reference, new update point or ambient effect. The compiler records the element layout, enforces existing move and borrow diagnostics, and lowers all operations to defined values or synchronous traps. Snapshots and checkpoints preserve logical elements, not unused capacity.

#### 10.6.9 Versioned packages (A70)

**Program.** A word counter and a log filter are built against one versioned text library, packaged, and run from an installed toolchain with no source checkout:

```text
// textlib/textlib.zornproj: {"format":"zorn.project/v3","name":"text","version":"1.2.0","sources":["text.zorn"]}
// wc/wc.zornproj: {"format":"zorn.project/v3","sources":["wc.zorn"],"libraries":["../textlib/textlib.zornproj"],
//                "requires":[{"name":"text","version":"1.2.0"}]}
zorn package wc/wc.zornproj -o wc.zornpkg
zorn build wc.zornpkg -o wc.zornbundle     # rebuild from the recorded inputs, anywhere
zorn run wc.zornpkg                      # run the packaged application
```

**Versions.** Format `zorn.project/v3` accepts every v2 key and two more optional keys. Formats `zorn.project/v1` and `v2` reject both (`reason: "schema"`). A v3 manifest without them composes exactly like v2.
- `version`: `MAJOR.MINOR.PATCH`, three decimal numbers of 1–9 digits without a sign or a leading zero (`reason: "schema"`). Any project may declare one.
- `requires`: an array of entries `{"name": IDENT, "version": VERSION}`, each name exactly once and no other key in an entry (`reason: "schema"` or `"duplicate"`).
- A requirement is checked once the whole program input has been read, against the library of that name wherever it is listed, directly or through another library. It holds for a declared version with the same major that is not older; for major 0 the minor must match as well. Otherwise `E_LIBRARY_VERSION` (exit 2) at the requiring manifest, with `details: {"path", "name", "required", "found", "reason", "library"}`: `reason` is `"missing"` (no library of that name), `"unversioned"` (that library declares no `version`) or `"incompatible"` (a version that does not satisfy the requirement), and `library` is that library's manifest or `null`. Every command that reads a project checks requirements, so `pack`, `build`, `run`, `diff` and `apply` refuse the same input. A version never reaches the composed program, its IR or any hash, so two applications may build against different versions of one library.

**Package.** `zorn package <project.zornproj> [-o out.zornpkg]` checks and builds the program and writes one directory (default `<stem>.zornpkg` beside the manifest). The output must be absent or an empty directory, otherwise `E_USAGE`; a single file is not an input. The directory holds the bundle of `build` at its root (`manifest.json`, the cell binary, `ir.json`, `source.zorn`, `generated.c`, `zorn_rt.h`), `inputs/` and `package.json`. It is staged beside the output and renamed into place, so a failed package leaves no output.
- `package.json` records `format: "zorn.package/v2"`, `ir_hash`, `bundle_hash`, `binary_hash`, `run_once` and `units`. `binary_hash` is the full lowercase SHA-256 of the native cell binary's bytes, distinct from the generated-C `bundle_hash`. Unit 0 is the program; the rest are libraries. Each unit records its `manifest` (SHA-256), `members` (SHA-256s in manifest order) and `libraries` (unit indexes in manifest order). Version requirements and command registrations come from the recorded manifests, not a second copy of the metadata. No absolute build paths are needed. A v1 descriptor lacks `binary_hash`; v2 requires it, and null or malformed hashes are rejected.
- `inputs/<sha256>` holds the exact bytes of every recorded manifest and member, once per distinct content. A package is self-contained: no path, registry or network is consulted when it is used.

**Use.** `zorn run <package>` starts the trusted native bundle like `run <bundle>`. A packaged run-once program gets no ready timeout; `--detach`, `--paused`, `--store` and `--restore` are `E_USAGE`. `zorn build <package> [-o out.zornbundle]` verifies the recorded hashes, parses the recorded manifests and checks the program before rebuilding. Select an existing parent outside the package for the output directory. With the same toolchain and target, the result reports the original IR and bundle hashes. `E_PACKAGE` (exit 3) reports `path` and `reason`: `schema` for an invalid descriptor, `graph` for inconsistent project units, `input` for an invalid hash spelling, or `hash` for missing or changed bytes. Content hashes are not publisher signatures.

**Offline size and safety.** The §10.1 resource rules cover producing a package and reading it to rebuild or run. `package.json`, recorded manifests, source blobs and the unit graph have no fixed document-byte or entry cap. Check exact integer indexes for native representability before use, then validate the graph (including index range and correspondence to manifest lists). Use the same composition and version rules as for the checkout. Resolve `package.json` and its recorded blobs inside the selected package directory with pinned regular-file reads and the §10.1 component symlink rules. Hash and account for the actual bytes read, including the descriptor. A reader that reuses a verified blob charges its read bytes once and still processes every manifest reference in order, accounting for the storage and work those references cause. A use or rebuild may have its own operator quotas. Report a detected size or resource failure as `E_INPUT_RESOURCE`, including for recorded inputs, and apply the same failure and publication rules as §10.1. Reject outputs that would overwrite or alias package inputs as well as local project inputs.

Before launching a package, verify its recorded inputs, the checked program's `ir_hash` and `run_once`, the SHA-256 of `generated.c`, and the bundle manifest hashes against `package.json`. For v2, copy the regular, non-symlink native binary to private scratch while hashing those same bytes; require `binary_hash` to match before handing that copy to the host. A v1 package remains rebuildable and runs by compiling its verified recorded program into private scratch; its unchecked native binary is never executed, so launching it requires a native compiler. A rebuild checks the program's `ir_hash` and, when the recorded compiler version, target and native build profile match, the rebuilt `bundle_hash` before publishing output. A mismatch is `E_PACKAGE` with `reason: "hash"`, `field`, `expected` and `actual`. Checksums detect mismatches but do not authenticate a publisher or prevent someone who can change the descriptor from replacing its hashes.

**Admission (§2.3).** (1–2) No runtime allocation, borrow, entry or update point is added: a package is a bundle plus recorded bytes, and a version is a manifest field. (3) One canonical IR: the recorded manifests and members compose to the same program, and no version or package path reaches the IR, a layout or a hash. (4) A package grants nothing: the program's `caps` are checked and built as before, and running it needs the same toolchain and host. (5) Unsatisfied requirements and unusable packages are registered diagnostics with structured details. (6) No new operation or trap. (7) Everything a rebuild needs is recorded in the package by content hash and verified before use, so a rebuild is deterministic and independent of the authoring tree; a version mismatch is reported before any build output is written.

#### 10.6.10 Linux resource handles (A71)

A native provider owns a capability, a nominal handle type and a nonzero host kind. An import may pass or return `Handle<T>` by value for a named marker `T`: the ordinary eight-byte `zorn_handle_t`, never a descriptor or address. A program using the event counter declares a marker such as `struct EventCounter { unused: u8 }`; its fields do not represent the kernel object. The existing IR, type hash, layout, `Copy`, equality, schema and migration rules for `Handle<T>` apply. Copying a handle aliases one resource; dropping a copy does not close it.

**Provider contract.** `zorn_resource.h` supplies adopt, lookup and close for nonblocking descriptors. Adoption transfers ownership to this cell's host, including on failure. Lookup borrows the fd for the current provider operation only. Check both the requested kind and the slot's current generation on every lookup and close. A cell has 256 slots, with indices `0x80000000` through `0x800000ff`. Each issuance increments the slot's generation by two, starting at two; retire before wrap. These tokens cannot be live arena handles (which have odd generations). Zero is invalid. The table is not cell memory: one code-only edit or migration can keep using the same resource. Only an explicit close or host teardown releases a committed open; a retained memory snapshot does not keep a descriptor alive.

**Publication and recovery.** Migration and invariants remain pure. During probation or `exec`, a close immediately invalidates all aliases in the candidate. A pre-existing descriptor is physically closed only on commit; rollback restores its validity. Rollback closes new descriptors from the trial, without recycling their generations. A successful open and close within one trial may release the fd immediately. An uncertain publication follows the host's existing stop decision, not a claimed rollback. Memory rollback cannot retract a completed write or put consumed bytes back. On ZRSTATE1 decode, including nested handles, replace any resource token (the reserved indices and positive even generation) with `{index: 0, gen: 0}`. Neither a restored token nor a copy of it can become valid when the slot is reused. Reacquire through the granted provider. Ordinary arena handles round-trip unchanged.

**Linux event counter.** All four imports require `event`. With `H = Handle<EventCounter>`, `zorn_event_open() -> H` creates a nonblocking, close-on-exec Linux eventfd initially at zero, or returns the invalid handle. `zorn_event_add(H, u64) -> i64` writes the increment in one operation (zero on success). `zorn_event_take(H) -> i64` reads and drains the counter once, returning its value saturated to `INT64_MAX` (`-EAGAIN` if empty). Failed transfers return negative errno; a stale or wrong-kind token gives `-EBADF` without I/O. `zorn_event_close(H) -> bool` returns whether the token was live. A stale token never closes a replacement descriptor. The cap grants access only to this provider, not to an arbitrary host fd.

**Admission (§2.3).** The bounded table needs no collector or borrow across an entry. The existing canonical handle and import signatures describe the operation; the effect is granted at import resolution, with existing structured diagnostics. Every operation has a value or an error result. Kernel state is external, not checkpoint data; failure and reacquisition do not depend on clock entropy or process-ID uniqueness.

#### 10.6.11 Stored callables with explicit captures (A72)

A mapping routine accepts one value containing both the operation to perform and the data it captures. Use a named struct for the callable, a unit enum field for its target, and ordinary fields for its captures. Construct, pass, return and store it like any other struct:

```text
enum Target { Add, Sub }
struct Transform { target: Target, offset: i64 }

fn add(in cb: Transform, x: i64) -> i64 { return x + cb.offset; }
fn sub(in cb: Transform, x: i64) -> i64 { return x - cb.offset; }
fn apply(in cb: Transform, x: i64) -> i64 dispatch cb.target {
    Target::Add => add,
    Target::Sub => sub,
}
```

`Transform { target: Target::Add, offset: n }` captures the **value** of `n` at construction. A mapper invokes the callback as `apply(in cb, x)`, without inspecting its target or unpacking its captures. An owned capture (e.g. `Bytes`) is moved into the struct, makes the whole callable `Owned`, and can be used repeatedly via `in`. No form captures a borrow, stack frame, native pointer or code address.

**Declaration and identity.** After a function signature, in a program or patch, the contextual `dispatch` body (§4.5) replaces a block. Its canonical block matches the selector once, in source arm order. Each arm calls its named target, forwarding the dispatcher's parameters in declaration order: `p`, `move p`, `in p`, or `inout p` according to mode. A value-returning dispatcher returns that call; a void dispatcher executes it as a call statement. There is no fallthrough or default target. `fmt`, IR and running `source` use the expanded `match`, not a second representation. Writing the equivalent block gives the same hashes. To bound implicit source expansion, this shorthand accepts at most 64 arms, 32 parameters, and 256 UTF-8 bytes per forwarded parameter name (`E_DISPATCH_LIMIT`: `kind` is `arms`, `params`, or `param_name_bytes`, respectively; `limit` is the maximum). Explicit blocks are unaffected.

In a standalone call statement, `m::f(x,);` identifies a module-qualified call with one by-value argument. Canonical expansion uses this spelling where `m::f(x);` would instead be a discarded payload constructor. Value expressions, including `return m::f(x);`, keep the resolution rules of §10.6.6.

**Verification and live edits.** Ordinary exhaustive matching, call signatures, ownership, visibility and transitive capability checks apply to *every* arm, not just the stored target. Redefining a function body keeps the binding: at the next invocation the same tag selects the new generation's named function. A removed target or an incompatible parameter, result or effect change rejects the patch unless the dispatch and its callers still verify together. As with other call statements, a void dispatcher may discard a target's result. Changing a capture layout or the enum requires ordinary §4.9 migration for the enclosing state. Enum cases migrate by name, not ordinal; if no conversion exists, refuse the patch and leave the old value callable.

**Admission (§2.3).** Only the reflected enum and capture fields enter the schema and checkpoint. ZRSTATE1 writes the discriminant under the recorded schema and the capture values; restart uses the restored generation's dispatch body. No new ABI, host import, indirect jump through state, lifetime, update point or allocation mechanism. All operations lower to checked calls and a match, with their existing traps. The [live mapper proof](tests/e2e/linux-language/functions.sh) exercises storage, redefinition and restart.

#### 10.6.12 Explicit library specialization (A73)

A Linux program can share one collection definition and algorithm across element types. Two named library manifests in the same directory can both list `["bag.zorn"]` under `sources`, one with `"name":"small","element_type":"u8"`, the other with `"name":"signed","element_type":"i64"`. Both import normally. In `bag.zorn`, `pub struct Bag { values: Seq<Element> }` and `pub fn above(in bag: Bag, threshold: Element) -> usize { … }` give the program two statically typed collections, `small::Bag` and `signed::Bag`, and their corresponding `above` functions.

**Binding.** Optional `element_type` is valid only on a named v2 or v3 library. Its string is the exact spelling of a primitive, `Bytes`, `String`, or an unpinned local or module-qualified type name, not `Element` itself. No trivia, type constructors or inference; invalid schema is `E_USAGE` (`reason: "schema"`). The string is limited to 128 bytes (`reason: "limit"`, `limit: "element_type_bytes"`) to bound expansion. In that library only, an unqualified, unpinned `Element` in a type position, including inside another type or a cast, denotes the argument. Names in the argument resolve in the library's ordinary scope wherever it is used. A struct or enum declaration named `Element` conflicts (`E_DUPLICATE_DEF`). There is no substitution of expressions, identifiers in value position, constructors, patterns, strings or comments. Without the binding, `Element` remains an ordinary name.

**Identity, layout and live edits.** Specialization precedes module qualification and verification. Every reachable instance is checked independently, including unused functions; invalid element operations have the ordinary diagnostic and source span in the original member. Each concrete declaration has its ordinary module-qualified name; distinct modules do not share nominal struct types even for equal arguments. Its canonical source, IR, hashes and Live Schema layouts are exactly those of the hand-written concrete declarations. Editing the shared member regenerates all imported instances on the next project build or `diff`; each changed definition is replaced in the same exact-base patch. Changing the concrete type of live state follows the usual layout hash and migration checks. No specialization cache or template lookup occurs in the running process.

**Admission (§2.3).** Specialization emits only ordinary types and verified functions: no collector, stored borrow, new operation, runtime dispatch, ambient effect or change to checkpoint encoding. Move, borrow, capability, trap and migration rules apply after substitution. A package rebuild binds the argument from its recorded library manifest.

#### 10.6.13 Linux PCM sound (A74)

The separately built `providers/sound` process plays interleaved signed 16-bit little-endian stereo at 48 kHz through the local PulseAudio-compatible server. Build it with `make -C providers/sound` and start `providers/sound/build/zorn-sound` before the host. Both use `ZORN_SOUND_SOCKET`, or `$XDG_RUNTIME_DIR/zorn-sound.sock` when it is unset. The path must be absolute, fit a Unix socket address and have an owned, private parent directory; the provider refuses to replace an existing path and checks each peer's uid. The host checks the provider's uid. `--capture FILE` writes the exact PCM to a file instead of opening a sound device, for deterministic sink tests. `--trace FILE` appends one JSON line with `CLOCK_MONOTONIC` timestamps for each finished stream and each underrun: a packet that arrives after all earlier audio of its stream would have played at 48 kHz from the stream's first packet. This benchmark instrumentation never reaches the host or a cell.

After starting the provider, `zorn run providers/sound/tone.zorn --tick-ms 16 --max-ticks 30 --grant sound` plays a short generated tone.

All three imports require `sound`. With `H = Handle<SoundStream>`, `zorn_sound_open() -> H` opens a nonblocking, close-on-exec connection to the provider, or returns the invalid handle. `zorn_sound_write(H, in Bytes, usize, usize) -> i64` queues one complete packet and returns its byte count, or negative errno. The last two arguments select a range in the buffer. A packet is at most 4096 bytes and a multiple of the four-byte frame; invalid ranges, oversized packets and partial frames give `-EINVAL`. A zero-length valid range returns zero. A stale or wrong-kind handle gives `-EBADF`; a full queue gives `-EAGAIN` without accepting the packet. Playback/device failure closes the connection; a later write reports the connection error. A successful write means queued, not that sound has reached the device. `zorn_sound_close(H) -> bool` invalidates the handle and its aliases under the resource transaction rules of §10.6.10. On ordinary close the provider drains accepted frames before releasing the device; a failed provider or device can lose them.

Each connection has a bounded kernel send buffer (requested 8192 bytes), at most one 4096-byte packet in the provider and a bounded 16384-byte audio-server buffer. The provider serves at most 16 streams at once. The cell never waits for playback or calls the audio library. A write is an external effect: an already queued frame is not recalled on rollback, while resource opens and closes follow §10.6.10. Restored handles are invalid and must be reopened. No additional state layout, escaping borrow, ambient import or checkpoint format is introduced; all failures are values and the external effect is explicit in `caps`.

#### 10.6.14 Nonblocking readiness and timers (A75)

The Linux server and window workloads need to sleep without holding the cell stack. Each cell has one host-owned set of at most 256 one-shot registrations, separate from its cell state. A registration has a unique ID in `1..=INT64_MAX`; ID zero means no event. `zorn_poll_watch_event(h, id)` requires `event` and watches a live `Handle<EventCounter>` for readability, errors or hangup. `zorn_poll_timer(id, ms)` requires `poll` and registers a one-shot deadline in milliseconds on the monotonic clock. Both return `0` on success, `-EINVAL` for an invalid ID, `-EEXIST` for a duplicate, `-ENOSPC` when full, and, for an invalid or wrong-kind handle, `-EBADF`. The timer's origin is the host's published monotonic reading during that activation (§8.5); elapsed time is an external input. The private provider API also accepts writable interest for future typed resource providers; it never exposes an fd to a cell.

`zorn_poll_next()` requires `poll`, never blocks, and returns the smallest currently ready ID, consuming that registration, or `0` if none is ready. A polling failure returns a negative errno. Simultaneously observed events are therefore delivered in ascending ID order; a later observation can discover a new event before a previously returned ID. Recording the readiness and timer inputs at each observation reproduces delivery. `zorn_poll_cancel(id)` requires `poll` and removes a pending or ready registration, returning whether it existed. Closing a resource cancels its registrations, and every observation checks the kind and generation again. A new use of a slot cannot inherit an old registration.

`zorn_poll_wait(ms)` requires `poll` and requests a single wait, ending at the earliest registered readiness, timer or the specified timeout. Zero requests an immediate next step. It returns immediately to cell code: only after the activation returns may the host sleep, with no cell frame or borrow active. The next scheduled `step` runs on readiness or timeout; `zorn_poll_next() == 0` in that step indicates no notification was ready. The host still services control requests and shutdown while waiting, without running a step merely because a request arrived. With no requested wait, the normal tick schedule is unchanged. Pausing or parking suspends automatic dispatch; a manual `tick` does not block, and a pending wait takes effect again on resume.

Registrations and pending waits made during probation or `exec` commit or roll back with that operation, alongside resource ownership (§10.6.10). Kernel I/O itself is not undone. A code-only edit or migration keeps the registrations unless it changes them; a checkpoint does not serialize this host-owned set, so a restored program must register its watches and timers again. A ready registration remains ready until consumed or cancelled; a program that waits again without consuming it can run another step immediately.

**Admission (§2.3).** The bounded table adds no collector, stored borrow, native address or update point. Existing scalar IDs and handles keep their IR and schema; all time and readiness observations require `poll` or the resource's explicit capability. Errors are values, waits are interruptible by the control plane, and deterministic replay uses the recorded external observations.

#### 10.6.15 Loopback TCP server (A76)

The `tcp` capability permits listening only on IPv4 loopback and serving accepted connections. With nominal markers `TcpListener` and `TcpStream`, `zorn_tcp_listen(port: u16) -> Handle<TcpListener>` creates a nonblocking, close-on-exec listener on `127.0.0.1`; port 0 requests an ephemeral port. It returns an invalid handle on failure. `zorn_tcp_port(listener) -> i64` returns the assigned port or a negative Linux errno.

`zorn_tcp_accept(listener) -> Handle<TcpStream>` performs one nonblocking accept. Immediately afterwards `zorn_tcp_accept_error(listener) -> i64` returns 0 for success or the negative errno (`-EAGAIN` when none is pending, `-EMFILE` when the cell's resource table is full, `-EBADF` for a stale or wrong-kind listener). On failure the handle is invalid. The initial result is 0; another accept replaces it. Accepted streams are nonblocking and close-on-exec. No native descriptor enters cell state.

`zorn_tcp_read(stream, inout Bytes, start: usize, count: usize) -> i64` and `zorn_tcp_write(stream, in Bytes, start: usize, count: usize) -> i64` perform one nonblocking transfer. A valid window satisfies `start <= len` and `count <= len - start`. A stale or wrong-kind stream returns `-EBADF`; an invalid window returns `-EINVAL`; an empty valid window returns 0. Otherwise the result is the transferred byte count, possibly short, or a negative Linux errno, including `-EAGAIN` for backpressure. A zero-byte read is EOF. Reads overwrite only the returned prefix without changing the buffer length. Writes never raise SIGPIPE, and bytes already sent cannot be retracted.

`zorn_tcp_close_listener(listener) -> bool` and `zorn_tcp_close(stream) -> bool` close the respective resource, returning false for a stale or wrong-kind handle. `zorn_poll_watch_tcp_listener(listener, id)`, `zorn_poll_watch_tcp_read(stream, id)` and `zorn_poll_watch_tcp_write(stream, id)` require `tcp` and register the existing one-shot readiness notifications (§10.6.14), including errors and hangup. The caller consumes them with `zorn_poll_next` and may request an interruptible wait with `zorn_poll_wait` under `poll`; it must rearm each watch. Closing cancels watches. Opens, closes, watches and the saved accept result follow the resource trial and rollback rules (§10.6.10); a connection accepted in a failed trial is closed. Network I/O and peer-visible effects themselves cannot be rolled back. Checkpoints invalidate these handles, so restart requires reacquisition.

**Admission (§2.3).** Existing host-owned handles, bounded resource/watch tables, `Bytes`, canonical import signatures and checkpoint encoding are reused. No borrow survives an invocation or wait. All network authority and nondeterminism pass through `tcp`, and every operation returns a value or a synchronous error without blocking the cell stack. The echo example and its real-socket test exercise two clients, partial transfers, backpressure, EOF, cleanup and live inspection.

#### 10.6.16 Linux windows and keyboard input (A77)

The separately built `providers/window` process opens visible, resizable SDL2 windows and receives input without calling a display library on the cell stack. Build it with `make -C providers/window` and start `providers/window/build/zorn-window` before the host. Both use `ZORN_WINDOW_SOCKET`, or `$XDG_RUNTIME_DIR/zorn-window.sock` if unset. The path must be absolute, fit a Unix socket address and have an owned, private parent; the provider refuses to replace an existing path and checks each peer's uid. The host checks the provider's uid. Each connection owns one window; the provider serves at most 16 windows. `--trace FILE` appends one JSON line with `CLOCK_MONOTONIC` timestamps for each forwarded event and each displayed frame (receipt, start and end of `SDL_UpdateWindowSurface`); this benchmark instrumentation changes no packet.

The window and input imports require `window`. With `H = Handle<Window>`, `zorn_window_open(u32, u32) -> H` requests a window of the given width and height in window coordinates. Each axis must be positive and fit the resize representation `1..=0xffffff`. Invalid dimensions, a failed connection or enqueue, and exhaustion of handle slots return the invalid handle. Opening is asynchronous: a valid handle means the request was queued. The provider checks the exact request against the backend and its budgets before making the window visible. A backend or budget refusal is reported as a terminal event (kind `5`). The provider never clamps the requested dimensions to make an unsupported open succeed. Window-manager resizes after opening are reported as events.

`zorn_window_next(H) -> i64` takes one event without blocking. `zorn_window_watch(H, u64) -> i64` registers the socket for a one-shot readable notification using §10.6.14, and `zorn_window_close(H) -> bool` closes it. A stale or wrong-kind handle gives `-EBADF` from `next` or `watch`, and false from `close`. `next` returns `-EAGAIN` when empty, `-EPIPE` after disconnection and `-EPROTO` for a malformed packet. Watch IDs, cancellation and waits follow §10.6.14. Taking an event does not register a wait.

A positive event is `(kind << 48) | (a << 24) | b`, with two 24-bit fields. Kinds are `1` for key press, `2` for release (`a` is the SDL physical scancode, `b` zero), `3` for resize (`a` width, `b` height in window coordinates), `4` for a window-manager close request (both zero), and `5` for terminal provider failure (`a` is a positive Linux errno, `b` zero). Kind `5` covers startup, resize and presentation failures. An actual resize with an axis above `0xffffff` ends the connection with kind `5` and `EOVERFLOW`, never a truncated resize event. A resize with a nonpositive axis also ends it (kind `5`, `EINVAL`). If the window is temporarily without a drawable, as when minimized, defer drawing until a drawable is available. Repeated key-down events are omitted. A close request leaves the decision to close the handle to the program.

Mouse input and relative-mode results add event kinds without changing these encodings (§10.6.17).

Events are ordered per window. On a terminal error the provider enqueues kind `5` before disconnecting if the connection can accept it. If the event queue is full, the provider disconnects instead of silently dropping an event and continuing. After queued events are consumed, `next` reports `-EPIPE`. Kind `5` uses `ENOTSUP` for unsupported backend geometry, `ENOSPC` for a request that cannot fit a configured resource budget, `ENOMEM` for allocation failure within the configured budget, `EPROTO` for a malformed provider message and `EIO` for other display failures. A disconnected token still needs closing to release its resource slot.

Window handles obey §10.6.10. Copies alias, committed resources survive live edits, trial opens and closes follow commit or rollback, and restart requires reacquisition. Window and input are external effects. A rollback cannot retract a displayed window or restore consumed events. No window handle contains a native address. No display wait holds a cell frame. The capability grants access to the window provider through the existing imports. Text input is not supplied.

**Admission (§2.3).** The existing typed handle and scalar imports add no collector, stored borrow, layout, checkpoint encoding or update point. `window` and `poll` make external effects explicit. Operations return a value or an error. Replaying a cell requires recording its observed events and readiness results.

#### 10.6.17 Window frames (A78, A89)

**Mouse input and relative mode (A97).** The existing packed `zorn_window_next` stream also carries mouse input. Kind `6` is absolute position `(x, y)` in window pixels, in the same window coordinate system as resize, not necessarily the high-DPI drawable. Kind `7` is relative motion `(dx, dy)`. Each SDL motion produces kind `6` followed by kind `7`. Kinds `8` and `9` are button press and release: `a` is the nonzero SDL button number and `b` is zero. Each button event is immediately preceded by kind `6` with that button event's position, so picking does not depend on an earlier motion. Kind `10` is the horizontal and vertical integral wheel movement; positive means right and up, including when SDL reports a flipped wheel. Mouse positions, deltas and wheel components are signed 24-bit two's-complement values, in `-8388608..=8388607`: decode a field `v` as `v - 16777216` when `v >= 8388608`. An unrepresentable component terminates the stream with kind `5`, `EOVERFLOW`, rather than truncating it. These events share the ordering and backpressure rules of §10.6.16.

`zorn_window_relative(H, bool) caps [window] -> i64` requests relative, grabbed mouse mode when true and normal mode when false. It returns `-EBADF` for a stale or wrong-kind handle, `-EAGAIN` if the nonblocking request queue is full, `-EPIPE` on disconnection, or another negative Linux errno on a transport failure. Zero means only that the request was queued. The provider processes requests in order with submitted frames and reports each result as kind `11`: `a` is the requested mode (`0` or `1`), `b` is zero on success or a positive Linux errno (`ENOTSUP` if the display backend refuses). A failed request leaves the previous mode unchanged. A new window starts in normal mode. Closing the window or losing its provider releases its capture.

A request behind a frame deferred while the window has no drawable waits for that frame; it cannot overtake the frame queue.

**Mouse admission (§2.3).** The existing bounded host-owned window resource and socket carry scalar events and requests; no collector, stored borrow, native address, additional update point, state layout or checkpoint encoding is introduced. The canonical import signature carries the `window` capability and the core runtime keeps no SDL dependency. Each enqueue, backend refusal, overflow and disconnect has a defined numeric result or event; compiler errors remain structured. Replay must supply the recorded enqueue results, ordered mouse and mode-result events, failures and readiness observations. Mode changes and consumed inputs are external effects: rollback cannot undo them, while closing a trial-open window releases its capture. Restored handles are invalid and a restored program reacquires the window and requests its mode again.


[Grid Runner](examples/grid-runner/) and other live drawing programs can submit content at the drawable's native pixel resolution, from a small pixel-art frame through 3840×2160, 7680×4320 and wider frames on supporting systems. The window size and the source frame size are independent. `zorn_window_present(Handle<Window>, in Bytes, u32, u32) caps [window] -> i64` submits one complete frame. Pixels are tightly packed in row-major R, G, B, A order with four bytes per pixel. The provider displays RGB opaquely and ignores A.

**Representation and validation.** Check the handle's kind and generation first (`-EBADF`). Zero width or height returns `-EINVAL`. In checked unsigned 64-bit arithmetic compute the row stride `width * 4` and then `height * stride`. A multiplication overflow returns `-EOVERFLOW`. A byte count above `UINT32_MAX` cannot fit a single `Bytes` (§10.6.2) and returns `-EMSGSIZE`, even if the buffer supplied is shorter. Otherwise its length must equal the byte count exactly (`-EINVAL` for a mismatch), including when it is empty. This import accepts one `Bytes` per frame. A larger logical image requires a separate future contract for multiple buffers, even if the provider can tile a representable frame for rendering. Before converting sizes or offsets to host or backend types, check that they fit. Inability to represent the complete transport object, including its overhead, returns `-EOVERFLOW`. Apply the same geometry and length checks to the actual transport payload at the receiver before consuming pixels or allocating from request fields. Reject malformed, incomplete or inconsistent messages with a protocol failure. A declaration of a length alone confers no right to allocate.

**Backend and resource limits.** There is no product limit at 128, 8192, 4K or 8K. Frame dimensions are constrained by their byte representation, independently of the resize-event fields. Window creation and resize depend on the backend's window and drawable limits. Frame rendering depends on the backend's drawable, upload, texture and pitch limits. If an exact render is possible using multiple textures within the budgets, a single-texture limit alone does not justify refusal. Draw such tiles as one complete image. When the backend cannot render the exact content at its submitted resolution with the specified fit, report `ENOTSUP`. The operator and device may impose lower limits. Bound both per-window and aggregate provider usage, including queued or in-flight payloads, the retained complete frame, drawable, textures and any simultaneous replacements or scratch space. Check and reserve the charge for each stage before allocation or publication, accounting for old and new storage that must coexist. Use `ENOSPC` for a request that cannot fit the configured budget even without earlier queued work, and `ENOMEM` for allocation failure within budget. The import returns a negative errno for a refusal it detects before enqueue. A refusal first detected after enqueue is a terminal provider failure under §10.6.16. On Linux the host reads `ZORN_WINDOW_FRAME_BUDGET` at startup: the bytes of queued payloads each window may hold, a positive decimal number rounded up to a multiple of 64 KiB (default 256 MiB, at most 1 TiB; any other value means the default). At most 32 frames are queued per window, and each occupies its length rounded up to 64 KiB. A frame that cannot fit the window's budget even with an empty queue is `-ENOSPC`. The provider reads `ZORN_WINDOW_PROVIDER_BUDGET` (default 4 GiB) and refuses a window whose payload budget does not fit beside those of its other windows with a terminal `ENOSPC` event.

**Queue and ownership.** Return `0` only when ownership of an immutable copy of the complete frame has passed to the bounded transport for that window. The caller may immediately mutate, move or drop the input buffer. No pointer into it and no borrow survives the call. Use bounded control messages and separately owned payload storage sized for admitted frames. Neither a frame-sized stack allocation nor an enlarged single socket packet provides the transport. Keep the wait for resources, display work and peer progress off the cell stack. Bound the work on the cell thread by the admitted payload and keep any long copy cooperatively interruptible under §7.4. If the call is interrupted before publication, reclaim its reservation without exposing a partial frame. A temporary lack of queue capacity, including a budget currently occupied by earlier work, returns `-EAGAIN`. Retry later with the complete frame. A readability watch is for events and disconnection, not a notification of writable capacity. A disconnected provider gives `-EPIPE`. A synchronous refusal leaves the queue and displayed image unchanged. A private protocol change must distinguish incompatible peers and cannot silently fall back to scaled substitutes for an accepted frame.

**Display and resize.** A queue result of `0` confirms enqueue only. The existing event stream has no per-frame displayed acknowledgment. Presentation occurs when the provider successfully presents the complete image to the backend and is distinct from compositor or scan-out timing. Process accepted frames in order with no partial updates or silent drops on a live connection. Validate the frame's ownership and identity against its connection and reserve any backend storage before drawing. Replace the last complete frame only after the new image is ready to present as a whole. A failed transfer or draw never exposes a partially updated image. A terminal failure may end the window and discard pending frames. On a supported resize, fit and redraw the last complete frame against the current drawable without requiring resubmission. Use nearest-neighbor sampling from the full source for the established window fit, including a small source intentionally scaled to a larger drawable. Equal source and drawable dimensions are a one-to-one pixel mapping. Never crop, clamp, or substitute a lower-resolution source to make a frame appear supported. A resize does not invalidate complete queued frames, which are drawn to the current drawable when processed.

**Lifetime.** Release transport and presentation resources exactly once on consumption, failed submission, replacement, close or peer death as applicable. A committed close, host teardown or rollback of a trial open ends the connection and releases its outstanding resources, including frames that can no longer be delivered. A trial close of a pre-existing window follows §10.6.10 and rollback can restore access to that same connection. Rollback of cell memory does not undo a successful enqueue or presentation on a still-live connection. Frame reservations and events cannot transfer to a replacement window through a reused resource slot. After restart the application reacquires the handle and submits a new frame.

**Admission (§2.3).** (1) Provider-owned, budgeted buffers have explicit reclamation. The cell's snapshot, migration and quiescence rules stay intact. (2) A submission copies within the second-class borrow and retains only provider-owned data. (3) The existing canonical `Bytes`, handle and import signatures retain their IR and Live Schema IDL representations. The transport is private to the provider and host adapter. (4) All effects pass through the existing `window` imports and their grant checks. SDL remains in the separately built provider and the C17 core runtime stays free of external libraries. (5) Invalid input, representational limits, resource refusal, retry and disconnection have distinct machine-readable results through existing scalar errno values and packed events. The existing structured compiler diagnostics still govern the import and capability boundary. (6) Bounds and narrowing are checked before use. Results are defined values or the existing cooperative interruption traps. (7) Checkpoints carry only ordinary cell data, with restored window handles invalidated as in §10.6.10. Rendering and resource pressure are external effects. Replay supplies recorded import results, input events and readiness observations. [Executable size and result vectors](tests/conformance/frame-size-contract/) use synthetic backend limits and budgets.

#### 10.6.18 UTF-8 text (A79)

**Program.** A tool joins a user's name with a greeting, finds a word in it and prints the result; a live service keeps the text it was given in its state:

```text
let mut t = string_from("Grüße, ");
string_push_str(inout t, "Zoë 🙂");
let at = string_find(in t, in string_from("Zoë"), 0);
assert unwrap(at) == 9;
assert string_len(in t) == 18;
assert string_char_count(in t) == 12;
println(in t);
```

**Type.** `String` is a reserved type name: an owned, growable sequence of bytes that is always well-formed UTF-8 (Unicode §3.9, Table 3-7: no overlong forms, no surrogates, nothing above U+10FFFF). Its `ir/v1` type node is `{"type_kind": "string"}` (an additive tag). Its layout kind is `string`: 16 bytes, alignment 8, not `Copy`, with the `type_hash` of `{"zorn": "type/v1", "kind": "string"}`, identical in every program. It has the representation of `Bytes` (`zorn_bytes_t`, §10.6.2) and every storage, ownership and growth rule of §10.6.2: field, array element, local, parameter (`in`, `inout`, `move`) or return value; not an arena element (`E_ARENA_ELEM_NOT_COPY`) or option payload (`E_OPTION_ELEM_NOT_COPY`); `E_EVAL_RESULT_NOT_COPY` and `E_CALL_ARG_UNSUPPORTED`; at most 4,294,967,295 bytes; capacity 0, 16, then doubling; a growth that the limit, the domain quota or the allocator refuses raises `TRAP_OOM` and leaves the string unchanged. `String` and `Bytes` are distinct types with distinct hashes; `str` remains the type of string literals and cannot be stored.

**Bytes and code points.** A *byte offset* indexes the UTF-8 encoding; a *code point* is one Unicode scalar value. A *boundary* is an offset `i <= len` where `i == len` or byte `i` is not a continuation byte (`0x80..=0xBF`). Every length, offset and index of a `String` built-in is a byte offset in `usize`; only `string_char_count`, `string_char_at` and `string_push_char` speak about code points. The empty string has length 0 and no code points; it allocates nothing. U+0000 is an ordinary code point: a string has no terminator, `"\0"` and `string_push_char(inout t, 0)` store one zero byte, and every operation, the inspection encoding and the checkpoint carry it. No operation normalizes, case-folds or segments text; equality and order compare bytes, which for UTF-8 is code point order.

**Operations.** The `string_*` built-ins are pure; `println(in t)` requires `stdout`. Literal arguments (`str`) are written without a marker, like `println`.

| Built-in | Type | Notes |
|---|---|---|
| `string_new()` | `-> String` | empty; allocates nothing |
| `string_from(s)` | `str -> String` | a copy of the literal |
| `string_len(in t)` | `-> usize` | number of bytes |
| `string_char_count(in t)` | `-> usize` | number of code points |
| `string_byte(in t, i)` | `usize -> u8` | `TRAP_INDEX_OOB` if `i >= len` |
| `string_char_at(in t, i)` | `usize -> u32` | the code point starting at `i`; `TRAP_INDEX_OOB` if `i >= len` or `i` is not a boundary |
| `string_next(in t, i)` | `usize -> usize` | the boundary after that code point; same traps |
| `string_push_str(inout t, s)` | `str -> void` | appends the literal |
| `string_append(inout t, in u)` | `-> void` | appends `u`; `t` and `u` are disjoint places (§5.3) |
| `string_push_char(inout t, c)` | `u32 -> void` | appends the UTF-8 encoding of `c`; `TRAP_CAST_RANGE` if `c` is a surrogate (`0xD800..=0xDFFF`) or above `0x10FFFF` |
| `string_slice(in t, start, end)` | `usize, usize -> String` | a copy of bytes `[start, end)`; `TRAP_INDEX_OOB` unless `start <= end <= len` and both are boundaries |
| `string_find(in t, in p, from)` | `usize -> Option<usize>` | the smallest boundary `i >= from` at which the bytes of `p` occur; `None` if there is none or `from > len`. An empty `p` finds the first boundary `>= from` |
| `string_eq(in a, in b)` | `-> bool` | same bytes |
| `string_cmp(in a, in b)` | `-> i32` | `-1`, `0` or `1` in lexicographic byte order (a proper prefix orders first) |
| `string_clear(inout t)` | `-> void` | length 0; keeps the capacity |
| `string_push_utf8(inout t, in b)` | `Bytes -> bool` | appends `b` if it is well-formed UTF-8 and returns `true`; otherwise returns `false` and leaves `t` unchanged |
| `string_push_utf8_lossy(inout t, in b)` | `Bytes -> usize` | appends `b`, replacing each maximal subpart of an ill-formed subsequence (Unicode §3.9, "U+FFFD Substitution of Maximal Subparts") with U+FFFD; returns the number of replacements |
| `string_to_bytes(in t)` | `-> Bytes` | a copy of the UTF-8 bytes, using the ordinary `Bytes` growth schedule |
| `println(in t)` | `String -> void` | the `stdout` effect of §10.6.1 on the bytes of `t` |

Every operation that writes checks its traps before it changes the logical string: a trapping append, slice or push leaves its contents unchanged. A string built-in's generated scanning, searching, copying and comparison loops poll at its call site before each chunk of at most 4096 bytes or iterations (§7.4); an interrupt or deadline cannot publish a partially updated string. Allocation and growth use the existing `Bytes` native services. `string_find` and the validating operations run in time linear in their inputs and use constant extra space. Text arriving as bytes, from standard input, a file or a socket, becomes a `String` only through `string_push_utf8` or `string_push_utf8_lossy`; invalid input is therefore a value (`false`) or a visible U+FFFD, never a trap and never an invalid `String`.

**Representation.** A `String` is a `zorn_bytes_t` in the state's allocation domain, grown, destroyed and cloned by the services of §10.6.2; generated code reaches it only through the inline `zorn_string_*` helpers of `zorn_rt.h`. The reflection kind is `ZORN_K_STRING` (22, after `ZORN_K_SEQ`); the layout of `zorn_type_desc_t` is unchanged and a host older than this amendment refuses such a bundle as an unknown kind (`E_LOAD_FAILED`). The reflective walker treats a string like a byte buffer when it clones, reclaims and collects, and its validation additionally requires well-formed UTF-8.

**Inspection and checkpoints.** `state` encodes a string as `{"chars": n, "text": t}` (§8.7): `n` counts the code points of the whole string and `t` is the JSON string of the requested page. A string is a container whose offsets and limits count code points, so a page never splits one. ZRSTATE1 stores the `u32` byte length and the exact bytes (§7.8); a decoded string that is not well-formed UTF-8 is `E_CHECKPOINT_INVALID`. Capacity is not part of the value.

**Migration.** Every string has the same type hash, so a derived conversion is the identity copy of §10.6.2 (rule 2 of §4.9). A change between `String` and `Bytes` is not derived (`E_MIGRATE_UNDERIVABLE`, or `E_PATCH_MISSING_MIGRATE` for the root state): a user migration reads `in old.f` and builds the new value, for example with `string_push_utf8_lossy`. A trap rejects the patch and the old generation keeps its complete text; `rollback` restores the snapshot, including every string, exactly.

**Canonical form.** A string literal's IR value is its decoded text, so `"é"`, `"\u{E9}"` and `"\xC3\xA9"` are one literal with one `ir_hash`; the canonical source prints it with the escapes of §4.5. The built-ins are ordinary call nodes of their reserved names.

**Admission (§2.3).** (1) Region allocation in the state's domain; the services of `Bytes`. (2) Reached only through second-class `in` and `inout` borrows. (3) One canonical type node and the fixed manifest layout `string`. (4) Pure; output goes through `println` and its `stdout` capability. (5) Existing registered diagnostics. (6) Every operation yields a value, `TRAP_INDEX_OOB`, `TRAP_CAST_RANGE` or `TRAP_OOM`; invalid input is a value. (7) Checkpoints carry exactly the bytes; no address enters an encoding.

#### 10.6.19 Text-key maps and sets (A80)

The `stdlib/textmap` library stores `String` keys with byte-exact equality, including empty strings and U+0000. `counts.zornproj` provides `textmap`, a map to `u64`; another named manifest in that directory can specialize the same `map.zorn` on a different storable `Element` (§10.6.12), including an owned type. `set.zornproj` provides `textset`, a set using the same map implementation.

`textmap::new` makes an empty map. `len` counts entries; `index(in map, in key)` returns `Option<usize>` naming the entry in `map.entries`, and `same_keys` compares key membership without comparing values. To read or update a value, use that entry's `value` field. `insert(inout map, Entry { key, value })` consumes the owned entry and returns true for a new key, false when it replaces an existing value. `remove(inout map, in key)` returns whether the key existed. `textset` supplies `new`, `len`, `contains`, `insert`, `remove` and `equal`; set equality ignores insertion order.

New keys append to the entries and replacing a key keeps its position. Removal fills the vacated position with the previous last entry, when there is one. Reinsertion appends the key again. Map and set traversal follow this deterministic entry order. An index is valid only until the next removal. Applications may read entries and update their values, but must not mutate keys, entry order or the bucket sequence directly: struct fields are public in this language and the library cannot enforce that invariant.

Keys use 64-bit FNV-1a and linear probing, starting with 16 buckets and doubling if an insertion would exceed half live occupancy. Removal marks a tombstone and updates the bucket of the moved entry. Removing the last remaining key releases the bucket table. This index maintenance uses constant extra space and has expected constant cost for bounded-size keys under even hash distribution. Insertion reuses tombstones along its probe chain or rebuilds at the same capacity before live entries plus tombstones would exceed three quarters of the buckets. Deletion probes before mutating the map and updates the index before destroying the removed entry. Growth and rebuilding prepare the replacement index before changing entries, so allocation failure or cooperative interruption leaves the index consistent.

The map is ordinary Zorn source: its owned sequences, strings and element values use their existing IR, reflected layouts, checkpoint and migration rules. It adds no capability, host resource, native address, escaping borrow or new trap. Checkpoints retain entry order and the index. Comparing map values remains an application operation because the specialization does not impose an equality operation on `Element`.

#### 10.6.20 Run-once files and directories (A81)

**Authority and execution.** A Linux command-line tool can read and write files in an operator-selected directory. Before starting the host, set `ZORN_FILES_ROOT` to an absolute directory path; the host opens it once at process startup and rejects a final symbolic link. An unset, relative, inaccessible or invalid root makes `zorn_files_root` return an invalid handle. The environment value supplies a path grant, not the `files` capability: the program must also request and receive `files`. Without it the existing capability gate refuses the program. These imports may wait on the filesystem, so like §10.6.4 they are run-once-only and unavailable to a live cell or a run with a step deadline. No default filesystem access is granted by setting the environment alone.

**Paths.** Declare nominal markers `struct FileDir { unused: u8 }` and `struct File { unused: u8 }`. The imports use `Handle<FileDir>` and `Handle<File>` by value. `zorn_files_root() -> Handle<FileDir>` creates an independently positioned handle for the configured root. Every other name is an `in Bytes` single component of 1–255 bytes: NUL, `/`, `.` and `..` are invalid (`-EINVAL`). Names need not be UTF-8. `zorn_files_dir_open(dir, in name) -> Handle<FileDir>` opens a subdirectory, never following a final symlink. Thus a caller traverses directories only by explicitly opening each component. `zorn_files_open(dir, in name, mode: u32) -> Handle<File>` opens a regular file, never following a final symlink; non-regular files are refused.

This is authority over names reached through opened directory handles, not an OS sandbox: hard links can alias another name, and a directory moved externally remains accessible through an already opened handle. Trust the selected tree and its concurrent writers. New files are created with mode `0600` subject to the process umask.

**Open and errors.** Mode bits are read `1`, write `2`, create `4`, exclusive create `8`, and truncate `16`. At least read or write is required; create and truncate require write, exclusive requires create, and unknown bits are invalid. Truncation occurs only after the open has been checked to be a regular file. An open returns the invalid handle on failure. `zorn_files_open_error(dir) -> i64` returns `0` after a successful file or directory open on that handle, or the negative Linux errno from its most recent failed open; a stale directory gives `-EBADF`. The host owns the bounded handles and closes them at teardown (§10.6.10); `zorn_files_close(file) -> bool` and `zorn_files_dir_close(dir) -> bool` close them, returning false for stale or wrong-kind handles.

**I/O and directories.** `zorn_files_read(file, inout bytes, start, count) -> i64` and `zorn_files_write(file, in bytes, start, count) -> i64` use the window and error rules of §10.6.4; one call transfers at most 4096 bytes, so a larger request can be short. Reads return zero at EOF. `zorn_files_next(dir, inout bytes, start) -> i64` writes the next entry's raw name starting at `start`; at least 255 bytes must remain in the buffer or it returns `-EINVAL`. It returns the name length, zero at end of directory, or negative errno. Enumeration can include `.` and `..`; order and changes made concurrently are filesystem observations. After an enumeration error the directory position is unspecified.

`zorn_files_sync(file: Handle<File>, data_only: bool) caps [files] -> i64` waits for Linux `fdatasync` when `data_only` is true, or `fsync` when false, and returns zero or negative Linux errno, including `-EBADF` for stale or wrong-kind handles. It does not close the handle or change its position. A successful file sync does not guarantee persistence of the directory entry naming it; this provider has no directory sync import.

`zorn_files_rename(from, in old, to, in new) -> i64` renames an entry without replacing an existing destination; `zorn_files_unlink(dir, in name) -> i64` removes a file or symbolic link, not a directory. Both return zero or negative Linux errno. They operate on entries themselves, not symlink targets. A stale or wrong-kind handle is `-EBADF`. Kernel I/O, renames and unlinks are external effects and cannot be undone by restoring cell memory.

**Admission (§2.3).** The existing bounded resource table, borrowed byte buffers, canonical import signatures and capability gate introduce no new state layout, escaping borrow or update point. Filesystem results and errors enter through `files`; reads and directory order are external observations. Calls produce counts, handles or errors and cannot run in live cells where a filesystem wait would block an update point.

Sync adds no state or ownership, borrow, schema, diagnostic, or update-point rule: it uses the canonical typed import and existing run-once `files` grant. The WAL benchmark can now wait for group commits; filesystem results and failures are nondeterministic capability observations that replay must supply without repeating the external sync. Sync and prior writes cannot be undone on rollback. Existing resource rules still close provider handles at teardown and revoke them on restore; sync neither releases nor reacquires them. Non-Linux providers return `-EBADF` for unavailable file handles.

#### 10.6.21 Bounded HTTP requests (A82)

The ordinary `stdlib/http` library incrementally parses one request header section from a `Bytes` buffer of 8192 bytes. The limit includes the request line, every header, and the final `\r\n\r\n`. A complete section of exactly 8192 bytes is valid; reaching the limit with a valid but incomplete section is too large. A line ends only with CRLF. A request line is `METHOD SP TARGET SP VERSION CRLF`, with exactly one space at each separator, an HTTP token method, a target beginning with `/` and containing only visible ASCII, and `HTTP/1.0` or `HTTP/1.1`. Header names are nonempty HTTP tokens immediately followed by `:`; values contain only visible ASCII, space or tab. Folded headers, bare line endings and control bytes are invalid.

Header names are compared without ASCII case. HTTP/1.1 requires exactly one nonempty `Host` header; HTTP/1.0 permits at most one, also nonempty. Whitespace around a header value does not make an empty value nonempty. The library rejects every `Content-Length` or `Transfer-Encoding` header, including zero lengths: request bodies and ambiguous framing are outside this subset. Bytes already received after the terminating blank line are invalid; no request is interpreted as a second request.

`http::new()` returns a request with an 8192-byte `data` buffer and `used` equal to zero. A caller reads at `used`, then passes the number read to `http::consume(inout request, count)`, never exceeding the remaining buffer. It returns `More`, `Ready`, `Invalid`, or `TooLarge`. A ready request exposes `target_start` and `target_end` as byte offsets into `data` and `is_get` for the exact method `GET`. The library retains only owned values and scalar offsets; no borrow survives a call.

`examples/http-server.zornproj` listens on an ephemeral IPv4 loopback port and exposes it through `state`. It serves at most two connections concurrently and closes each after one response. `GET /` returns `200` with `ok\n`; another GET target returns `404`; another valid method returns `405` with `Allow: GET`; malformed input returns `400`; an incomplete section at the limit returns `431`. EOF before a complete section closes the connection without a response. Each response has a correct `Content-Length` and `Connection: close`; short nonblocking writes resume when writable. A slow peer cannot prevent the other peer or the control plane from progressing.

This library introduces no new language operation, ABI, capability or checkpoint format. It uses existing owned bytes, checked operations and explicit `tcp` and `poll` imports; transmitted bytes are external effects and cannot be undone by rollback.



#### 10.6.22 Linux child processes (A83)

A live Linux tool can run a named executable without holding its cell stack while the executable starts, runs, or waits for I/O. The `process` capability is authority to execute native programs with the broker's OS permissions; it is not a sandbox. It requires an explicit standalone grant, even at initial launch. Private-control managed hosts refuse it with `E_CAP_NOT_GRANTED`: the source-only managed contract (§8.5.1) does not admit native execution on the operator's authority.

The operator starts `runtime/build/tools/zorn_process` and sets `ZORN_PROCESS_SOCKET` to an absolute Unix socket path in a real, owned `0700` directory. The socket is `0600`; both peers check the other's uid. The broker executes an absolute path directly, never through a shell or PATH lookup. The child receives an empty environment and only its three standard descriptors; each is a separate pipe. Its stdin, stdout and stderr are independent. The broker may serve at most 16 children at once.

With nominal marker `Child` and `H = Handle<Child>`, all imports below require `process`. `zorn_process_start(in path: Bytes, in argv: Bytes) -> H` submits a request without waiting. The path is 1–4096 bytes, begins with `/`, and contains no NUL. The arguments are at most 8192 bytes and 64 NUL-terminated byte strings; zero arguments and empty arguments are valid. The broker supplies the path as `argv[0]`. Invalid inputs, an unavailable broker or an exhausted table return the invalid handle; a successfully submitted request can still fail at `exec`.

`zorn_process_status(H) -> i64` returns `-EINPROGRESS` while startup is pending, `0` while running, `1 + exit_code` after normal exit, `256 + signal` after signal termination, or a negative Linux errno for a launch or transport error. Terminal results remain readable. `zorn_process_write(H, in Bytes, start, count)`, `zorn_process_stdout(H, inout Bytes, start, count)` and `zorn_process_stderr(H, inout Bytes, start, count)` each perform one nonblocking transfer with the window rules of §10.6.15. They return a byte count, zero for an empty window or EOF, `-EINPROGRESS` before startup, or a negative errno. No transfer grows a buffer. `zorn_process_close_stdin(H) -> i64` closes the input pipe, returning `0`, `-EPIPE` if already closed, `-EINPROGRESS` before startup, or `-EBADF` for a stale handle. `zorn_process_close(H) -> bool` invalidates the handle; its connection asks the broker to kill and reap a still-running direct child. Empty valid windows perform no I/O.

After the child exits, its stdout and stderr pipes remain readable until EOF.

Connections and pipe ownership follow §10.6.10: a trial-born child is terminated on rollback; closing a pre-existing child in a trial takes effect on commit. Already executed native code, transferred bytes and closing stdin are external effects and cannot be rolled back. Shutdown closes all connections. The broker kills and reaps direct children on disconnect and orderly broker shutdown; descendants may outlive them, and abrupt broker failure is not a durable supervision guarantee. Checkpoint restore revokes handles, so a restored program must start any child again. A cell can use `zorn_poll_wait` between activations while the child runs.

**Admission (§2.3).** The existing bounded resource table owns nonblocking descriptors, never cell-state pointers or escaping borrows. Canonical handle and import signatures retain their existing IR and schema. Native execution and nondeterminism require the explicit `process` capability; outputs and failures are values. External effects are not presented as transactional or checkpointed.

#### 10.6.23 Linux desktop sessions (A112)

A managed Zorn shell can read bounded world-event batches and submit a candidate proposal without holding the compositor, its descriptors or its scene on the cell stack. The provider process owns the `AF_UNIX` `SOCK_SEQPACKET` connection to a desktop anchor; the host contains only the fixed bounded codec. The base platform registers `desktop`, so the managed checker and host resolve the same imports: the grant is decided before the host starts, a patch cannot widen it, and a managed host still refuses project-native adapters.

The anchor endpoint is `ZORN_DESKTOP_SOCKET` when it names an absolute path, else `$ZORN_HOST_RUNTIME_DIR/zorn-desktop.sock`, else `$XDG_RUNTIME_DIR/zorn-desktop.sock`. The host publishes the private runtime directory it was started with, so a managed host launched with an empty environment finds an anchor the operator placed there. The host checks the peer uid on connect and resolves the endpoint before the first cell starts, never on a cell stack.

With nominal marker `DesktopSession` and `H = Handle<DesktopSession>`, all five imports require `desktop`:

```zorn
extern "C" fn zorn_desktop_open() caps [desktop] -> Handle<DesktopSession>;
extern "C" fn zorn_desktop_events(h: H, inout batch: Bytes, offset: usize, count: usize) caps [desktop] -> i64;
extern "C" fn zorn_desktop_submit(h: H, in proposal: Bytes, offset: usize, count: usize, epoch: u64) caps [desktop] -> i64;
extern "C" fn zorn_desktop_epoch(h: H) caps [desktop] -> u64;
extern "C" fn zorn_desktop_close(h: H) caps [desktop] -> bool;
```

`zorn_desktop_open` returns an invalid handle when the endpoint is absent, the peer uid differs or the session table is full; a valid handle means the connection was queued, not that the anchor has sent its first packet. `zorn_desktop_events` takes at most one complete batch into `batch[offset .. offset+count]` and returns its byte count. No batch is ready: `-EAGAIN`. A packet that does not fit the window or configured budget: `-ENOSPC`, and the batch is dropped rather than truncated. A provider-pushed refusal returns its negative errno; a stale handle is `-EBADF`, a lost connection `-EPIPE` and a malformed packet `-EPROTO`.

`zorn_desktop_submit` returns `0` when the proposal was queued, `-EAGAIN` when the send queue is full, `-ENOSPC` when the proposal exceeds `ZORN_DESKTOP_SUBMIT_BUDGET` or the limit the anchor announced in its `HELLO`, and `-ESTALE` when `epoch` differs from the last published epoch on the session. The last two are decided before any packet leaves the host. A refusal the anchor decides later, such as a payload that fails its own schema check, is delivered by the next `events` call. No submit waits for the anchor. `zorn_desktop_epoch` returns the last epoch observed in a `HELLO` or `BATCH` packet, or 0; it never blocks.

Packets are one fixed 32-byte header (`type`, `status`, `len`, `protocol`, `epoch`, `limit`) plus at most one budget-sized payload. The anchor pushes `HELLO`, one `BATCH` per available batch and a `STATUS` for a refused proposal; the host sends `SUBMIT` and `CLOSE`. A protocol mismatch, a length mismatch or a malformed header is `-EPROTO`. `ZORN_DESKTOP_BATCH_BUDGET` (bytes per `events` call, default 64 KiB) and `ZORN_DESKTOP_SUBMIT_BUDGET` (bytes per proposal, default 256 KiB) are capped at 1 MiB; a malformed or zero value keeps the default, and the socket send buffer holds one maximum proposal. Payload bytes are opaque to Zorn: the anchor validates the shared contract schema, for example Sturm's `world.events` and `scene.submit`. The desktop provider reproduces the window provider's separation from the cell stack; handles use the existing resource lifetime, trial and rollback rules, and a completed proposal is an external effect that rollback cannot retract.

**Admission (§2.3).** (1–2) The provider owns bounded buffers and one nonblocking descriptor; no cell pointer or escaping borrow survives a call and the cell never waits. (3) Existing `Bytes`, handle and import signatures keep their IR and Live Schema representations; the private packet format is not part of the cell ABI. (4) Every effect passes through the `desktop` capability and the managed grant, and the anchor is a separate trusted process. (5) Exact counts, `EAGAIN`, `ENOSPC`, `ESTALE`, `EPIPE` and `EPROTO` distinguish backpressure, refusal, staleness and loss. (6) Every call yields a value or a negative errno on all Linux and non-Linux targets. (7) The provider is the only nondeterminism; cell state holds no descriptor and a restored cell reopens.

### 10.7 Unscheduled Language & Authoring Ideas

Rough or unscheduled language design ideas belong in this section rather than as open tickets in `.tickets/` (so `.tickets/` contains only concrete, immediately implementable work). Each idea below must pass the §2.3 Feature Admission Rubric before being turned into concrete implementation tickets.

- **Compile-time function execution (formerly `tk-3cd2e8`):** Run ordinary, pure, type-checked `zorn` functions during compilation so loops, data types, and libraries are shared between build-time asset/table parsing and runtime execution (and optionally to drive builds or help derive migration mappings that are still checked by the ordinary patch verifier). Acceptance target when admitted: run the exact same pure game-level table parser at build time and runtime; produce identical bytes, canonical IR, and game state across two checkout locations; invalidate only the affected result when a declared input changes; enforce deterministic instruction/memory bounds with source-located diagnostics pointing to the call site and input.
- **Compile-time typed field reflection (formerly `tk-41e2a7`):** Expose a direct compile-time interface to inspect a declared struct's fields, names, and types (reusing the checked declarations that already feed `compiler/crates/zorn-codegen-c/src/types.rs` under §6) without parsing source text or external manifests. Acceptance target when admitted: derive a typed game settings editor from a public struct nested in a named library; adding, renaming, or retyping a field updates bindings deterministically under normal visibility and borrow rules; unsupported `Owned` fields emit source-located diagnostics; packed source and hashes remain identical across checkout locations.
- **Source-provenance view for generated declarations (formerly `tk-3cf5ae`):** Provide a read-only structured view over existing A68 command dispatchers and A73 element-specialized libraries showing, for any generated declaration, its originating item, instantiation, inferred capabilities, and affected declarations before a live edit. Acceptance target when admitted: project-relative source locations with stable ordering kept strictly outside canonical IR and schema hashes, verified by golden fixtures across handler renames and checkout relocations.
- **Fewer safepoint and stack checks on bounded code (left over from `tk-436a5b`):** §7.4 currently requires a poll before every `[e; N]` fill chunk and at every function entry, and a stack check in every checked activation. The code generator already lets a function's entry poll cover a counted loop or a small literal fill that comes right after it, and it inlines small non-recursive scalar helpers with their checks intact. Going further needs an amendment for each of two relaxations. (a) Treat consecutive literal fills whose combined element count is at most K = 4096 as one chunk with one poll. This keeps the bound on work between polls but changes the per-fill wording. (b) Drop the entry poll and stack check of a helper with no calls and no loops once it is inlined into a checked caller. This is unsound today: a host service that returns (for example `bytes_grow`) may lower `ctx->stack_limit` after the caller's check, and `compiler/crates/zorn-codegen-c/tests/safepoint_coalesce.rs` pins that case. It needs a host contract that keeps `stack_limit` fixed during a guarded call, or a recheck after each host import. Acceptance target when admitted: steady-state `bench/programs/calls.zorn` and `bench/cross-language/queens.zorn` measured on a pinned idle CPU, with the existing poll-boundary and stack-overflow probes still passing at -O0 and -O2 under gcc and clang.
- **GPU shading for 3D workloads:** The 3D sandbox (`examples/sandbox/`) renders on the CPU in Zorn. There a shading function is an ordinary function, and a patch recompiles and swaps it while the scene runs. A later backend could run such functions on a GPU through a capability, with the same live replacement. Before tickets, §2.3 needs answers for four points. Determinism (rubric 7): GPU arithmetic differs across drivers and hardware. Defined behavior (rubric 6): every shading operation must yield a value or a synchronous trap on all targets. Effects (rubric 4): the GPU is reached only through a declared capability. No untyped shader text: shader source is never passed as a string (§2.2).

### 10.8 Linux live authoring with source and frame selections (A86)

A Grid Runner author can use the live `ir_hash` to find `draw`, inspect its callers and read its canonical declaration without fetching the whole program. If an opted-in renderer can attribute the fill of the visible player, the frame query identifies the player's stored value, a shared material or asset revision, or the producing function as the scope of the proposed color change. The current [Grid Runner](examples/grid-runner/) sends raw pixels through §10.6.17 and therefore yields `unsupported_renderer` for visual queries until a provider supplies the required evidence. [Executable contract vectors](tests/projects/live-navigation-contract/) exercise the projections, ambiguity and stale edit cases with recorded synthetic observations.

**Admission (§2.3).** (1–2) Navigation adds no cell state, GC, escaping borrow or update point. Observations hold bounded copies outside cell state. (3) IR and Live Schema IDL remain the source of static definitions and layouts. Location maps and optional evidence are projections (§§3, 6). (4) Visual input is limited to explicitly opted-in, authorized application frames through the existing capability/provider boundary. There is no ambient capture, mandatory instrumentation or new core runtime library. Mutation retains the existing host verifier, caps and approval gates. (5) Exact selections, bounded results and structured stale, unsupported, ambiguous and empty outcomes tell authors whether there is an edit target. (6) Queries return defined values or structured refusals without executing cell code. (7) Frame observations are external, ephemeral evidence, excluded from checkpoint and replay state. Replaying a query requires the same program and recorded observation. Verified edits retain the existing lineage and deterministic cell semantics.

### 10.9 Comparative performance: one case at a time

This is an owner decision of 2026-12-09. A comparative benchmark measures Zorn against C, C++, Rust or another language on the same program. These benchmarks are worked one case at a time, and only the current focus case has an open ticket. It stays the focus until it runs within noise of C with GCC and with Clang, or until the owner accepts the remaining gap as the measured price of a language guarantee. Only then is the next case ticketed, normally the first entry of the queue below. A finding about another case goes into this section, not into a new ticket. Benchmarks of Zorn's own operations are not affected and are ticketed as usual: patch and live-edit latency, migration, checkpoints, guard cost and compiler scaling.

**Profile Clang first.** Clang reached parity with its C control on Sieve and benefited more from the recent FFT and fixed-array changes. Start with the checked Clang hot loop when selecting an optimization. Keep GCC as a correctness and performance regression check: [Jacobi](.tickets/tk-7756e6.md) took 0.209 ns per interior update with GCC and 0.230 with Clang. Compare each backend with its own C control. This is a profiling priority, not a change to the default compiler or the focus exit rule.

**Current focus: [source lexer over 32 KiB](.tickets/tk-ddde89.md).** Compare [`run_lex`](bench/cross-language/regex_lexer/workload.zorn) with the hand-written C17 lexer on identical generated source. Unlike CRC32's fixed-count scan, token boundaries depend on the input. Profile the identifier and number loops first: does `pos < n` already eliminate the bounds check on the following byte load? Preserve token kinds, spans, error offsets and safepoints.

**Completed focus: [IEEE CRC32 over 64 KiB](.tickets/tk-5cfaea.md).** The owner accepted the unchanged compiler: median checked/C time was 1.009× with Clang and 0.863× with GCC. Snapshotting the immutable `Bytes` header and exposing the source bound to the C optimizer did not improve Clang and slowed GCC. Only the [checked benchmark](bench/steady/cases/crc32.py) shipped (`3fabfba456`).

**Completed focus: [AWFY Sieve at 5,000 flags](.tickets/tk-9a1782.md).** At `e25a9ff9a9`, checked time fell from 9,679 to 6,171 ns/step with Clang (1.008× C) and from 8,552 to 7,235 ns/step with GCC (1.447× C). The owner accepted the remaining GCC gap and moved on; only Clang reached parity within noise.

**Completed focus: [steady `arrays`](.tickets/tk-d31aad.md).** Both backends already removed the masked bounds check. Forwarding the previous fixed-array element in short Clang loops instead reduced checked time from 467 to 271 µs per step (`c364608bc1`; Zorn/C 1.097 to 0.638). The GCC binary was byte-identical. An independent prefix CRC32 scan confirmed the Clang improvement.

**Completed focus: 64-point radix-2 FFT.** The owner accepted the remaining measured gap and moved on after `cbdb2d1136`. The compiler can now prove bounds once for a counted loop that repeatedly indexes the same sequence and reuse sequence headers that the enclosing loop cannot change. If the proof fails, it runs the original checked loop. The FFT source, floating-point operation order, trap behavior and safepoints are unchanged.

| Backend | Before (ns/FFT) | After (ns/FFT) | Before: Zorn/C | After: Zorn/C |
|---|---:|---:|---:|---:|
| Clang 23.1.5 | 889.3 | 677.3 | 1.801 | 1.373 |
| GCC 16.2.1 | 727.2 | 708.7 | 1.469 | 1.437 |

These are medians from 48 interleaved before/after rounds per backend on one Intel Core Ultra 7 255H core, pinned but not frequency-locked. Clang time fell in all 48 pairs (median paired reduction 23.5%); GCC time fell in 43 (2.6%). The median paired change of each native C control was below 0.1%. Each sample checked all 8,192 transforms against the direct DFT and Parseval energy. A separate four-neighbor stencil also improved on both backends. This is a compiler improvement, not C parity or a reason to change the default backend.

Run the [short comparison](bench/README.md#short-loop-one-checked-case-against-c) with `bench/docker/run.sh focus --cpu "$CPU" -- fft`. [tk-c64cba](.tickets/tk-c64cba.md) records the qualification protocol, revisions, checksums and raw pairs.

**Completed focus.** The owner accepted the unchanged compiler for [32×32 Jacobi](.tickets/tk-7756e6.md). Over 200 steps, the median Zorn/C ratios were 0.663 with GCC and 1.026 with Clang. Neither moving buffer selection outside the row loop nor pairing inner iterations met the advance rule. The checked benchmark stays; neither compiler change shipped.

**Completed focus.** The owner accepted [`gemm-ikj` at n = 64](.tickets/tk-901423.md) at `501b47c8be`. Proving the whole loop nest once brought the median Zorn/C ratio from 1.227 to 1.007 with GCC and from 1.174 to 0.911 with Clang. Clang passed the advance rule; GCC's before/after ranges overlapped. This was an explicit acceptance of the measured result, not a change to the rule for future cases.

**Queue.** These tickets were open on 2026-12-09 and were cancelled so that only the focus case remains. Their records keep the reproducer and the acceptance loop. Reopen the next one with `agenticket reopen` when the focus is done. The proposed order puts cases with the focus mechanism first, then other indexed loops, calls, arena handles and runtime services.

| Ticket | Case | Cost it targets |
|---|---|---|
| tk-3d41c0 | wire protobuf decode | Bounds-checked cursor reads |
| tk-643dc9 | stream HTTP parse | Byte checks |
| tk-695784 | sort radix | Bucket-index checks |
| tk-7e502e | graph BFS | Queue and adjacency accesses |
| tk-eeeca0 | columnar group-by | Seq column access |
| tk-177c05 | bytes SHA-256 | Rotate and integer idioms |
| tk-8d631b | audio block | Fixed-point DSP arithmetic |
| tk-e67ce7 | steady `calls` tree and depth | Recursive calls and deep call chains |
| tk-e963d3 | steady `calls` | Unsigned subtractions in recursion |
| tk-7579ba | game alpha-beta | Checked operations in search |
| tk-0ca707 | btree lookup | Arena-node field access |
| tk-a70177 | ecs tick | Arena-handle iteration |
| tk-52455d | vm dispatch | Payload-enum match lowering |
| tk-f93307 | steady seq-append | Owned Seq growth and reclamation |
| tk-3b3648 | JSON document | Seq growth while building a document |
| tk-0aca4e | bytes LZ4 | Bytes append and growth |
| tk-7c50a0 | stream UTF-8 words | Runtime text operations |
| tk-867c8b | hashmap lookups | String-key comparison |
| tk-94071f | sysio pipe read | Runtime overhead on pipe reads |
| tk-454233 | word_count CLI | Runtime overhead of the shipped invocation |
| tk-306d5a | startup to first output | Verified runtime startup |
| tk-8bd53a | coverage map | Pick an uncovered hot path |
| tk-fc92bc | C-parity tour | A shared hot path from the tour |

**Not yet ticketed.** These comparisons are built or measured but have no ticket. They come after the queue, unless a focus result makes one urgent.
- physics Barnes-Hut: 2.68x C with GCC and 1.81x with Clang (2026-12-09, after fc0887c). Its time goes into the recursive `force` function: calls, arena handles and `zorn_sqrt_f64` through the import table.
- steady `matrix`: 1.73x C with GCC (2026-12-09, after fc0887c). It uses fixed arrays, which the proved path does not cover. Its floating-point reduction is not vectorized in either language.
- AWFY: Bounce, CD, DeltaBlue, Havlak, Json, List, Mandelbrot, NBody, Permute, Richards, Storage, Towers.
- Benchmarks Game: fannkuch-redux, spectral-norm, binary-trees, fasta, revcomp.
- Other cases without a ticket:
  - kernels: Queens;
  - numeric: rasterizer;
  - sort: quicksort, mergesort, heapsort, binary search;
  - graph: Dijkstra, A*, topological sort;
  - game: MCTS, Game of Life;
  - columnar: filter, hash join;
  - vm: AST evaluator;
  - wire: MessagePack, CBOR, WebSocket framing;
  - bytes: FNV-1a;
  - btree: WAL recovery;
  - regex: NFA and DFA;
  - structured parsers: TOML, YAML subset, XML, S-expressions;
  - text: substring search, CSV and log parsing;
  - HTTP server load, memory footprint, binary size and compile time, Linux applications.

**Done.** These tickets from earlier comparative work are closed. Each result is the one recorded in the ticket at the time.

| Ticket | Change | Recorded result |
|---|---|---|
| tk-55ee78 | Proved sequence-loop chunks run without checks in `restrict` helpers | gemm-ikj 5.57x → 1.20x C (GCC), 7.72x → 1.32x (Clang); jacobi 2.38x → 1.04x (GCC), 3.25x → 0.95x (Clang) |
| tk-ecb580 | Native domain growth of owned Strings | 256 KiB ASCII 167 → 100 µs (C++ 141 µs); Bytes LZ4 734 → 477 µs |
| tk-aaa64e | Skip proven ASCII words in strict UTF-8 validation | 256 KiB valid ASCII 214 → 170 µs; range normalized to C++ [1.346, 1.556] → [1.145, 1.275] |
| tk-d35040 | textmap `remove()` in amortized O(1) | maps suite: 204 ms for 12,000 cycles, 381 ms for 24,000 |
| tk-3dee1c | Strip-mine bounded non-unit-stride while loops | Clang regressions on Mandelbrot and Sieve diagnosed |
| tk-b8d307 | Attribute the Sieve, Queens and Mandelbrot gaps | Integrated in b084d39 |
| tk-436a5b | Remove redundant polls in array-repeat initializers, coalesce leaf-helper checks | Remainder in §10.7 |
| tk-d3cabe | Byte-fill lowering for constant ranges of 16 to 4096 iterations | One safepoint before each such fill |
| tk-3c9d49 | Clang overflow-check cost in `arith` | Clang 1.63x → 1.43x C, GCC 1.08x → 1.04x |
| tk-06326c | Elide repeated arena generation checks, hoist bounds checks | particles: GCC 1.11x, Clang 2.70x C |
| tk-581455 | Attribute the Clang particle-handle cost | Traced to arena traversal and dynamic addressing |
| tk-6d7506 | Strip-mined back-edge polls in counted loops (A35) | matrix 1.36x / 0.91x C (GCC / Clang) at the time |
| tk-c3bac3 | Cheaper function-entry and overflow checks | Header only; generated code unchanged |
| tk-766da5 | Budget for the recursive calls benchmark | Documented as a measured v0.1 exception; traps unchanged |

Tools: [tk-6bbc67](.tickets/tk-6bbc67.md) and [tk-c08607](.tickets/tk-c08607.md) built the focus loop, which times one checked case against matched C in seconds. [tk-51a8fd](.tickets/tk-51a8fd.md) built the `gemm-ikj` case.

## 11. Amendment Log (Revision 2)

Revision 1 was the initial canon. Revision 2 changed the following. *Verified* means the mechanism or failure was reproduced in a throwaway C experiment with gcc 16 and clang 23 before being written down.

| # | Change | Why |
|---|--------|-----|
| A1 | **Removed the `update_point` statement**; update points exist only between entry invocations (§4.4). | Any function that can reach the statement holds the state borrow, directly or through its callers, so the quiescence rule was unsatisfiable; and swapping under live frames needs control-flow migration, which was never designed. |
| A2 | **Language-defined traps instead of hardware faults** (§4.8, §7.4). | The original relied on `SIGFPE` / `SIGSEGV`. Integer division by zero does not trap on ARM64 or RISC-V; signed overflow, oversized shifts, and out-of-range float casts are C undefined behavior. *Verified* (the checked helpers, warning-free under gcc and clang, clean under ASan/UBSan). |
| A3 | **Safepoint polls + cooperative deadline; signals demoted to a tainted backstop** (§7.4). | The original interrupted hung code with `SIGALRM` + `siglongjmp`. Leaving a handler that interrupted `malloc` or native code is undefined and corrupts the host; it also has no bare-metal equivalent. *Verified* (cooperative path, alt-stack backstop, repeated recovery, under ASan/UBSan). |
| A4 | **Three explicit fault tiers and the parked state** (§7.4–7.5). | Faults after probation were undefined: the process would die and a hung cell could never be patched. |
| A5 | **`extern` restricted to the platform manifest; imports through a host table; no ambient authority** (§4.3, §8.5, principle 9). | A patch could declare any C symbol under any capability name (`system` under `clock`), which made the capability system decorative. |
| A6 | **Stated trust model + supervisor target** (§8.5). | The host loaded any `.so` from any socket client, so "static safety before execution" held only if the client was honest. |
| A7 | **Patches anchored to `base #ir_hash`** (§4.3, §5.6, §7.3). | Only the state type hash was checked, so two agents patching the same cell silently overwrote each other's code. |
| A8 | **Complete grammar and semantics** (§4.5, §4.7): expressions, precedence, literals, enum values, `match`, `for`, `break` / `continue`, `assert`, compound assignment, call-site modes, `move`, built-ins. | The original grammar never defined `expr`; `Option` values could not be consumed, enums could not be inspected, arenas could not be iterated. Parallel tickets would have diverged. |
| A9 | **Arena access redesigned** (§4.7, §5.4): `a[h]` places, `arena_get` copies out, elements are `Copy`. | `arena_get` was specified to return a borrow, which the second-class rules forbid. |
| A10 | **Migration derivation, `..old`, element migration, read-only `old`** (§4.9). | The E2E ticket required migrating arena elements, which v0.1 could not express. `move`-style migration destroyed the old state, forcing a full copy for rollback anyway; a read-only view gives rollback by construction at the same cost. *Verified* (slot-preserving arena migration). |
| A11 | **Rollback split into `code` and `snapshot` modes; snapshot retention separated from code retention** (§7.6). | "Rollback" restored a pre-patch state snapshot, silently discarding everything since. Eight deep snapshots also cost 8× the state size. |
| A12 | **Durable generation store, checkpoints, lineage replay** (§7.8, principle 10). | Every live patch and all state were lost on process exit. |
| A13 | **Typed `eval` / `exec` / `call`** (§8.6). | Live evaluation — the other half of the Lisp experience — was missing entirely. |
| A14 | **Process carries its IR and canonical source; comments are preserved** (§3, §6, §8.2). | `verify` needed the live IR, which neither the ABI nor the protocol provided; comments (intent) were dropped. |
| A15 | **Reflection tables replace generated serializer and clone functions; addressable, paginated `state`; normative JSON encoding** (§6, §7.1, §8.2, §8.7). | A whole-state dump into a fixed buffer cannot serve large states or agent context limits; `NaN` produced invalid JSON. *Verified* (table-driven dump). |
| A16 | **Context-passing ABI, allocation domains, memory quotas** (§7.1, §7.7). | Needed for leak-free recovery without unwinding, for several cells per process, and for the freestanding path. |
| A17 | **Code loading rules** (§7.9). | `dlopen` returned stale code for a reused path, and rewriting a loaded `.so` killed the process. *Verified* (both). |
| A18 | **Generated-code contract and warning policy** (§6). | `-Werror` rejected valid programs: the canonical `counter.step` has an unused parameter. Six further warning classes depend on the user's program, and `-Wpedantic` rejects the embedded IR string. *Verified.* Also: `_Noreturn` on function-pointer members is invalid C; the address-of-local stack check is wrong under ASan. *Verified.* |
| A19 | **Hashing made well-defined**: canonical JSON, SHA-256 only, `Handle<T>` hashed by name, shallow function hashes (§3). | The original `type_hash` was circular for self-referential handle types, the common case for trees and graphs. |
| A20 | **Principles 8–10, rubric questions 6–7, extended non-goals** (§2). | To make A2, A5, and A12 binding on future features. |
| A21 | **Cell members and patch items share one syntax (`;`-terminated)** (§4.5). | Copying an invariant between a cell and a patch produced a syntax error. |
| A22 | **Roadmap extended with the supervisor, multi-cell constraints, resource handles, and replay** (§10). | The path from the prototype to an agentic operating system was not laid out. |
| A23 | **Corrections from an independent consistency audit of revision 2**: nested-call exclusivity and late resolution of borrowed places (§4.7, §5.3); function entry is a safepoint (§7.4); a repair `migrate` for a nested type is always reached (§4.9); explicit signal-mask restore after a tier-2 landing (§7.4); post-trap reclamation (§7.7); store layout per lineage edge (§7.8); per-method parameters, results, and error codes (§8.2); host command line (§8.3); `exec` results and the `call` rules (§8.6); `pause` / `tick` (§7.5); the diagnostic code registry (§8.4); injective name mangling and the bitwise and truncation helpers (§6, §7.1). | A call nested in an argument could free or reallocate a place the enclosing call had borrowed. Loop-free branching recursion never reached a safepoint. A same-hash root type made the derivation skip nested repair blocks. The remaining items were contradictions or gaps that parallel implementers would have resolved differently. |
| A24 | Check moves against pending borrowed arguments (§5.3) and check the migration source hash for every migration (§7.3). | Late place resolution must still find an owned, live binding. Same-schema repair invokes the same native migration hook as layout conversion. |
| A25 | Define explicit invariant-list removal in patches (§4.3–4.5). | Omitting invariants inherits the list, which made removal of the final invariant by `apply` impossible. |
| A26 | Scope handle preservation to the migrated arena (§4.9) and external effects to provider semantics (§7.3). | A fresh arena has its own slot history. Restoring memory cannot retract a published log line. |
| A27 | Require zero probation ticks for a code-only swap without a snapshot (§7.3) and atomic cancellation of timed-out queued requests (§8.2). | A failed patch could otherwise leave mutations visible, and retrying an `exec` after a busy reply could apply it twice. |
| A28 | Bound checked native frames and native calls separately; reserve both frames of an entry transition on the actual cell stack (§§5.1, 6, 7.1, 7.4). | A callee-entry comparison alone is too late to protect its prologue. The guarded-thread experiment in [tk-db5d5d](.tickets/tk-db5d5d.md) measures the compiler-dependent difference and exercises synchronous recovery; the per-build bounds, not the measurements, establish safety. |
| A29 | Separate program, binary artifact and committed occurrence; make the synced journal authoritative and anchor non-replayable state changes (§§7.3, 7.6–7.8, 8.2). | Repair bodies are absent from `ir_hash`; two P→P repairs and cross-schema snapshot rollback cannot be recovered by looking up a hash pair. |
| A30 | Specify the pointer-free `ZRSTATE1` checkpoint and validate before running cell code (§§7.7–7.8). | Native arena addresses, padding and inactive bytes are not values. Generations and free-list order are: omitting them changes which handles work after restart. A checksum alone cannot establish either structure or safe allocation sizes. |
| A31 | Quarantine structurally invalid live state after a tier-2 signal (§§7.4–7.5, 8.2, 8.4). | An invariant check or repair may itself access damaged arena metadata. Recovery must replace the state rather than execute on it. |
| A32 | Specify the existing `ping.queued` result field (§8.2). | Clients and tests can observe a request waiting for an update point without guessing from elapsed time. |
| A33 | Specify full-source `apply` options and require an explicit base choice (§8.3). | Reusing an old full source against a newer generation can undo another edit. Never infer consent from an omitted hash; even an explicit `--assume-current` submission is anchored to the generation it fetched. |
| A34 | Define decimal float spelling and float-to-int endpoints (§§4.5, 4.8); use the arena high watermark for `handles` and JSON `slots` (§§4.7, 8.7). Clarify paused shutdown, unit state-hash gates and native trap names (§§8.2, 8.4). | Readers and conformance tests need one answer at numeric boundaries, regardless of spare arena capacity, and stable names for failures already reported by the host. |
| A35 | Strip-mine safepoint polls in counted loops with K = 4096; moved from the v0.3 roadmap to v0.1 (§§2, 4.8, 7.4, 10). | A poll on every back-edge of a tight counted loop blocked unrolling and vectorization (`matrix` at 2.0–2.6x of C). The bound on the work between two polls stays finite (K times one function body), which is all that deadlines and `interrupt` rely on; where in a loop they stop it was never observable. A short constant loop without a back-edge poll keeps the plain loop shape, because a nested chunk loop made gcc lose store-to-load forwarding in `arrays` (1.6x slower). |
| A36 | Specify bounded canonical trap text (§§4.8, 8.2), checker boundary cases (§§4.2–4.3, 5.1–5.3), probation and live recovery order (§§4.6, 7.2–7.8), and wire and paging bounds (§§8.2, 8.7). | The second v0.1 audit found these contracts only in tests and ticket logs. In particular, checkpoint fallback replaces state at the live tick; snapshot rollback restores the snapshot tick. |
| A37 | Record the active invariant in the existing ABI 1 context scratch slot (§§7.1, 8.2). | A helper's trap expression does not identify which invariant called it. Preserve both the invariant and the original trap location. |
| A38 | Admit verified state repairs in `apply --migrate` without a source change (§8.3). | The same repair works through `patch` and `apply`; neither requires a change to program identity. |
| A39 | Define the representability limit of full-source `apply` (§§3, 4.5, 8.3–8.4). | Valid source edits outside the patch grammar need an actionable diagnostic, not silent loss of intent or an internal compiler error. |
| A40 | Specify the existing contextual `f32` literal presentation in `ir.json` (§3). | The canonical source must survive contextual rounding. The program hash identifies the spelling an agent saw; the function body hash still identifies the typed value. |
| A41 | `--snapshots N` counts retained snapshots, not commits; a commit without a snapshot leaves a gap and evicts nothing (§§7.5–7.6). | `N` is a memory budget (A11). Evicting an older snapshot when a commit adds none saves nothing under that budget but removes the only state recovery point. An on-fault restore is such a commit, so a repeated fault could no longer recover. Explicit snapshot rollback still never skips a target without a snapshot. |
| A42 | A handle retargets when this patch derives its element conversion, not only when a `migrate` block names it (§4.9 rule 3). | Composite elements migrated structurally while handles to the same element were rejected: an `Arena<Option<Particle>>` converted, but its `Handle<Option<Particle>>` fields did not. Handles copy bits, so admitting the already-derivable map changes no root conversion and never runs element code. |
| A43 | Specify the postconditions of a failed manual `tick`: error codes including `E_INVARIANT_VIOLATION`, `ticks_run`, the live tick, kept writes and the parked status; exit 4 is not "unchanged" for `tick` (§§7.5, 8.2, 8.3). | §8.3 described every exit 4 as leaving the process unchanged and §8.2 omitted the invariant error, so an agent could treat a faulted batch as transactional and repeat steps that had already run. |
| A44 | Deliver log lines at the guarded activation boundary: bounded per-thread staging, delivery after every activation on every outcome, a gap-free prefix plus one loss line (§§7.3, 8.5). | Revision 2 said the log imports write immediately, but a sink call on the cell stack has no native stack bound (A28). Staging without an order rule could deliver a later short line after a lost long one, so the loss report could not be placed. Restoring state still never retracts a delivered line (A26). |
| A45 | Admit **one supervised cell** for v0.2 (§§8.5.1, 10); separate versioned implementation work from unversioned sketches. | Ten unrelated sketches shared a release label despite having no admitted design. The v0.1 audit proves a trusted host path, not an authority boundary or a desktop. The measured compiler cost is not evidence that a cache would hit on new edits. |
| A46 | Source-only managed protocol; distinct OS authority, private host channel, isolated trusted builds and exact operator approval (§8.5.1). | A socket mode or token is not isolation from an arbitrary same-UID program; exposing native units or inheriting a control descriptor would bypass a source-only patch endpoint. |
| A47 | Bind managed proposals to the store commit as well as `ir_hash`; reconcile receipts against the existing committed transition before answering or retrying (§§7.8, 8.5.1). | A same-source repair can change state twice. A lost reply or a crash between two journals is not evidence that a patch failed. |
| A48 | Distinguish a known managed refusal from an unconfirmed mutation; correlate proposal uncertainty by ID and validate the acknowledged transition on restore (§8.5.1). No change to either journal format. | A host or ledger can commit before confirmation is lost. Reporting “busy” could induce a second update; journal counters can also match across different same-IR repairs. |
| A49 | Reject U+0000 in verbatim comments, including imported IR trivia (§4.5); retain `\0` in string values. No ABI or IR format change. | ABI 1 carries canonical source as a C string. An embedded zero in a comment truncated the source seen by the next agent without changing the program it ran. |
| A50 | Admit an explicit, local multi-file project and its projection onto the existing canonical program (§§3, 10.1). | The implementation accepts a single program AST today. Authors can split a real application without putting workspace paths in its identity, changing ABI 1, or granting a server access to their files. |
| A51 | Admit offline exact-base source patch derivation; retain the managed commit/hash pair and operator approval (§§8.3, 8.5.1, 10.1). Reclassify the native-backend, latency and kernel milestones as gated research (§10.2). | Standalone `apply` already knows how to represent an edit, but requires a trusted live target. The restricted agent needs patch *text*, not that authority. Measurements justify investigating the build path, not promising a replacement backend or deadline. |
| A52 | Correct the standalone content-hash concurrency guarantee (§8.3); refuse authoring outputs that alias input files (§10.1) and report failed stdout writes. | An identical hash does not identify a store commit. A successful command must not destroy the source it just read or claim to have delivered an artifact to a full device. |
| A53 | Admit fixed-array `.len` on places and expected-type repeat `[e; _]`, with old/new layout separation and an additive canonical expression node (§10.3). | The v0.3 FIFO needed five edits and a duplicated old modulus for one capacity. Reading the declared shape solves that observed problem without a constant evaluator, layout/ABI change or new authority. |
| A54 | Admit the local exact-base managed handoff (§10.4); require a pristine workspace check in the manual flow (§10.1). | Comparing a diff base with the same saved source does not establish what the author edited. Preserve both the source revision and exact commit without introducing another live update API. |
| A55 | Clarify that generated repeat fills obey the existing counted-loop safepoint bound (§7.4). | A repeat with more than 4096 elements must not defer an interrupt until its last store. No ABI or new trap. |
| A56 | Require unique decoded object names for typed `call` inputs (§8.7). | Choosing the last duplicate silently gives an entry a different value. Existing `E_CALL_ARG` rejects the ambiguity before dispatch. |
| A57 | Clarify the verified-to-submitted handoff and read-only receipt lookup (§10.4). | A project can change between CLI invocations; even matching candidate hashes do not identify a same-source repair. Reconciliation must not unintentionally dispatch an unseen proposal. |
| A58 | Admit disk-backed guest cold-restart qualification only (§10.5). | The published process-restart tests retain a tmpfs; they cannot establish recovery after loss of the guest kernel. No durability or platform guarantee is widened before the gate passes. |
| A59 | Set the 1.0 product and active queue to a general-purpose, live-editable Linux language (§§1, 2.3, 10.6). Admit the application outcomes, short local program form, library and optional provider work, comparison and performance gates (comparison requirement superseded by A60). | v0.6 qualified managed disk recovery while a local program still lacked storable text, file access and network I/O. Application capability now determines release order. |
| A60 | Define Linux 1.0 by the applications people can build and change while running (§§1, 10.6). Evaluate performance on those applications and retain verified metaprogramming and interactive recovery for concrete authoring needs. | A59 turned an example of application reach into a requirement to reproduce another language’s facilities. The CLI, game and server exercise reusable user-space capabilities directly. |
| A61 | Admit the main block, the `println` built-in, the `stdout` capability, run-once programs and the host output descriptor (§§4.5, 4.7, 8.3, 8.4, 8.5, 10.6.1). | The first 1.0 workload is a one-line program. It needs a short program form, console output with an explicit grant and a defined output channel that does not mix with the CLI's JSON envelope, while existing cells keep their lifecycle. |
| A62 | Admit `Bytes`, an owned growable byte buffer: the built-ins `bytes_new`, `bytes_push`, `bytes_len`, `bytes_get`, `bytes_set` and `bytes_clear`, layout kind `bytes`, reflection kind `ZORN_K_BYTES`, three host services appended to `zorn_host_api_t`, the JSON encoding `{"len", "hex"}` and the ZRSTATE1 byte-buffer encoding (§§4.1, 4.7, 4.8, 7.1, 7.7, 7.8, 8.7, 10.6.2). | Command-line tools, servers and games store and migrate binary data in live state, and strings, streams and sequences build on a byte buffer. A fixed array cannot grow and an arena addresses elements by handle. Appending the services keeps existing bundles and hosts valid. |
| A63 | Admit data-carrying enum variants: declaration, construction, payload patterns, owned payload moves, tag/union layout and hash, the additive reflection kind, JSON, checkpoint and derived migration by variant name (§§4.1, 4.5, 4.7, 4.9, 7.1, 7.8, 8.4, 8.7, 10.6.3). | Parsers, I/O results and job states need a typed success or error value. Sentinel fields and parallel enums let a program read a payload that does not belong to the active case, and a live migration could not see which case was stored. |
| A64 | Admit the interactive session `zorn repl`: one attached process, one command per line over the existing `eval`, `exec`, `call`, `state`, `source`, `apply` and control commands, an exact base carried between edits, and one session envelope in JSON mode (§§8.3, 8.6.1). | The interactive programming workload of §10.6 inspects, evaluates, edits and recovers from a failed edit in one terminal session. Separate invocations made the author carry the target and the edited base by hand, which invites an edit against a stale program. |
| A65 | Admit binary standard streams for run-once tools: borrowed `Bytes` windows, signed transfer results, `stdin` and `stderr` capabilities, and separate program/error descriptors in the launcher (§§4.3, 8.4–8.5, 10.6.4). | A pipe filter must distinguish EOF, short I/O and a failed descriptor without losing bytes, trapping on a closed pipe or corrupting CLI JSON. |
| A66 | Admit program arguments and the exit status of run-once programs: the built-ins `arg_count`, `arg` and `exit`, the `args` capability with the imports `zorn_arg_count`, `zorn_arg_len` and `zorn_arg_byte`, the diagnostic `E_EXIT_OUTSIDE_MAIN`, the host flag `--arg`, `zorn run TARGET -- ARG...`, and the `u8` exit-status state of a run-once program in place of A61's `bool` placeholder (§§4.7, 8.3–8.5, 10.6.1, 10.6.5). | A command-line tool needs the words it was started with, including spaces, empty and non-UTF-8 arguments, and must report success or failure to a shell. A run-once program always exited 0, and JSON mode could not tell a program's failure status from a toolchain failure. |
| A67 | Admit named libraries and one-level modules: manifest format `zorn.project/v2` with `name` and `libraries`, the contextual `import` and `pub` declarations, module-qualified names `module::item` in canonical source, IR field `public`, composition, visibility and module name mangling, and the diagnostics `E_IMPORT_MISSING`, `E_IMPORT_CYCLE`, `E_MODULE_ITEM` and `E_PRIVATE_ITEM` (§§4.5, 6, 8.4, 10.1, 10.6.6). | The everyday tools workload of §10.6 builds and reuses local libraries across projects. A v0.3 project could only append files into one namespace, so two helpers with the same name collided and every program had to copy shared code. Copying each library into the IR by content keeps one content-addressed program per cell and needs no linker, registry or runtime change. |
| A68 | Admit an opt-in derived command dispatcher for named libraries (§10.6.7). | A CLI can add a command by adding its public handler alone, without a second registration list or compile-time execution. |
| A69 | Admit `Seq<T>` and the five pure operations in §§4.7 and 10.6.8, recursive clone/checkpoint and elementwise migration. | A live job queue can grow and transfer owned records in order without exposing pointers that a reallocation would invalidate. |
| A70 | Admit version requirements in `zorn.project/v3` and offline application packages (§10.6.9). | Two applications can share a local library, refuse an incompatible version, rebuild without the author's checkout and run on another matching Linux installation. No registry, linker or new runtime ABI. |
| A71 | Admit typed, host-owned Linux descriptors, probation/exec ownership transactions, deterministic revocation on checkpoint restore, and the `event` provider (§§4.3, 8.5, 10.6.10). | Code edits must preserve a live kernel resource without saving a raw fd that could name a different object after restart. |
| A72 | Admit closed callable families with explicitly owned captures and a symbolic `dispatch` function body (§10.6.11); register `E_DISPATCH_LIMIT` (§8.4). | A mapper or handler table can keep its callback across a live edit or checkpoint. Forwarding through an exhaustive, statically checked match keeps native addresses out of data and uses the existing capture migration rules. |
| A73 | Admit explicit, single-element library specialization (§10.6.12). | The same sequence algorithm and container source can serve distinct element types across modules without type erasure or duplicated implementations. |
| A74 | Admit a separately linked, bounded Linux PCM sound provider and its nonblocking capability imports (§§8.5, 10.6.13). | A live game needs to generate short effects without blocking the cell stack or adding an audio library to the core runtime. |
| A75 | Admit bounded one-shot readiness watches, monotonic timers and an interruptible wait between cell invocations (§§8.5, 10.6.14). | A Linux server or game must wait for I/O without holding the cell stack or blocking live edits. |
| A76 | Admit nonblocking IPv4 loopback TCP listeners, streams and readiness watches (§§8.5, 10.6.15). | A live Linux service must handle several clients and backpressure without blocking update points or exposing native descriptors. |
| A77 | Admit a separately linked SDL2 window provider and nonblocking window/input imports (§§8.5, 10.6.16). | A live game needs a visible window and keyboard events without display-library calls or blocking waits on the cell stack. |
| A78 | Admit bounded, nonblocking RGBA window frames through the existing window provider (§§8.5, 10.6.17). | A live game must draw application-generated pixels without retaining a borrow or calling display libraries on a cell stack. |
| A79 | Admit `String`, owned always-well-formed UTF-8 text with the representation and storage rules of `Bytes`: the `string_*` built-ins, `println(in t)`, layout kind `string`, reflection kind `ZORN_K_STRING`, the `{"chars", "text"}` inspection encoding paginated by code points, ZRSTATE1 validation, identity migration and `String` as a library specialization argument (§§4.1, 4.7, 8.7, 10.6.12, 10.6.18). | Everyday tools, servers and games store, join, search and print text. Byte buffers carry no encoding, so every program would re-implement UTF-8 decoding and could store invalid text; code point and byte operations must be distinguished explicitly, and invalid input must arrive as a value rather than a trap. |
| A80 | Add a text-key map library and a set built on it (§10.6.19), using ordinary specialized Zorn types and deterministic probing and traversal. | Word counters and other Linux tools need lookup, deletion and durable iteration without implementing ownership and collision handling themselves. |
| A81 | Admit explicitly rooted, run-once Linux file and directory imports under `files` (§§8.5, 10.6.20). | Command-line tools need binary files and directory operations without silently granting unrestricted paths or allowing filesystem waits to hold a live cell's stack. |
| A82 | Specify bounded HTTP request parsing as an ordinary library and a two-client loopback example (§10.6.21). | A Linux service needs a reusable, unambiguous request boundary and defined failures for fragmented, malformed and oversized input. |
| A83 | Admit explicitly granted standalone child processes through a nonblocking, separately supervised Linux provider (§10.6.22); prohibit this authority on source-only controlled hosts. | A live tool needs arguments, separate pipes and exit status without blocking an update point; native child execution would otherwise bypass the managed trust boundary. |
| A84 | Treat recognized bounded monotone `while` loops as counted loops for safepoints (§7.4), with per-iteration polling for a non-positive stride and for unrecognized forms. | Non-unit-stride loops such as the Sieve marking loop can amortize polling while preserving checked operations and the same 4096-iteration interruption bound. |
| A85 | Apply the run-once launch rules to bundles and shared objects using the privately loaded descriptor (§§8.3, 10.6.1). | A built program must not execute while a detached launch claims to have started a live cell, or be killed merely because its main block takes longer than the ready timeout. |
| A86 | Admit generation-scoped canonical navigation and opt-in frame-to-property lookup with an atomic edit guard (§§3, 6, 8.4, 8.8, 10.8). Freeze the payloads and executable vectors before exposing commands or adding renderer metadata. | A whole-program source response cannot identify the owner of the color seen in a particular frame. Distinct static, asset and live identities let an author choose an edit scope and detect a stale or recycled selection. |
| A87 | Specify negotiated managed wire 3 byte transfers, exact snapshots, bounded private compiler/host exchanges, durable streamed objects and the offline file handoff (§§7.8, 8.2, 8.4, 8.5.1, 10.4). | The whole-source message ceiling limits even a small edit when the base grows. Bounded byte transfers preserve the managed approval and recovery boundary for large programs without changing standalone wire 1, the IR or ABI 1. |
| A88 | Bind package v2 native binaries to their SHA-256 before launch; retain v1 by rebuilding from verified recorded inputs (§10.6.9). | The generated-C bundle hash does not cover the prebuilt binary, so corruption or substitution of the native file previously went undetected. A private verified copy prevents a later package-file replacement from changing what is handed to the host. |
| A89 | Admit resource-limited native RGBA frames and window sizes using the existing window imports (§§2.3, 10.6.16–17). Replace the fixed admission limits with checked representation, backend support and explicit budgets. | A live game or drawing program can use the full drawable resolution while keeping bounded, nonblocking submission, whole-frame presentation and the existing edit and rollback boundary. |
| A90 | Admit compiler-owned reuse of complete semantic checks and native build fragments for exact-base patches (§§3, 5.6, 6, 8.5.1). Qualify against fresh verification and final native gates. | The one-function edit benchmark spends seconds rebuilding a large program. Reuse can avoid work whose inputs are unchanged while preserving canonical output, diagnostics, quiescent migration, capability checks, defined traps and durable lineage. |
| A91 | Expose the static §8.8 queries as `zorn query` for a trusted standalone owner (§§6, 8.3, 8.8.1): a CLI-derived host-incarnation target, a published per-`ir_hash` index served after checksum, digest and span checks without fetching or decoding the IR, byte counts for each request, and workspace locations only for a matching checked program. | A86 froze the payloads but left no entry point. A one-function question on a large program would otherwise transfer and decode the whole IR for every query. Byte counts make a hidden whole-source request visible. |
| A92 | Resolve an observed property to one typed owner and apply the requested scope as a guarded edit (§8.8.2): frontend-declared state bindings, region/color/role selection over renderer evidence, exec preconditions for object lifetime and owner value, scope-checked producer patches, and an optional `base_generation` precondition on `patch`, `eval` and `exec` (§8.2). | A86 specified the guard but no way to reach an edit from "the left sprite's fill". Without one transaction for base, lifetime and value, a recycled object or same-IR repair could receive the edit, and a request for one instance could recolor every user of a shared material. |
| A93 | Serve the static §8.8 queries to a delegated managed agent on its existing stream (§8.8.3): agent `navigation_base` and `navigate` on both public versions, a supervisor-sampled base with a per-launch target, an in-memory index built from hash-checked canonical IR, denial of frame queries, and edits only through exact-base `verify`/`submit`. | A delegated agent could read only the whole `source` reply. A91 needs local operator authority and a host socket the agent must not have. Copying the operator workflow or forwarding host RPC would widen §8.5.1. |
| A94 | Admit resource-based sizes for trusted local projects and offline packages (§§10.1, 10.6.6, 10.6.9). Register `E_INPUT_RESOURCE` (§8.4). | The 8 MiB source, 64 KiB project manifest, 256 member, 64 library and requirement, and 2 MiB package descriptor ceilings reflected prototype reader budgets. Generated sources and shared library graphs can grow without changing the program model. Checked representations, actual resources and optional invocation quotas govern admission. Wire boundaries and canonical identity stay the same. |
| A95 | Rename the language from agentlang to Zorn throughout the specification and tools (§§1–11). `agentlang` becomes `zorn`: the CLI `zorn`, the host `zorn-host`, `zorn_rt.h`, the `ZORN_*` environment variables, the `zorn.*` format identifiers and the `"zorn"` key of IR and type-hash preimages. The abbreviation `al` becomes `zorn`: the `zorn_`/`ZORN_` symbol and macro prefixes, the `zorn-*` crates, `.zorn` sources, the source format `"zorn"`, and `.zornproj`, `.zornbundle`, `.zornpkg`, `.zornstate`, `.zornplatform` and `.zornnav`. The checkpoint magic becomes `ZRSTATE1` and keeps its 8 bytes and layout. | The project owner chose the name. One name in the specification, CLI and diagnostics keeps people and agents from mixing two vocabularies. Semantics are unchanged, so every §2.3 rubric answer stands. No compatibility path: no artifact outside this repository uses the old names. Canonical IR and type hashes change with the preimage key. This supersedes the §10.3 promise that stored v0.3 artifacts and checkpoints stay readable: nothing written before the rename is readable by later tools. The two cross-release controls, the v0.3.0 compatibility runner and the standalone v0.4 extents proof (`make test-array-extents`), are retired. Their qualification records stay in `tests/verification/README.md` and their code at revision `0c1b12c`. Recorded benchmark runs and qualification records keep their measurements and hashes under the new labels; the live-edit evidence archive keeps its bytes. |
| A96 | Add the private wire 3 `source_open {"format":"ir"}` form, pinned to the published commit and transferred under existing budgets, for delegated navigation (§§8.5.1, 8.8.3). The artifact digest must equal the pinned and sampled `ir_hash`; contradictions invalidate the link. | A93's whole-IR read was unavailable on private wire 3 and cannot carry large programs in one frame. This exposes no public method, cell effect, state or authority: it transfers the existing canonical IR at an update point and preserves the same verified index, diagnostics and durable identity (§2.3). |
| A97 | Admit ordered mouse position, relative motion, buttons and wheel events and asynchronous relative-mode requests under the existing `window` capability (§§8.5, 10.6.16–17). | A live 3D program needs camera motion and a click's window position without display-library calls or blocking a cell stack. Explicit mode results and replayed observations preserve the provider and rollback boundary. |
| A98 | Admit a trusted frontend's explicitly opted-in, same-window raw framebuffer observation path with confirmed sequence and pixel digest, bounded depth-tested ID evidence, and exact-base selection (§8.8). | The sandbox's raw `zorn_window_present` only queues pixels; a depth-tested pick needs proof of the particular image actually presented without treating queue consumption or a later frame as evidence. |
| A99 | Extend observation-guided state edits to generation-pinned named slots, declared shared-owner predicates, finite `f32` and recursive optional material values (§8.8.2). | The sandbox stores named entities and optional instance materials with floating-point colors; their edits need the same atomic base, lifetime, owner and old-value checks as array-backed sprites. |
| A100 | Admit run-once file data and metadata synchronization through `files` (§10.6.20). | A write-ahead log can request durable group commits without ambient filesystem authority or blocking a live cell's update point. |
| A101 | Sample the monotonic clock on each `clock` import, preserving the host-published clock for timers and failure fallback (§8.5). | Linux applications and benchmarks can time sub-millisecond work without weakening the native-stack bound or changing the guard's per-activation path. |
| A102 | Admit host-scoped reusable, checked pure call units with `u64`/`i64` inputs, an additive ABI 1 descriptor and standalone prepare/run/release methods (§8.6). | A live sandbox can pick changing coordinates against current state without rebuilding native code for every request, while preserving the verifier, generation and import gates, guarded traps and transient-resource boundary. |
| A103 | Require a generation-stable named-slot producer binding for observation-guided producer patches (§8.8.2); refuse recyclable or unbound selections. | The ordinary patch gate checks generation but cannot atomically revalidate a recyclable object's lifetime or a state-dependent producer. |
| A104 | Bind the exact frame to observation-edit guards and reject unpinned guards (§8.8.2). | Matching selections in different retained presentations cannot prove that the originally located frame is still retained. |
| A105 | Admit guarded point edits from confirmed raw raster winners with multiple roles per object, explicit unknown draw facts and generation-stable raw producer bindings (§§8.8–8.8.2). | A depth-tested sandbox pick can select an override, shared material or producer without inventing draw geometry, sampled color or atomic patch preconditions. |
| A106 | Admit bounded, explicitly attested sandbox submission capture outside rollback, joined only to exact provider confirmations (§2.3). | Frame evidence must preserve the actual submitted ID and material facts without confusing later live state, trial renders or an untrusted renderer with the displayed frame. |
| A107 | Revalidate exact frame, object and owner at the serialized host mutation gate, with an optional authoritative raw-window watermark (§§2.3, 8.2, 8.8.2). | A pre-dispatch lookup cannot prevent an eviction or close from racing the edit, and raw capture can miss accepted submissions. |
| A108 | Refuse raw-window watermark reads and strict frame guards after a native signal taints the host (§2.3). | A signal can interrupt a successful window send before its sequence is recorded; restarting reacquires the external resources without changing cell state, IR or capabilities. |
| A109 | Admit project-owned C sources and system libraries as an explicitly selected standalone platform extension. Project bindings declare `caps [native]`. A generated host-side adapter registers exact signatures and converts supported C ABI arguments; the cell binary still calls through the checked import table. `--allow-native` selects trusted code at build/run, never via a managed request, live patch or stored path. | A Zorn application can call a project function such as `twice(i32)` or use an independently linked library without rebuilding Zorn. Native functions are as trusted as the operator: Zorn cannot bound their stack/time, undo their effects, or validate their C implementations and declarations. Opaque native resources are process-local, not checkpointable pointers. |
| A110 | Admit header-backed Zorn source in the trusted standalone adapter and stable foreign callback entry points for verified stateless functions (§2.3). The operator selects the native ABI at startup; a patch can replace the verified implementation, not install a library or adapter. | A library can keep its original callback pointer across a live edit. An old call pins its code image rather than blocking publication or executing unloaded code. No raw pointer becomes cell state. |
| A111 | Add `zorn doc`, an installed language guide by example and API reference compiled into the CLI, with function and type facts derived from the checker, the IR, the platform catalog and the shipped standard library; install the standard library sources; link diagnostics and `zorn explain` entries to the topic that explains their code (§§8.3.1, 8.4, 10.6.1). | Agents wrote Zorn by guessing from other languages: the only references were the repository's design document and examples, which the installed toolchain does not ship. One catalog with checked examples answers from any directory, cannot drift from the compiler without failing a test, and adds no language feature, IR field or ABI. |
| A112 | Admit the base `desktop` provider: bounded nonblocking world-event batches, epoch-checked proposals, and an anchor-announced proposal limit for managed desktop cells (§10.6.23). | A managed shell needs compositor events and a candidate result without rendering, waiting or holding compositor objects on the cell stack, and without an operator-selected native adapter. |
| A113 | Split §7.3 into retained `stage`/`publish`/`abort` host methods with a private candidate, a bounded replay supplied by the supervisor, trial-effect suppression through the trial seam, exact pin rechecks at publish and an idempotent receipt (§§7.3, 8.2, 8.4). | A supervisor must build, migrate and exercise a candidate while the user keeps working, then commit that exact candidate without a second compile or restart. Running a clone normally would mix the live generation's handles and event stream; the trial seam keeps replay deterministic and side-effect free. |
| A114 | Add opt-in binary replay, inspectable private submissions and a separately pinned catch-up pass to retained desktop staging (§§7.3, 8.2). | A desktop supervisor needs exact event and proposal bytes at the final cursor before deciding to publish. The private host channel carries bounded opaque packets without granting the delegated stream any host control. |
| A115 | Hold a parked binary repair paused at publication (§7.3). | A supervisor must confirm the matching scene before a repaired cell can consume events or send live effects. |
