# Managed wire 3 protocol oracle

Run from the repository root with Python 3.10 or later.

```sh
python3 tests/projects/managed-large-contract/oracle.py
```

[DESIGN.md §8.5.1](../../../DESIGN.md#managed-wire-3-byte-transfers-a85) defines the wire contract. [§10.4](../../../DESIGN.md#104-v05-exact-base-managed-handoff) defines the file handoff.

- [vectors.json](vectors.json) pins version selection, chunks that split two UTF-8 scalars, the exact source digest above the old 1 MiB ceiling, and the proposal ID for commit 2^53+1. The proposal preimage includes tabs, newlines, quotes, a backslash and multibyte Unicode.
- [oracle.py](oracle.py) checks framing and encodings, range and duplicate handling, seal failures, quota accounting, role scope and snapshot pins across head changes. It exercises large seed, base, patch and review transfers, including a binary handoff to the host.
- The mutation scenarios cover a partial and over-quota submission, a mismatched approval, an approval made stale by a same-IR commit, and retries on both sides of the host commit boundary. They check the commit, grants and repair count. The offline scenario verifies the companion source and preserves the exact commit in the prepared metadata.

The oracle uses private temporary files and an independent model of durable commit facts. Production qualification requires the real two-UID, worker, host and restart checks in the design. The fixtures supply compiler outcomes and IR hashes for the model.
