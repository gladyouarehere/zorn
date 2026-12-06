---
id: tk-c46eb7
type: task
status: open
priority: high
title: Port AWFY Richards macro-benchmark (OS scheduler simulation) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T19:55:58Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? Richards macro-benchmark (OS kernel task scheduler simulation, verified oracle queueCount == 2322 and holdCount == 928) into bench/cross-language/.

Requirements:
- Model the 6 task states, packet queues, and polymorphic handler dispatch faithfully in richards.al using PayloadEnum + Arena<T>/Handle<T> (without hardcoding schedule shortcuts).
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python on steady-state runtime, branch-miss counters, and memory footprint.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
