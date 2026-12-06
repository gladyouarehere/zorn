---
id: tk-37f6ce
type: task
status: open
priority: medium
title: Port AWFY CD macro-benchmark (aircraft collision detector with red-black tree)
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T23:06:39Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? CD macro-benchmark (2D voxel grid + red-black tree aircraft collision detector, verified collision counts for 100/250/500/1000 aircraft) into bench/cross-language/.

Requirements:
- Implement the full red-black tree and voxel collision algorithm in cd.al using Arena<T>/Handle<T>/Seq<T> with exact upstream collision count verification across at least two aircraft counts (100 and 250).
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python on wall time and peak memory.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:39Z [codex] updated
