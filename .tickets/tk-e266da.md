---
id: tk-e266da
type: task
status: in_progress
priority: high
title: Add host-side atomic observation guard and window watermark
created_at: 2026-12-08T09:02:18Z
updated_at: 2026-12-08T09:03:15Z
created_by: swarm/omp
model: openai-codex/gpt-6.1-terra
claimed_by: swarm/omp-host-guard
claimed_host: host-8e5fd4159b34
claim_token: 7ca7932f
claimed_at: 2026-12-08T09:02:18Z
lease_until: 2026-12-08T09:47:18Z
workspace_branch: agent/tk-e266da-omp
tags: live-edit-loop, sandbox-showcase
depends_on: tk-627f38, tk-288af1
---

Implement the host half of tk-ace392. DESIGN §8.8 requires a frame check at the serialized mutation gate; a trusted frontend responder performs the exact lookup while the host cell thread is held. Own runtime/src/host.c, runtime/src/unit.c, runtime/include/zorn_host.h, runtime/include/zorn_capture.h, providers/window/client.inc, targeted runtime tests and the DESIGN.md amendment. Do not edit the Rust frontend.

Private protocol: an inherited connected AF_UNIX SOCK_SEQPACKET descriptor named ZORN_OBSERVATION_GUARD_FD is validated, consumed, marked close-on-exec and owned by one standalone host. Optional positive `frame_guard_nonce` on exec and patch is checked only after base and artifact gates and immediately before mutation/trial. Host sends the nonce as one native-endian u64, waits at most one second, and receives exactly three native-endian u64s `[nonce,status,sequence]`: status 0 refuses, status 1 accepts, sequence 0 is ordinary retained-frame policy, nonzero requires strict raw latest-accepted comparison. Reject replay/non-increasing nonces; malformed, timeout or lost channel permanently invalidates it. A refusal is E_NAVIGATION_STALE_SELECTION, details.reason frame, before mutation. Ordinary exec/patch without the parameter is unchanged; eval must not silently accept the guard.

For strict mode, compare the nonzero sequence on the same cell thread to the currently observed raw window resource arena `zorn_window_arena_t.seq`, validating resource table, handle generation, live slot and aux fd. No caller path/fd or capture/presentation counter may substitute. Successful enqueue including failed trials advances it; EAGAIN/failed sends do not. Add standalone read-only `observation_watermark` RPC requiring base_ir_hash and base_generation, returning `{sequence:u64}` only for the matching base and live opted-in observed raw window, for frontend stale selection checks. Stale base uses existing E_UNIT_STALE_BASE; unavailable observations fail closed.

Add a DESIGN §11 A107 amendment and §2.3/replay/lifecycle analysis: provider final lookup while the host owns the serialized cell thread is the frame-gate linearization point; close/eviction before it refuses, while later close is ordered after it. No ambient cell authority or escaping borrow is introduced. Test success, stale, dropped/timeout/malformed/replay and strict watermark behavior for state and patch gates; ordinary retained-frame and existing base/state guards remain intact. Run only a focused host test after edits; do not run full gates. Commit with the required identity using eval commit, immediately verify author+committer and push your topic branch; leave this ticket claimed for coordinator integration.

Verification: build and run the focused runtime guard test you add, plus any directly affected host/unit test executable.

## Log
- 2026-12-08T09:02:18Z [swarm/omp] created
- 2026-12-08T09:02:18Z [swarm/omp-host-guard] claimed (ttl=45m)
