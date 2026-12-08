---
id: tk-de0a6c
type: task
status: open
priority: high
title: Exercise production live edits on the large corpus and quantify where the second goes
created_at: 2026-12-07T04:07:28Z
updated_at: 2026-12-08T05:56:22Z
created_by: codex
model: openai-codex/gpt-6.2-astra
handoff_reason: released
handoff_by: swarm/omp
tags: live-edit-loop, intent-bench
depends_on: tk-766373, tk-ff1a53, tk-3d5448, tk-db70de, tk-fece9e
---

Run the same blind instance, code and layout-changing operations at increasing compiled sizes against live processes. Use the managed two-principal route for supported source edits and local operator mode separately. This establishes a baseline even before incremental optimizations land.

## Owned Files
- bench/live-edit/scale_run.py, scale-results schema/config and tests (new)
- bench/live-edit/PROTOCOL.md: scaling profile

## Acceptance Criteria
- For small/100k/1M real checked lines measure cold index, warm query, local body edit, high-fanout edit, migration and lookup after index invalidation. Report the full timing decomposition, transfer bytes, affected definitions, peak RSS/disk, missed frames/input and cold vs warm caches. Cross-check migration phase definitions against tk-d9c714, do not reproduce its microbench.
- A new query must not load all source into the agent context. Cold complete validation is the correctness control. Both small-scope and recompilation-heavy cases must report actual correct behavior in the same process, with stale-base and resource-pressure refusals scored.
- Record unsupported/failed tiers, limits, costs of building the index and number of successful ≤1 s edits, by class. Keep resource-intensive profiles separate from normal CI; no target adjusted after the run.

## Verification
- `python3 bench/live-edit/scale_run.py --profile smoke`
- `python3 bench/live-edit/scale_run.py --profile million`

