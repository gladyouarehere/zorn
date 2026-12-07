---
id: tk-a357be
type: task
status: done
priority: medium
title: Play short PCM effects on Linux
created_at: 2026-12-05T17:31:12Z
updated_at: 2026-12-06T02:57:30Z
created_by: release-planning
tags: linux-1.0, sound
depends_on: tk-9638dc, tk-6c8180
---

DESIGN.md §10.6 and A59 define the Linux 1.0 target.

## Owned Files
providers/ (optional Linux adapters) and runtime/platform/ for the import declarations. Own the sound cases and tests/e2e/linux-language/sound.sh. Shared DESIGN.md touch for exact feature semantics and registered diagnostics where needed.

## Acceptance
Feed generated PCM to a separately linked provider, assert exact frames against a test sink and record audible playback on Linux. Bound queued data, handle device loss and release resources on close.

## Verification
Provide and run sh tests/e2e/linux-language/sound.sh from the repository root.

## Log
- 2026-12-05T17:31:12Z [release-planning] created
- 2026-12-05T17:32:58Z [agent] updated
- 2026-12-06T02:35:01Z [codex-sound] claimed (ttl=45m)
- 2026-12-06T02:38:21Z [codex-sound] note: The ticket names a separately linked provider, but the current platform registry is a closed table in runtime/src/platform.c and there is no provider-loading interface. I will keep the runtime dependency-free: a narrowly registered nonblocking Unix-socket client uses host-owned resource handles, while a separately built Linux sound process owns the audio library and bounded playback queue. This requires minimal shared registry touches in runtime/src/platform.c in addition to the owned manifest. Device loss and emitted audio remain external effects; close/rollback follow A71. The socket path is selected by the trusted launcher, not the cell.
- 2026-12-06T02:46:17Z [codex-sound] note: The fixed runtime registry also has a platform-table test with a literal capability list and a dispatch loop. Updated those existing assertions to include sound; the sound-specific behavior is exercised by the ticket-owned E2E script.
- 2026-12-06T02:50:40Z [codex-sound] heartbeat (ttl=45m)
- 2026-12-06T02:50:50Z [codex-sound] note: A Linux speaker-monitor capture of the generated tone contained 56,160 stereo frames and a 440 Hz component of amplitude 273.6 (signed 16-bit scale); the capture was transient. The default production build is refused because the installed libc build ID has no reviewed native-stack profile; the independently qualified ASan/UBSan host ran the sound E2E proof without a qualification bypass.
- 2026-12-06T02:57:01Z [codex-sound] heartbeat (ttl=45m)
- 2026-12-06T02:57:30Z [codex-sound] done: Integrated as 66d5d4a558; sound, resources and FFI E2E pass on the qualified ASan/UBSan host; platform/capability tests and PCM loopback pass. The regular host is unqualified on this libc build.
