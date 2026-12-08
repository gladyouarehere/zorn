# Offline oracle for exact-base managed handoff

Independent input and expected wire params for `zorn prepare` ([DESIGN.md §10.4](../../../DESIGN.md#104-v05-exact-base-managed-handoff)). This oracle was frozen before `prepare` existed. No golden value here was produced by `prepare`.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml -p zorn-cli --bin zorn
python3 -B tests/projects/managed_prepare/oracle.py --reference   # existing commands only
python3 -B tests/projects/managed_prepare/oracle.py --candidate   # the `prepare` implementation
```

`ZORN=/path/to/zorn` selects another CLI. Neither mode starts a host, opens a managed connection or socket, or runs a C compiler. It writes nothing outside one private `mkdtemp` directory, which it removes on exit. Each mode takes a few seconds.

## Scenario

Everything is derived from the frozen v0.4 four-slot FIFO, which is read in place and never modified: [`four.zorn`](../work_queue/extents/four.zorn), the [`with-extents` project](../../../examples/work-queue/with-extents/) and its migration. [`cases.json`](cases.json) records the derivation as exact text replacements per member. The same replacements build both the single-file and the project forms.

| Program | Built from | Pinned `ir_hash` |
|---|---|---|
| `seed` | `four.zorn` unchanged | `8ec52e8f245c6176…` (also the frozen v0.4 pin) |
| `live` | seed plus a colleague's unrelated change: `work_queue.step` queues job 101 when empty | `bfc6b79cbaa5002c…` |
| `edited` | live plus the author's change to one FIFO operation: `queue_pop` resets `head` to 0 when the queue empties | `6c00fdc2cd9023f4…` |
| `stale_edited` | seed plus the author's change, i.e. the edit made in a stale workspace | `a4dbfe502e5c358e…` |
| `eight` | seed with the one-literal resize to `[i64; 8]` | `b441c8a683db526f…` |

The saved `source` reply carries `live` at commit **9007199254740993** (2^53+1). A later reply of the same program carries commit **18446744073709551615** (`u64::MAX`). Each reply's own commit must come out unchanged. An unchanged program at a newer commit is not a fresh anchor for the older saved reply. `9007199254740992` is what a double would turn the saved commit into.

The hazard: `diff live.zorn stale_edited.zorn` is a valid ordinary patch, but it also reverts `work_queue.step` (`changed: [queue_pop, work_queue.step]`). `prepare` must refuse that workspace with `E_PATCH_STALE_BASE` before it derives or even reads the edit.

Only `queue_pop` may change in the author's patch. [`patches/author.patch.zorn`](patches/author.patch.zorn) is the exact expected `source`, written by hand. [`repair.zorn`](repair.zorn) is both the same-schema repair input and its expected `source`. The 3771-byte resize patch is pinned by SHA-256 and by its list of definitions. Verify params have exactly `base_commit, base_ir_hash, source`; submit params add `nonce` (`00112233445566778899aabbccddeeff`).

## Cases

`cases.json` holds 50 cases with exit code, error code and either the exact params or the failure details:

- **Valid:** single file (verify, and submit with nonce); options placed before the operands; a non-canonically formatted pristine file; a relocated, repartitioned project whose member directory `ws-1_never_serialize/` must never appear in params; a single-file base with a project edit; an escaped reply key; a reply of exactly 16 MiB padded with whitespace; four-to-eight migration from the frozen project; same-schema repair.
- **Refused:** missing migration (`E_MIGRATE_UNDERIVABLE`); no-op (`E_PATCH_NOOP`); stale pristine workspace (`E_PATCH_STALE_BASE`, `expected` = saved hash, `actual` = pristine hash), also with a missing edit file; text/hash disagreement (`E_USAGE`), as reformatting and as another program; an edited member's type error, whose diagnostic names that member; UTF-8 text at exactly 1 MiB vs 1 MiB + 1 byte (two-byte characters, so a character count is wrong); reply envelope violations (commit above `u64::MAX`, negative, fraction, exponent, string; hash spelling; extra, missing or escaped-duplicate keys; `ok`, `command`, `diagnostics`; trailing JSON; invalid UTF-8; lone surrogate); missing, directory and FIFO reply (`E_IO`, no blocking); malformed or repeated `--nonce`, repeated `--migrate`, `--grant`, wrong operand count.

## What each mode checks

**`--reference`** never runs `prepare`. It checks that:

- the pins hold under `ir`, `fmt` and `pack`;
- every project form packs to its single-file program;
- the hand-written patches are canonical, and `diff` emits exactly them, with the pinned `changed`/`added`/`removed`/`reordered`;
- the stale diff would revert `step`;
- an emulation of §10.4 built only from `ir`, `fmt`/`pack` and `diff` reaches every pinned outcome. The emulation covers strict reply parsing, the base check before the edit is read, and derivation.

**`--candidate`** is how the CLI task ([tk-9d3d84](../../../.tickets/tk-9d3d84.md)) runs the same data against its implementation. For every case it runs `zorn prepare <args>` in the scratch directory with relative operand paths and checks:

1. Text mode: the exit code. On success stdout is one strict JSON object: exact integers, no fractions, no duplicate keys. It has exactly the verify or submit key set and contains none of the never-serialized strings: operand paths, member directories, scratch/checkout roots. On failure stdout is empty.
2. Text mode again: byte-identical output.
3. `--json`: one envelope with `command:"prepare"`. On success `result` equals the text-mode params exactly and `diagnostics` is `[]`. On failure there is no `result`, and the envelope has the pinned code, `details.expected`/`actual` for a stale base, and the member file of the first error diagnostic.

Both modes then run the **self-check**. The comparator must reject these mutated outputs for the pinned reason: a newer commit at the same hash substituted for the saved one; a commit rounded through a double; a commit spelled as a fraction; a stale-workspace patch that reverts `step`; a nonce or a path key slipped into verify params; a member path inside the patch text; a replaced nonce; params for a stale workspace; params printed on failure.

## Interpretations pinned here

DESIGN.md §10.4 leaves these points open. The oracle pins the reading consistent with §8.3 and §10.1; the ticket comment on tk-131d25 records the same choices:

- **Escaped keys:** a key spelled with a JSON escape (`commit\u005fid`) is compared after decoding. It is valid alone and a duplicate next to `commit_id`.
- **Text bound:** the 1 MiB text bound counts UTF-8 bytes of the decoded text.
- **Canonical source:** for a single `.zorn` pristine file this is the `fmt` output, for a project the `pack` output. A non-canonically formatted pristine file with the saved hash is therefore accepted.
- **Failure output:** text-mode failures print nothing on stdout, as for other commands.
- **Option placement:** options may precede the operands. `--grant` and any other option not listed in §10.4 is `E_USAGE`.
- **Left open:** whitespace and key order of the params output are not pinned; they are compared as parsed JSON. A symlinked reply file is not pinned either.
