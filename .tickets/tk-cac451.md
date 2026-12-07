---
id: tk-cac451
type: task
status: open
priority: high
title: Present native 4K, 8K and wide frames; remove the separate window-open ceiling
created_at: 2026-12-07T04:04:13Z
updated_at: 2026-12-07T04:04:13Z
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
