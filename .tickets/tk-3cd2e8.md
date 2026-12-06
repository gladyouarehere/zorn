---
id: tk-3cd2e8
type: idea
status: cancelled
priority: medium
title: Run ordinary project functions during a build and reuse their results in a live program
created_at: 2026-12-05T17:57:16Z
updated_at: 2026-12-06T19:55:58Z
created_by: release-planning
tags: compile-time, authoring
depends_on:
---

Explore running ordinary, type-checked agentlang functions during compilation. An author could share loops, data types, and library calls between a build and the running application. A separately useful application is driving a project build from agentlang. This is an unversioned idea. DESIGN.md §10.6 defines the Linux 1.0 acceptance criteria.

Try one small example: parse a shipped game level at build time and a user level at run time with the same function. Change an input, rebuild, and inspect the resulting data or source-located error. Record what the author had to write and the time from editing the level to seeing it in the game.

Possible migration use: derive a field mapping from the old and new schemas while building a patch. The existing verifier checks the produced migration, and the host applies it to the actual live state at the normal update point. A rejected patch leaves the running game playable. This is a candidate use case.

Related: tk-df4f0f covers generating registrations from typed command declarations. For design background, see the [compile-time execution example](https://github.com/Ivo-Balbaert/The_Way_to_Jai/blob/main/book/04A_More_info_about_the_compiler.md) and [build example](https://github.com/Ivo-Balbaert/The_Way_to_Jai/blob/main/book/30A_Integrated_build_system.md).

See also tk-41e2a7 for a compile-time field query and a game settings editor example.

## Log
- 2026-12-05T17:57:16Z [release-planning] created
- 2026-12-05T18:11:18Z [agent] updated
- 2026-12-05T18:14:06Z [agent] updated
- 2026-12-06T10:21:58Z [release-review] note: 1.0 review acceptance proposal: implement the same pure parser of a small game-level table at build time and at runtime. Compare the produced bytes, canonical IR and final game state across two checkout locations. Rebuilding after changing a declared input must invalidate just its result. Supply cases for malformed input and a computation exceeding deterministic instruction or memory limits, with diagnostics pointing to the call site and the input. Specify the explicit inputs and how results are verified under §2.3 before proposing language syntax.
- 2026-12-06T19:55:58Z [agent] cancel: Moved unscheduled design idea to DESIGN.md §10.7; .tickets/ holds only actionable work tickets.
