---
id: tk-cac451
type: task
status: done
priority: high
title: Present native 4K, 8K and wide frames; remove the separate window-open ceiling
created_at: 2026-12-07T04:04:13Z
updated_at: 2026-12-07T11:42:10Z
created_by: codex
model: openai-codex/gpt-6.2-astra
tags: live-edit-loop, frame-scale
depends_on: tk-996a5a
---

Finish the display path, not just IPC. The current native frame guard and OPEN_DIM_MAX are separate; an 8K-sized SDL window displaying a scaled 128-pixel texture does not qualify.

## Owned Files
- providers/window/window.c: SDL surface/texture, resize and event encoding
- providers/window/client.inc: open/resize decoding
- providers/window/README.md
- tests/e2e/linux-language/render.sh, render-x11.c and window.sh

## Acceptance Criteria
- Display one-pixel patterns at native 3840×2160 and 7680×4320; verify corners, center and content not reproducible by scaling low-resolution input, on a private display. Test non-square windows and an axis >8192 on a supporting backend.
- Consult actual backend limits; support tiled presentation where a single texture is insufficient but the drawable is supported. Exercise real backend refusal separately. No silent clamp, cropping or misleading success. Resizing reuses the last complete frame correctly.
- Update old rejection tests for 129; retain invalid length/zero/overflow checks. Verify existing window/input semantics, process and handle survive a live edit. No SDL dependency in the cell/runtime.

## Verification
- `sh tests/e2e/linux-language/window.sh`
- `sh tests/e2e/linux-language/render.sh`

## Log
- 2026-12-07T04:04:13Z [codex] created
- 2026-12-07T11:21:05Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T11:22:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:23:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:23:40Z [swarm/codex] note: Interpret the existing raw-window fit as nearest-neighbor stretching across the full drawable, as the previous SDL_RenderCopy with a null destination did. Use global source coordinates when painting tiles, and keep scene letterboxing governed by its existing transform. Window and presentation allocations stay provider-owned and budgeted; replay still uses the existing import results, input and readiness events.
- 2026-12-07T11:24:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:25:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:26:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:27:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:28:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:29:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:30:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:30:22Z [swarm/codex] note: Native Xvfb readback passed at 3840x2160, 7680x4320 and 9001x257, including tile edges, a 20001-pixel source, 8K resize and a live edit. Window input and scene frame picking also passed. The compiler and existing frame-transport suites are running before integration.
- 2026-12-07T11:31:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:32:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:33:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:34:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:35:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:36:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:37:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:38:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:39:05Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:40:06Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:41:06Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:42:06Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T11:42:10Z [swarm/codex] done: Implemented in c3b0627 on main. Passed render.sh, window.sh, frame-transport.sh, frame-pick.sh, provider checks and make test-compiler. Private Wayland and presentation-budget smoke tests passed. The generated render cell and runtime host passed the SDL dependency check.
