---
id: tk-db70de
type: task
status: done
priority: high
title: Expose authorized navigation on a delegated managed stream without host access
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T14:42:00Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-b770bc, tk-45b545
---

Serve the same bounded navigation answers to a delegated agent on its existing stream. Do not copy the CLI operator workflow, forward arbitrary host RPC, or make the agent enumerate artifacts from another cell.

## Owned Files
- compiler/crates/al-cli/src/{managed_wire,managed_service,managed_host}.rs: navigation surface
- compiler/crates/al-cli/src/commands/managed.rs
- tests/e2e/managed/navigation.py (new), qualify.py and README.md

## Acceptance Criteria
- Results identify one published commit and IR; keep queries consistent across concurrent submit, same-IR repair and rollback. Paginate under existing per-message budgets; no native paths, grants, other clients’ objects, writable DB or raw source blob store access.
- Two real UIDs can locate and read only a delegated definition, then use an ordinary exact-base verify/submit. Unbound, stale, oversized or unapproved mutations fail; no exec/tick fallback. Fresh unprivileged user sees no operator filesystem.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test managed_wire --test managed_service`
- `make test-managed`

## Log
- 2026-12-07T04:06:15Z [codex] created
- 2026-12-07T14:02:23Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T14:02:42Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T14:03:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:04:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:05:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:06:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:07:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:08:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:09:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:10:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:11:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:12:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:13:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:14:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:15:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:15:25Z [swarm/claude] note: Checkpoint (branch agent/tk-db70de, uncommitted): agent methods navigation_base {} -> {base} and navigate (params = one §8.8 request) on public wire 2 and 3. The daemon is the serving view. It samples commit/generation/ir_hash under the gate from a host inspect verified against the journal; target = m + 32 hex of a per-instance nonce and the host launch count. The index is built in memory from host wire 1 source{format:ir}, hash-checked; LRU of 2 entries. Spec gap: §8.8 reserves no wire method, so I am adding DESIGN §8.8.3 (A93). Choice: the supervisor decodes only hash-checked canonical IR, never runs the frontend on agent text. Private wire 3 has no IR read, so navigation returns E_UNKNOWN_METHOD reason navigation_unavailable; follow-up ticket to come. managed_wire 11/11 and managed_service 11/11 pass. Next: DESIGN text, e2e navigation.py, make test-managed.
- 2026-12-07T14:16:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:17:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:18:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:19:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:20:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:21:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:22:09Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T14:22:23Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:23:24Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:24:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:25:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:26:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:27:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:28:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:29:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:30:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:31:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:32:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:33:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:34:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:35:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:36:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:37:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:38:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:39:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:40:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:41:25Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T14:42:00Z [swarm/claude] done: Integrated into main at 6e6c35e (46d3afc plus merges). DESIGN §8.8.3 (A93): agent navigation_base/navigate on public wire 2 and 3. Base sampled under the mutation gate; target per host launch. In-memory index from hash-checked host-wire-1 IR; frame queries E_NAVIGATION_DENIED; nothing journaled or dispatched. A private wire 3 backend returns E_UNKNOWN_METHOD navigation_unavailable; follow-up tk-329396. Checks on the merged tree: make test-compiler 625 passed, 0 failed (managed_wire 11, managed_service incl. new navigation test); make test-managed 321/321 with the new two-UID navigation scenario (production host).
