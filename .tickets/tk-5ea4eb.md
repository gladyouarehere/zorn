---
id: tk-5ea4eb
type: bug
status: open
priority: medium
title: Explicitly reject excess client connections in providers/sound/sound.c when CLIENTS_MAX is reached
created_at: 2026-12-06T18:23:53Z
updated_at: 2026-12-06T18:23:53Z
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
