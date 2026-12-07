---
id: tk-8cef43
type: task
status: open
priority: high
title: Ship the existing live-edit skill and retain the authorized target from launch
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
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
