---
id: tk-8bd53a
type: task
status: open
priority: medium
title: Map every benchmark family to a fast C selector or an explicit qualification-only reason
created_at: 2026-12-08T14:36:31Z
updated_at: 2026-12-08T14:36:31Z
created_by: omp-perf-planning
model: openai-codex/gpt-6.2-astra
tags: performance, c-parity, fast-bench, catalog
depends_on: tk-c08607
---

The project already has many long bench/cross-language matrices plus live-edit, storage, Linux application, frontend and release qualification runners. Make it clear what an agent should actually run on an edit. This is a bounded documentation/catalog audit, not a request to execute or replace those matrices.

## Owned Files
bench/README.md (a compact index or single link), bench/cross-language/README.md only if a stale iteration example needs pointing at that index. Work only in a dedicated section; no change to the workloads, shared runner, release gates or other tickets.

## Acceptance
- Inventory every existing benchmark family on the integrated branch. Map each to its implemented cheap C selector, its already-filed fast-bench ticket and intended selector (clearly labelled planned), or a concrete reason that pure C runtime parity would be an unfair metric (e.g. live migration or cold storage durability qualification). Distinguish application startup/I/O from CPU throughput; never label a C++ or unchecked row C.
- Give the copyable baseline → one change → same pinned-core comparison command and the <60 s command-to-JSON bound (target 3–10 s warm). Link rather than duplicating the focus protocol; no 10–20 minute command is an iteration recommendation. Where no equivalent fast lane exists for a meaningful C-comparable workload, identify its actual fixture, C source or missing C reference, correctness oracle and concrete sub-minute reducer. Check for an existing ticket before filing a missing, actionable adapter task; no idea tickets and no mechanical one-ticket-per-language expansion.
- Mark a point ratio <=1 as a workload result, not a universal language claim. Keep the existing long jobs as explicit manual release/qualification runs, not prerequisites for each edit or this ticket. Do not promise future selectors already exist.

## Verification
Cross-check paths/selector names against bench/steady/focus.py, the case list and the upstream bench/cross-language runners, and ticket IDs against `agenticket show`. Confirm examples run only the named case or the cheap catalog listing (`bench/docker/run.sh focus -- --list`); never run a full suite to write the index.

## Log
- 2026-12-08T14:36:31Z [omp-perf-planning] created
