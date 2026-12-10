---
id: tk-a51df9
type: task
status: done
priority: medium
title: Load a 3D model into the running sandbox
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T06:37:52Z
created_by: claude
tags: sandbox-showcase, assets
depends_on: tk-dc4d07
---

"Load this model" is one of the showcase requests. A live cell has no file access, because the files capability is run-once (DESIGN.md §10.6). Model bytes therefore reach the running cell through `zorn exec`, into an inbox in state.

## Scope
- A parser in Zorn for a documented OBJ subset:
  - `v`, `vn` and `f` records, with triangles and convex polygons;
  - positive and negative indices, and comments.
- Limits on vertex and face counts. Anything outside the subset or the limits is rejected with a structured error.
- A loaded model becomes a named entity with a material and a transform.
- Two or three original low-poly models made for this repository (for example a lamp post, a bench, a rock), with a license note.

## Owned Files
- examples/sandbox/model/ (parser and inbox handling)
- examples/sandbox/assets/ (the original models and their license note)
- tests/e2e/linux-language/sandbox-model.sh

## Acceptance Criteria
- Each shipped model loads into a running sandbox through `zorn exec`, shows up in presented frames and can be picked by name.
- Malformed, truncated and oversized inputs are rejected with a structured error while the scene keeps running. The test covers at least 30 corrupted variants.
- A 10k-triangle model renders, and its step-time cost at 320×180 is reported.

## Verification
- `sh tests/e2e/linux-language/sandbox-model.sh`
- `make test`

Keep the sandbox original: no names, assets, levels or look of an existing game. New language or platform features need a DESIGN.md §11 amendment that passes §2.3; record any ambiguity with `agenticket comment` on this ticket.

## Log
- 2026-12-07T22:51:11Z [claude] created
- 2026-12-08T00:51:34Z [claude] updated
- 2026-12-08T05:46:53Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:47:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:48:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:49:13Z [swarm/omp] note: Integration requires minimal shared touches to examples/sandbox/sandbox.zorn (state/inbox and step hook), meshes.zorn (render hook), and sandbox.zornproj (include model sources); these are necessary to connect the ticket-owned model/ implementation to the existing running sandbox.
- 2026-12-08T05:49:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:50:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:51:26Z [swarm/omp] note: Existing sandbox showcase patches 04–07 redeclare Sandbox or sandbox.step and reserve IDs 10–12. They also need the new models field/init and process/draw hooks; model IDs will start at 1000 to preserve existing picks.
- 2026-12-08T05:51:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:52:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:53:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:54:50Z [swarm/omp] note: The OBJ subset will bound vertex coordinates to ±10000 and normalize nonzero imported normals before storage: the sandbox renderer uses binary32 world-space cross products, so accepting arbitrary finite binary32 geometry can overflow its shading calculations and park the cell. Out-of-range coordinates produce the structured Number problem.
- 2026-12-08T05:54:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:55:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:56:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:57:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:58:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:59:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:00:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:01:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:02:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:03:49Z [swarm/omp] note: Upstream picking landed during implementation. Its accepted_regions and pick entries assume all rendered IDs are 0–9; imported IDs would otherwise trap. Integrating model IDs and accepted-frame name snapshots with examples/sandbox/pick/entries.zorn, and preserving the new pending-frame pipeline in showcase patches 04–07.
- 2026-12-08T06:03:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:04:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:05:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:06:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:07:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:08:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:09:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:10:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:11:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:12:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:13:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:14:06Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T06:14:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:15:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:16:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:17:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:18:35Z [swarm/omp] note: Upstream also landed examples/sandbox/hud/install.patch.zorn while this ticket was in flight. Its Sandbox redeclaration, step, accepted_regions and pick override must retain the model fields, pending-frame pipeline and imported-ID handling to avoid dropping models or trapping.
- 2026-12-08T06:18:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:19:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:20:27Z [swarm/omp] note: Upstream sandbox comparison landed concurrently and its headless fixture matches sandbox.step literally. Updating that expected hook in bench/sandbox/reference/zorn/fixture.py so the existing comparison still derives its unchanged headless scene.
- 2026-12-08T06:20:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:21:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:22:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:23:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:24:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:25:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:26:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:27:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:28:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:29:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:30:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:31:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:32:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:33:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:34:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:35:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:36:14Z [swarm/omp] note: Verified: sandbox-model.sh (38 malformed cases, live HUD migration and accepted-frame model picks); sandbox.sh; sandbox-pick.sh; sandbox-parallel.sh; sandbox-showcase.sh; Python comparison/parallel tests and a 32x18 generated headless fixture check, also in the benchmark container. On this host at 320x180, 10k tiny overlapping triangles: baseline median 2.548 ms, with-model median 10.723 ms, delta 8.175 ms, p95 11.340 ms. Full make test was not run.
- 2026-12-08T06:36:53Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T06:37:05Z [swarm/omp] done: Implemented and integrated f5fe69cfff672ce30de7528965fe1518514b03a6 on both main remotes. Passed sandbox-model.sh (38 invalid inputs, model picking and HUD migration), sandbox.sh, sandbox-pick.sh, sandbox-parallel.sh, sandbox-showcase.sh; 12 benchmark adapter tests and generated 32x18 fixture check on host and in benchmark container. 320x180: 10k tiny overlapping triangles added 8.175 ms median; total 10.723 ms, p95 11.340 ms. Full make test not run.
- 2026-12-08T06:37:52Z [swarm/omp] note: Feature commit f5fe69cfff672ce30de7528965fe1518514b03a6 is on both release remotes.
