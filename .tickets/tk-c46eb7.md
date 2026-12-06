---
id: tk-c46eb7
type: task
status: open
priority: high
title: Port AWFY Richards macro-benchmark (OS scheduler simulation) across languages
created_at: 2026-12-06T18:17:01Z
updated_at: 2026-12-06T23:06:38Z
created_by: agent
tags: benchmark, awfy, cross-language
depends_on:
---

Port the Are We Fast Yet? Richards macro-benchmark (OS kernel task scheduler simulation, verified oracle queueCount == 2322 and holdCount == 928) into bench/cross-language/.

Requirements:
- Model the 6 task states, packet queues, and polymorphic handler dispatch faithfully in richards.al using PayloadEnum + Arena<T>/Handle<T> (without hardcoding schedule shortcuts).
- Compare against upstream C++, Rust, Java, Go, Node.js, and Python on steady-state runtime, branch-miss counters, and memory footprint.

## Container verification
Run `bench/docker/run.sh test` (zero skips) and the affected workload via `bench/docker/run.sh --cpu N -- COMMAND ...`. Build and run agentlang and all comparison languages in that same container. Add missing SDKs and dependencies to `bench/docker/Dockerfile` in this ticket, not to the host.

## Log
- 2026-12-06T18:17:01Z [agent] created
- 2026-12-06T19:45:03Z [agent] updated
- 2026-12-06T19:55:58Z [agent] updated
- 2026-12-06T23:06:38Z [codex] updated
