---
id: tk-ed92b3
type: task
status: open
priority: high
title: Pick a visible object and property from the frame actually presented
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T04:06:15Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, agent-navigation
depends_on: tk-7b7659
---

Implement opt-in render-side provenance for semantic drawables: the authorized query returns role, object lifetime, bounds and property binding for the observed frame. A raw pixel-only renderer must be allowed to report unmapped. This is not a permanent per-pixel trace.

## Owned Files
- providers/window/: presentation acknowledgement and coordinate mapping
- compiler/crates/al-cli/src/: observation adapter
- examples/: small overlapping/moving drawable fixture
- tests/e2e/linux-language/frame-pick.sh (new)

## Acceptance Criteria
- Use the rendering/visibility logic, not a hand-maintained table of screen positions. Resolve logical/window pixels across DPI, letterboxing, resize and moving or overlapping objects; distinguish a proven topmost hit from contributing/ambiguous surfaces.
- Bind to the actually presented frame, not the latest tick or merely queued frame. EAGAIN, recycled handles, presentation delay, stale frame and rollback cannot silently resolve a different object. Bound retained metadata, release on close and disable capture without changing app semantics.
- Return stable roles/owners, not native pointers; require explicit access for debug observations. Real native-window fixture proves left/right instance selection including rapid movement and no metadata for an uninstrumented drawable.

## Verification
- `sh tests/e2e/linux-language/frame-pick.sh`
- `sh tests/e2e/linux-language/render.sh`

## Log
- 2026-12-07T04:06:15Z [codex] created
