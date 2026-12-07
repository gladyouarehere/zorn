---
id: tk-8cef43
type: task
status: done
priority: high
title: Ship the existing live-edit skill and retain the authorized target from launch
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T10:20:11Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on:
---

The repository already has skill/agentlang/SKILL.md. Make it discoverable to an installed agent outside the source checkout. A trusted local operator should not have to read Rust command implementations, rediscover a temporary socket directory or guess which of two identically named games was started.

## Owned Files
- skill/agentlang/SKILL.md
- packaging/linux/install.sh, Makefile install/uninstall and README.md: opt-in skill installation/registration
- tests/e2e/linux-language/install.sh and guide.sh

## Acceptance Criteria
- Install the version-matched skill from one maintained source; document explicit registration for a supported skill-loading agent without overwriting user skills. Uninstall removes only owned files. Use existing --json help and run result (target/socket) and get base hash from the same source response, not a stale launch hash.
- In a fresh HOME, sandbox with checkout hidden and non-default runtime directory, a scripted operator follows the skill to discover the right running target, edit and verify an observable effect. Ambiguous names cannot modify a sibling. Distinguish state edits from source changes and trigger redraw where required.
- A delegated agent given one FD uses only managed inspect/source/verify/submit; never leak paths/credentials, elevate authority, or silently disable probation. Include stale-base reconciliation.

## Verification
- `sh tests/e2e/linux-language/install.sh`
- `sh tests/e2e/linux-language/guide.sh`

## Log
- 2026-12-07T04:06:15Z [codex] created
- 2026-12-07T05:06:30Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T05:07:30Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T05:07:55Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T10:08:28Z [swarm/claude] claimed (ttl=30m)
- 2026-12-07T10:09:00Z [swarm/claude] heartbeat (ttl=2h)
- 2026-12-07T10:09:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:10:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:11:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:12:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:13:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:14:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:15:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:16:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:17:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:18:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:19:29Z [swarm/claude] heartbeat (ttl=30m)
- 2026-12-07T10:20:11Z [swarm/claude] note: Shared touch: DESIGN.md 10.6.1 (Installation) now lists share/agentlang/skill/agentlang/SKILL.md and the opt-in SKILLS_DIR registration, since the spec enumerates installed files; no new error code, no CLI change. Choices: registration is one symlink SKILLS_DIR/agentlang -> PREFIX/share/agentlang/skill/agentlang (version-matched, updated by reinstall), recorded in install-manifest as link/linkdir lines; refused with DESTDIR. Standalone target = launch reply's socket (works without AGENTLANG_RUNTIME_DIR); skill blocks now use "$cell" taken from $started, which tests/e2e/proofs/guide.sh still passes unchanged. Managed coverage in install.sh is a static check of the installed skill's managed section (two-UID run is make test-managed, not run here).
- 2026-12-07T10:20:11Z [swarm/claude] done: Implemented in b460456, integrated into main as 85fa306. Passing: sh tests/e2e/linux-language/install.sh (13 cases incl. skill_operator with bwrap-hidden checkout, skill_managed, skill_register), sh tests/e2e/linux-language/guide.sh (incl. installed-skill state-edit/redraw on the game), tests/e2e/proofs/guide.sh (README quickstart + skill blocks). Not run: full make test, make test-managed.
