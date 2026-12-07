---
id: tk-5ea4eb
type: bug
status: done
priority: medium
title: Explicitly reject excess client connections in providers/sound/sound.c when CLIENTS_MAX is reached
created_at: 2026-12-06T18:23:53Z
updated_at: 2026-12-06T23:57:21Z
created_by: agent
tags: sound, providers, runtime
depends_on:
---

In providers/sound/sound.c (lines 145-156), when all CLIENTS_MAX (16) worker slots are busy, the server sets nfds = 0 and stops polling the listening socket. Because listen(server, CLIENTS_MAX) still accepts connections into the kernel backlog, a 17th client's al_sound_open appears to succeed while writes silently queue unread until the socket buffer fills.

Acceptance criteria:
- Mirror providers/window/window.c: accept incoming connections even when all CLIENTS_MAX slots are occupied, verify SO_PEERCRED, and immediately reject/close excess connections (or send an explicit busy status) so callers observe failure promptly.
- Add a regression test in tests/e2e/linux-language/sound.sh verifying clean behavior at CLIENTS_MAX + 1 concurrent clients.

## Log
- 2026-12-06T18:23:53Z [agent] created
- 2026-12-06T23:40:20Z [herdr-tk-5ea4eb] claimed (ttl=1h)
- 2026-12-06T23:43:13Z [herdr-tk-5ea4eb] note: Sound capacity regression timed out on the original provider and passed with the fix, including PCM capture from all 16 admitted clients. Strict GCC and Clang provider builds passed. Standalone and shared Docker verification running on agent/herdr-tk-5ea4eb-UINCpV.
- 2026-12-06T23:57:21Z [herdr-tk-5ea4eb] done: Fix 7a471dca1517962f63b22c517e1567b14c4a72f5 integrated in 30736d1856cbafd38c0968a7f93d8fb208892af3 on Codeberg and GitHub main. Capacity regression timed out before the fix and passed afterward, including with a Clang ASan/UBSan provider. Strict GCC and Clang builds and bench/docker/run.sh test (15 passed, zero skips) passed. After merging concurrent main updates, sound.sh passed with ordinary and sanitizer hosts; window.sh, game.sh, maps.sh, tool.sh, and isolated tune.sh passed. Initial make test and make asan runs hit parent-revision word-count warnings; the initial asan run also missed the edit-to-visible timing budget. Word-count and all timing budgets passed on the integrated revision.
