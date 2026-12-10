---
id: tk-2d1b0c
type: task
status: done
priority: high
title: Render depth-tested, lit triangles in Zorn for the 3D sandbox
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T04:43:24Z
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
- 2026-12-08T04:15:55Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:16:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:17:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:18:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:19:28Z [swarm/omp] note: Using math3d’s right-handed, -Z camera convention. Pixel centers are half-integers; reciprocal eye distance is interpolated in screen space and compared as f32 (strict greater-than, first writer wins equal depths). The frame owns packed RGBA, depth and u32 ids. Window scaling has no effect on these buffers.
- 2026-12-08T04:19:28Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:19:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:20:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:21:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:22:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:23:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:24:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:25:43Z [swarm/omp] note: sh tests/e2e/linux-language/sandbox-raster.sh --bench passed: 7 scenes on both gcc and clang, matching pinned RGBA/id hashes and X11 pixels; 6 benchmark configurations. Latest 320×180/1k run: median 1.496 ms, p95 1.542 ms, max 1.544 ms. Running make test before closure.
- 2026-12-08T04:25:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:26:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:27:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:28:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:29:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:30:07Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:30:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:31:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:32:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:33:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:34:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:35:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:36:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:37:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:38:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:39:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:40:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:41:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:42:55Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:43:24Z [swarm/omp] done: Integrated cb880c80d8 on main and both mirrors. All renderer acceptance criteria passed: seven gcc/clang scenes, pinned RGBA/id hashes, sampled nearest ids, X11 pixels, six benchmark configurations, no 320x180/1k step above 16 ms. sh tests/e2e/linux-language/sandbox-raster.sh --bench passed. make test passed runtime, compiler and raster, then stopped at the known unrelated private audio sink setup failure (tk-46e519; sound-playback.sh:63); full gate not green.
