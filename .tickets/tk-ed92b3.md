---
id: tk-ed92b3
type: task
status: done
priority: high
title: Pick a visible object and property from the frame actually presented
created_at: 2026-12-07T04:06:15Z
updated_at: 2026-12-07T10:29:20Z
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
- 2026-12-07T10:08:28Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T10:09:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:10:08Z [swarm/codex] note: A86 specifies the JSON results but reserves CLI and host wire entry points. This ticket will supply a trusted renderer-side adapter in al-cli, using the existing SDL provider with a private per-window observation channel and no new cell import; published scene snapshots are the adapter input. An independent native-window fixture will check presentation, coverage and identity. The next tickets can expose the view and connect application rendering to it.
- 2026-12-07T10:10:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:11:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:12:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:13:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:14:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:15:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:16:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:17:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:17:45Z [swarm/codex] heartbeat (ttl=45m)
- 2026-12-07T10:17:45Z [swarm/codex] note: The concurrently admitted A89 changes the existing cell-facing al_window_present transport. The opt-in fixture renderer uses a distinct small-scene packet with published caps and a separate view descriptor; existing raw-cell transport remains for the A89 implementation ticket.
- 2026-12-07T10:18:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:19:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:20:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:21:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:22:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:23:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:24:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:25:03Z [swarm/codex] note: Implementation d5a4694 is on main. frame-pick.sh, render.sh, the A86 contract vectors, and frame-pick.sh with a clang ASan/UBSan provider passed. The compiler workspace suite is still running.
- 2026-12-07T10:25:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:26:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:27:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:28:29Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T10:29:20Z [swarm/codex] done: Integrated as d5a4694 on main. Passed make test-compiler, frame-pick.sh, render.sh, window.sh, A86 navigation vectors, and native frame picking with clang ASan/UBSan.
