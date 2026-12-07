---
id: tk-a7f6cc
type: task
status: done
priority: high
title: Resolve observed properties to narrowly scoped, verified edits
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T11:40:16Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-b770bc, tk-ed92b3
---

Join a frame-bound hit or a structured role/color/region filter to its typed owner. Apply the smallest intended change: one current instance, a shared asset/definition, or a code rule. A globally recolored screenshot must not pass an instance-only request.

## Owned Files
- compiler/crates/al-cli/src/commands/: locate/edit planning and exact-base application
- compiler/crates/al-cli/src/: typed selector and observation bindings
- compiler/crates/al-cli/tests/observation_edits.rs (new)
- skill/agentlang/SKILL.md: indexed edit workflow

## Acceptance Criteria
- No-model client can request left + role + property without a file/line/object ID; return evidence, current value/type, scope, affected owners and only necessary source. Expose ambiguous and unsupported cases without any mutation. State-only updates do not pretend to edit project source.
- For code use ordinary typed patch/verify, exact base and full safeguards; for instance edits recheck object lifetime and preconditions in the same authorized transaction, then trigger the application’s normal redraw. Separate volatile and persisted changes. Managed mode may only propose source changes through its granted interface.
- Prove two lookalikes, two shared materials, deleted/reused instance, stale generation and a newly introduced rule: correct target changes, controls unchanged or explicit refusal, no restart/permission escalation. No hardcoded benchmark task IDs in the resolver.

## Verification
- `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test observation_edits`
- `sh tests/e2e/linux-language/frame-pick.sh`

## Log
- 2026-12-07T04:06:15Z [codex] created
- 2026-12-07T10:44:49Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T10:45:08Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T10:45:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:46:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:47:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:48:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:49:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:50:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:51:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:52:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:53:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:54:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:55:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:56:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:57:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:58:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:59:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:00:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:01:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:02:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:03:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:04:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:05:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:06:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:07:25Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T11:07:25Z [swarm/claude] note: Design choice (DESIGN.md has no edit entry point): added A92 / §8.8.2. The resolver is a library (al_cli::observation_edit) linked by the trusted frontend holding the frame view, not a CLI command, since no CLI view has frame evidence (A91). Frontend declares state bindings (space -> fixed array + u64 lifetime field; material -> struct path). State scopes = verified exec unit that rechecks lifetime and owner value in the cell thread; producer = patch that must change exactly the producer fn (may add fns). Shared runtime touch: optional base_generation precondition on patch/eval/exec (runtime/src/host.c, unit.c, agentlang_host.h, C tests) so the whole standalone base is compared atomically. New codes E_EDIT_SCOPE_MISMATCH, E_EDIT_UNSUPPORTED. Uncommitted in agent/claude-tk-a7f6cc; observation_edits (8) and make -C runtime test pass. Next: explain codes, frame-pick native case, SKILL.md, full gates.
- 2026-12-07T11:07:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:08:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:09:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:10:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:11:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:12:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:13:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:14:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:15:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:16:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:17:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:18:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:19:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:20:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:21:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:22:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:23:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:24:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:25:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:26:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:27:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:28:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:29:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:30:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:31:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:32:00Z [swarm/claude] heartbeat (ttl=1h)
- 2026-12-07T11:32:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:33:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:34:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:35:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:36:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:37:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:38:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:39:49Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T11:40:16Z [swarm/claude] done: Implemented and integrated into main at 1533ab5 (A92, DESIGN §8.8.2): al_cli::observation_edit resolves role+region/color/point selections over frame evidence to one typed owner. Instance/material edits are verified exec units that recheck lifetime and value in the cell thread; producer edits are scope-checked patches. New host base_generation gate on patch/eval/exec; codes E_EDIT_SCOPE_MISMATCH, E_EDIT_UNSUPPORTED. Checks on the merge: make test-compiler (582 passed, 0 failed), observation_edits (8), frame-pick.sh PASS, make -C runtime test PASS; runtime asan + check-compilers PASS before the last merge (main left runtime/src untouched).
