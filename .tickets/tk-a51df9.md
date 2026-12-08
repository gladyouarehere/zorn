---
id: tk-a51df9
type: task
status: open
priority: medium
title: Load a 3D model into the running sandbox
created_at: 2026-12-07T22:51:11Z
updated_at: 2026-12-08T00:51:34Z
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
