---
id: tk-ce826b
type: task
status: done
priority: high
title: Exercise sandbox confirmed-frame edits on a real host
created_at: 2026-12-08T09:27:50Z
updated_at: 2026-12-08T10:09:36Z
created_by: swarm/omp
depends_on: tk-627f38, tk-288af1, tk-e266da, tk-249c81
---

Add focused real-host native coverage in examples/sandbox/pick/frontend/src/native_tests.rs and update tests/e2e/linux-language/sandbox-frame-association.sh to run it. Launch the sandbox with both private Capture and FrameGate channels; attest only the exact known test renderer base. Bind captured IDs to typed owners and use Session::locate/edit to demonstrate car instance override, shared trunk material, sun producer, and refusal without mutation after a newer accepted frame or closed window. Derive target points from the confirmed captured depth-tested IDs, never fabricated rectangles or pixels. Existing X11 occlusion/movement/confirmation test must continue to run. Acceptance: all listed scopes and stale/closed paths are exercised through the live host and provider. Verification: sh tests/e2e/linux-language/sandbox-frame-association.sh. Skip full gates per owner; shared follow-ups are tk-e28c72, tk-23151d, tk-a917ac, tk-6600d0, tk-c86e2b, tk-742736.

## Log
- 2026-12-08T09:27:50Z [swarm/omp] created
- 2026-12-08T09:27:50Z [swarm/omp-sandbox-native] claimed (ttl=45m)
- 2026-12-08T09:58:37Z [swarm/omp-sandbox-native] heartbeat (ttl=45m)
- 2026-12-08T10:09:36Z [swarm/omp-sandbox-native] done: Integrated as 5c52c100981733372c9bc3f05d0dcdbbe239e845; isolated Xvfb native_tests::sandbox_guarded_observation_edits passed after integration, covering instance/shared/producer edits and closed windows. Full gates skipped per owner: make test-compiler, make test, make asan, make fuzz-smoke, make test-managed, and make -C runtime test asan check-compilers.
