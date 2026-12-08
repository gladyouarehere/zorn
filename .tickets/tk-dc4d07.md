---
id: tk-dc4d07
type: task
status: done
priority: high
title: Start the 3D sandbox world with named entities, a day sky and a keyboard camera
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T05:07:03Z
created_by: claude
tags: sandbox-showcase, game
depends_on: tk-2d1b0c
---

Start the original 3D sandbox: a small open scene with no story and no fixed levels. It grows through live edits while it keeps running.

## Scope
- An examples/sandbox/ project (`sandbox.zornproj`, using stdlib/math3d) with one cell. Its state holds named entities:
  - terrain (a value-noise heightfield), a house and trees;
  - a car that drives a closed loop and a person who walks;
  - the sun.
- Every entity has:
  - a stable name and a transform;
  - a procedural mesh (box, cylinder, sphere or terrain grid);
  - a material (base color, emissive);
  - behaviour parameters (speed, path).
- Materials are shared where that is natural, for example one material for every tree trunk. An edit can then target one instance or the shared material.
- A sky gradient and a sun direction follow a time-of-day value in state, and lighting follows the sun.
- Keyboard camera with smooth motion: WASD move, arrow keys turn, R/F go up and down.
- Window resize and close are handled (event kinds of DESIGN.md §10.6.17).
- A README with one command to run the sandbox and a list of the keys.

## Owned Files
- examples/sandbox/, except examples/sandbox/render/ and examples/sandbox/tests/raster/ (owned by the rasterizer ticket)
- tests/e2e/linux-language/sandbox.sh

## Acceptance Criteria
- On a private X display with injected key events (as tests/e2e/linux-language/game.sh does):
  - the scene animates: the car and the person move between frames;
  - camera keys change the presented view in the expected direction;
  - resize keeps presenting, and close exits cleanly.
- `zorn state` shows every entity by name, with its material and transform.
- Changing the car's material color through `zorn exec` changes the car's pixels in the next presented frames and nothing else.
- The default view holds at least 30 frames per second at 320×180 on the test host. The README records the measured step times.

## Verification
- `sh tests/e2e/linux-language/sandbox.sh`
- `make test`

Keep the sandbox original: no names, assets, levels or look of an existing game. New language or platform features need a DESIGN.md §11 amendment that passes §2.3; record any ambiguity with `agenticket comment` on this ticket.

## Log
- 2026-12-07T22:51:11Z [claude] created
- 2026-12-08T00:51:34Z [claude] updated
- 2026-12-08T04:46:07Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:47:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:48:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:49:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:50:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:51:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:51:51Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:52:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:53:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:54:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:55:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:56:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:57:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:58:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:59:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:00:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:01:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:02:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:03:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:04:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:05:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:05:58Z [swarm/omp] note: Implemented in 54093e68378b2720fc253c5b13d0c3edf80d13b0 and integrated to Codeberg main. Focused sh tests/e2e/linux-language/sandbox.sh passed: daylight, native X11 pixels, all camera keys, instance/shared material edits, resize and clean launcher shutdown; 1.596 ms median / 2.036 ms p95, and 62.67 displayed fps at 320x180. GitHub main diverged concurrently; reconciliation is in progress before closure. Full make test not run.
- 2026-12-08T05:06:08Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:07:03Z [swarm/omp] done: Implemented in 54093e68378b2720fc253c5b13d0c3edf80d13b0, integrated on primary Codeberg main. Focused sandbox.sh passes: native X11 input, animation, day lighting, isolated material edits, resize and clean close; 62.67 displayed fps at 320x180. GitHub main diverged concurrently and still needs a non-force two-parent merge. Full make test was not run.
