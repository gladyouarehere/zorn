---
id: tk-eb4fd9
type: bug
status: done
priority: high
title: Bind packaged native binaries to their recorded digest before launch
created_at: 2026-12-06T22:04:17Z
updated_at: 2026-12-07T08:24:31Z
created_by: codex
model: openai-codex/gpt-6.1-terra
tags: packaging, integrity
depends_on:
---

Package bundle_hash covers generated.c, not the prebuilt cell-*.so (DESIGN.md §6). agentlang run accepts the prebuilt binary from a package without a recorded binary digest, so replacing or corrupting only that file is not detected by input, IR, or bundle_hash checks. Define and implement a compatible package metadata rule for the binary byte digest and verify the bytes actually handed to the host before execution; do not claim authenticity from a checksum. Include E2E cases for a valid package, a modified .so, and packages produced before the metadata change, plus the standalone package test command: sh tests/e2e/linux-language/package.sh.

## Log
- 2026-12-06T22:04:17Z [codex] created
- 2026-12-07T04:42:18Z [swarm/codex] claimed (ttl=30m)
- 2026-12-07T04:43:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:44:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:45:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:46:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:47:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:48:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:49:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:50:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:51:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:52:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:53:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:54:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:55:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:56:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:57:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:58:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T04:59:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:00:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:01:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:02:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:03:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:04:19Z [swarm/codex] heartbeat (ttl=30m)
- 2026-12-07T05:04:35Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T08:10:25Z [omp] claimed (ttl=45m)
- 2026-12-07T08:13:31Z [omp] note: §10.6.9/A70 specifies v1 packages without a binary digest and does not define backward compatibility for a digest. I will add a v2 descriptor with a required binary SHA-256; v1 remains rebuildable and runs by rebuilding from verified recorded inputs rather than executing its unchecked native binary. A checksum detects mismatch, not publisher authenticity. The verified v2 bytes will be copied into private scratch before host launch.
- 2026-12-07T08:20:00Z [omp] note: Implemented v2 binary digests and private-copy verification; v1 launches rebuild checked source. Passed sh tests/e2e/linux-language/package.sh (including modified native binary, legacy and detached live packages) and the CLI live_run_bundle_without_recompiling test. Next: commit, push and integrate.
- 2026-12-07T08:24:31Z [omp] done: Integrated as 1d829db71d46f3fd92414e2330b20812f95211b4; sh tests/e2e/linux-language/package.sh and cargo test -p al-cli --test cli live_run_bundle_without_recompiling pass.
