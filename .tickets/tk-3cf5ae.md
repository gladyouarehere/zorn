---
id: tk-3cf5ae
type: idea
status: cancelled
priority: medium
title: Explain generated declarations at their source before a live edit
created_at: 2026-12-06T10:21:53Z
updated_at: 2026-12-06T19:55:58Z
created_by: release-review
tags: metaprogramming, authoring, diagnostics
depends_on:
---

Explore a source-provenance view for the existing A68 command dispatcher and A73 element-specialized libraries. With two handlers or specializations, an author can select one generated declaration and see its originating item, instantiation and inferred capabilities, then see which ordinary declaration a one-line edit affects. Start with the existing command and collection examples.

Propose a read-only structured output with project-relative source locations, stable ordering and a golden fixture that follows a handler rename and the same project after relocation. Reuse checked declarations and keep location details outside canonical IR and schema hashes. Compare the time to explain a rejected generated call with today's pack and diagnostics. Apply DESIGN.md §2.3 before admitting any new language or CLI surface.

## Log
- 2026-12-06T10:21:53Z [release-review] created
- 2026-12-06T19:55:58Z [agent] cancel: Moved unscheduled design idea to DESIGN.md §10.7; .tickets/ holds only actionable work tickets.
