---
id: tk-70baf6
type: task
status: open
priority: medium
title: Port AWFY DeltaBlue macro-benchmark (incremental constraint solver) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? DeltaBlue macro-benchmark (chainTest and projectionTest incremental constraint solver, verified oracle outputs) into bench/cross-language/.

Requirements:
- Preserve the full constraint graph, strength propagation, planner, and scale/edit/equality constraint polymorphism using Arena<T>, Handle<T>, Seq<T>, and PayloadEnum.
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python across multiple problem sizes (100, 500, 1000).

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