## Log
- 2026-12-07T04:07:28Z [codex] created
- 2026-12-08T04:28:38Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T04:29:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:30:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:31:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:32:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:33:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:34:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:35:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:36:00Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:36:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:37:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:38:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:39:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:40:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:41:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:42:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:43:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:44:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:45:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:46:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:46:55Z [swarm/omp] note: DESIGN §8.8.3 denies delegated frame queries and does not provide managed exec, call or tick; its private wire-3 backend explicitly refuses navigation with E_UNKNOWN_METHOD/navigation_unavailable (tk-329396). I interpret the requested managed rows as the same frozen blind requests through the authorized delegated stream: record unsupported/refused operations and any observed limit without substituting the operator socket, exposing the full source, or presenting them as successes. Local operator trials remain separate.
- 2026-12-08T04:47:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:48:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:49:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:50:01Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T04:50:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:51:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:52:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:53:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:54:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:55:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:56:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:56:53Z [swarm/omp] note: The current corpus generator and its checked-in seed digests disagree after the language rename (small seed actual f11b0b43/10853a2b versus recorded 984a5673/8edea5eb); filed tk-87c54f outside this ticket. The scaling plan will pin the generator bytes and seed before generation, then pin each actual generated program/workload digest before either live route, rather than silently accepting the stale historical recipe as a current oracle.
- 2026-12-08T04:57:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:58:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T04:59:35Z [swarm/omp] note: Operator user-manager smoke passed on the 1,041-line corpus: local state/body/fanout/migration 0.831/1.902/1.738/1.600 s, both local stale-base and 1-byte input-quota refusals passed; same local host remained alive and logical monitor observed no missed frames or inputs in this sample. Managed two-principal body/fanout/migration 1.376/1.563/1.478 s; stale navigation refusal passed; state edits and wire-2 transfer quota are explicitly unsupported by the delegated API. Full report /tmp/zorn-scale-smoke-operator-de0a6c.json. Unit tests: 10 passed. Million profile running with the same frozen settings.
- 2026-12-08T04:59:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:00:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:01:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:02:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:03:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:04:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:05:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:06:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:07:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:08:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:09:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:10:08Z [swarm/omp] note: Committed and pushed topic a4c3bfd01d4377d1a40b9655bc3e0f8ec2953c33 to both configured origin push destinations; author and committer verified. The requested million profile remains running. Codeberg and GitHub main are currently divergent (reported by the tk-87c54f worker); I will not force either branch or mark this ticket done before safe integration.
- 2026-12-08T05:10:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:11:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:12:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:13:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:14:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:15:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:16:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:17:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:18:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:19:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:20:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:21:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:22:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:23:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:24:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:25:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:26:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:27:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:28:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:29:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:30:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:31:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:32:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:33:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:34:38Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:34:46Z [swarm/omp] release: Topic commits a4c3bfd01d and ba5f370b65 are pushed to both origin destinations, but not integrated: Codeberg and GitHub main are divergent. After the last edit, 12 scaling unit tests and the operator-session smoke passed. The full million profile (on the preceding worker profile) checked 1,100,299 lines but exited 1: the local build hit its 120 s limit; at 110,200 lines local state/body/fanout and stale/quota controls succeeded, while migration hit 120 s and managed bootstrap exhausted its 64 MiB reservation. Follow-up runs on the final expanded, predeclared managed profile at 100k and million both reached the 120 s bootstrap limit; no large managed edits or managed quota control were observed. Evidence: /tmp/zorn-scale-million-de0a6c.json, /tmp/zorn-scale-smoke-final-de0a6c.json, /tmp/zorn-scale-managed-100k-final-de0a6c.json, /tmp/zorn-scale-managed-million-final-de0a6c.json. Managed wire-3 navigation remains blocked by tk-329396. Do not mark done until main is reconciled, integrated, and required
- 2026-12-08T05:36:32Z [swarm/omp] claimed (ttl=45m)
- 2026-12-08T05:38:08Z [swarm/omp] release: Preserved the full scaling, final smoke, and expanded-budget managed limit reports in bench/live-edit/scale-results/linux-2026-12-08.tar.gz; evidence commit 7ce86aaed70be9309cea70081b0cdf470289ee4f is pushed to both topic remotes. After the last edit, all 12 scaling unit tests and archive integrity checks passed. The earlier full million profile and final expanded managed checks reported the 120 s limits documented in PROTOCOL.md. Codeberg and GitHub main remain divergent, so this topic is not integrated and the ticket is not closed.
- 2026-12-08T05:39:24Z [swarm/omp] note: The production path does not expose isolated verification, C generation/compilation, snapshot, migration and publication intervals; the archived scaling report marks those unavailable rather than substituting the tk-d9c714 microbenchmark. Filed concrete prerequisite tk-fece9e for production phase telemetry. The requested one-second threshold and frozen trial plans were not changed.
- 2026-12-08T05:42:59Z [swarm/omp] claimed (ttl=30m)
- 2026-12-08T05:43:54Z [swarm/omp] heartbeat (ttl=45m)
- 2026-12-08T05:43:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:44:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:45:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:46:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:47:27Z [swarm/omp] note: Both configured origin main heads now agree. Current main includes private wire-3 navigation (tk-329396), but the inherited scaling runner sends wire-2 inline verify/submit parameters on its wire-3 route; those edits would fail after bootstrap. Correcting the runner to upload, seal, verify, submit and release bounded wire-3 patches before integrating; frozen one-second budget and historical evidence remain unchanged.
- 2026-12-08T05:47:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:48:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:49:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:50:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:51:25Z [swarm/omp] updated
- 2026-12-08T05:51:25Z [swarm/omp] note: Private wire-3 navigation is now present; a real two-principal small-corpus wire-3 exercise verified local-body, high-fanout and schema edits and both stale-base and transfer-quota refusals in one live host. Full per-phase production timing still requires tk-fece9e, now an explicit dependency; the archived million run remains bounded by its original limits and is not being re-run.
- 2026-12-08T05:51:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:52:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:53:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:54:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:55:59Z [swarm/omp] heartbeat (ttl=30m)
- 2026-12-08T05:56:22Z [swarm/omp] release: Integrated scaling benchmark as 4a3f25a5a9a46a779f3052295155f4c37587b033 on both main remotes. After the last code edit: 13 scaling unit tests, standard operator-session smoke, and a real small-corpus wire-3 check passed; wire-3 body, fanout, migration, stale-base and quota cases passed. The archived million profile records the original 120 s limits. Full production phase decomposition is unavailable and remains blocked on explicit prerequisite tk-fece9e; ticket not closed.
