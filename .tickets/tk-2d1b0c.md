---
id: tk-2d1b0c
type: task
status: open
priority: high
title: Render depth-tested, lit triangles in Zorn for the 3D sandbox
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T00:51:34Z
created_by: claude
tags: sandbox-showcase, rendering
depends_on: tk-5b5e38
---

The 3D sandbox (examples/sandbox/) draws every pixel in Zorn. No host library may compute geometry, depth or shading. The window capability presents tightly packed RGBA frames of any size and scales them to the window without resubmission (DESIGN.md §10.6.17, examples/render.zorn).

## Scope
- A rasterizer module in examples/sandbox/render/ with:
  - perspective projection through stdlib/math3d;
  - near-plane clipping, back-face culling and a top-left fill rule;
  - perspective-correct depth in an `f32` depth buffer;
  - flat and per-vertex (Gouraud) lighting from one directional light plus ambient;
  - distance fog.
- A per-pixel object-id buffer, written with the same depth test as the color buffer, for picking.
- Buffers live in cell state, because function frames are capped at 64 KiB (`E_FRAME_TOO_LARGE`).
- The internal resolution is a state field (default 320×180); the window may be larger.

## Owned Files
- examples/sandbox/render/ (rasterizer sources)
- examples/sandbox/tests/raster/ (fixture scenes and expected checksums)
- tests/e2e/linux-language/sandbox-raster.sh

## Acceptance Criteria
- Fixture scenes produce byte-identical frames and id buffers for gcc and clang builds; their checksums are committed. The fixtures cover:
  - overlapping triangles and a cube grid;
  - a triangle crossing the near plane;
  - degenerate and off-screen triangles.
- Occlusion is exact: at sampled pixels, the id buffer names the nearest object.
- On a private X display, the window provider shows the expected pixels. Sample them through X, as tests/e2e/linux-language/render.sh does.
- A committed step-time report covers 1k and 10k triangles at 320×180, 640×360 and 1280×720: median and p95, with host and compiler recorded.
- At 320×180 with 1k triangles, no step traps and none exceeds the 16 ms tick.

## Verification
- `sh tests/e2e/linux-language/sandbox-raster.sh`
- `make test`

Keep the sandbox original: no names, assets, levels or look of an existing game. New language or platform features need a DESIGN.md §11 amendment that passes §2.3; record any ambiguity with `agenticket comment` on this ticket.

## Log
- 2026-12-07T22:51:11Z [claude] created
- 2026-12-08T00:51:34Z [claude] updated
