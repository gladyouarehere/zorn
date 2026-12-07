---
id: tk-b770bc
type: task
status: done
priority: high
title: Query running definitions and reference slices without transferring the full program
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T10:44:49Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-390235
---

Expose the admitted index and source-slice queries through the standalone CLI and its --json help. A one-function question on a large project must not internally download and parse the complete running IR for each query.

## Owned Files
- compiler/crates/al-cli/src/commands/: query command, source slices and registration
- compiler/crates/al-cli/src/: read-only published index resolver
- tests/projects/live-navigation-contract/ and compiler/crates/al-cli/tests/navigation_cli.rs (new)

## Acceptance Criteria
- Return exact live IR hash, selected definition and bounded canonical context, including read/write/caller pages and reason for each match. Reject mismatched index hashes. Workspace path is optional and trustworthy only against checked matching workspace inputs; always offer canonical source.
- Exercise two live revisions and same IR from different workspace layouts. Negative/ambiguous queries return structured results without modifying state; queries do not block ticks for a whole-index scan. Record bytes read/sent to detect hidden whole-source RPCs.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test navigation_cli`

## Log
- 2026-12-07T04:06:15Z [codex] created
- 2026-12-07T08:50:42Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T08:51:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:52:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:53:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:54:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:55:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:56:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:57:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:58:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T08:59:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:00:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:01:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:02:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:03:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:04:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:05:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:06:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:07:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:08:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:09:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:10:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:11:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:12:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:13:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:14:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:15:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:16:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:17:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:18:42Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T09:19:06Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T10:08:28Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T10:09:19Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T10:09:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:10:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:11:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:12:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:13:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:14:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:15:08Z [swarm/claude] note: Interpretation (A86 reserves CLI entry points; adding A89): new command agentlang query <target> symbols|calls|accesses|snippet|context or --request JSON. Base = one inspect --brief; commit_id null; target = opaque hash of the socket peer's kernel identity (SO_PEERCRED pid, /proc start time, boot id), so a restart or reused pid never repeats it. Index served from an owner-only store dir (--index-dir, default XDG cache) as <ir_hash>.alnav + canonical <ir_hash>.al. Warm path checks checksum, hash, source digest, spans and reverse tables without decoding IR; missing/bad -> one source --ir fetch, rebuild, publish.
- 2026-12-07T10:15:08Z [swarm/claude] note: Interpretation 2: --workspace PROGRAM compiles the .al/.alproj in a private context; locations only when its ir_hash and canonical rendering equal the live ones, mapped through the formatter SpanMap (exact node spans only, inside the workspace root). Otherwise status stale/invalid/unmapped and canonical spans stand. Visual queries -> E_NAVIGATION_DENIED (no window opted in through this view). Stale base exit 4, bad request exit 2. Result: response (exact 8.8 object), matches (reason + line/col + workspace location), index report, transfer byte counts per RPC.
- 2026-12-07T10:15:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:16:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:17:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:18:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:19:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:20:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:21:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:22:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:23:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:24:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:25:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:26:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:27:11Z [swarm/claude] note: Checkpoint: implementation committed on swarm/agenticket-swarm-vI4Gtr/tk-b770bc (DESIGN A89 + query command, resolver, workspace mapping, IndexStore::load, precheck). navigation_index tests pass (12, two file-list assertions updated for the .al sidecar). Manual live smoke test OK: warm query = 1 inspect RPC (~736 B), cold = inspect+source+history; corrupt/untrusted/apply/rollback paths behave. Next: merge navigation_cli.rs from a parallel test branch, run make test-compiler.
- 2026-12-07T10:27:12Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T10:27:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:28:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:29:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:30:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:31:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:32:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:33:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:34:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:35:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:36:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:37:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:38:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:39:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:40:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:41:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:42:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:43:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:43:44Z [swarm/claude] note: Renumbered: main took A89 (frame sizes) and A90 (incremental reuse) meanwhile, so the query amendment is A91 and §8.8.1 is headed (A91); earlier comments saying A89 mean A91. Clarified in §8.8.1: index reports all 14 Report members; rejected is set on a 'loaded' outcome when only the source sidecar was refused and the IR fetch accepted the index. navigation_cli (6 tests) and navigation_index (12) pass on the merge with origin/main.
- 2026-12-07T10:43:44Z [swarm/claude] heartbeat (ttl=1h)
- 2026-12-07T10:44:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:44:49Z [swarm/claude] done: Implemented and integrated into main at 60b9349 (A91, DESIGN §8.8.1): agentlang query (symbols/calls/accesses/snippet/context/--request), IR-free published index load, verified workspace locations, per-request byte counts. Checks: cargo test -p al-cli --test navigation_cli (6) and --test navigation_index (12) pass; full cargo workspace 547 passed, 0 failed (one load-flaky managed_service test passed on rerun at load 32).
