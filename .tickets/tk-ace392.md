---
id: tk-ace392
type: bug
status: open
priority: high
title: Enforce retained-frame and last-accepted guards at mutation dispatch
created_at: 2026-12-08T07:42:32Z
updated_at: 2026-12-08T07:42:32Z
created_by: swarm/omp
model: openai-codex/gpt-6.1-terra
tags: sandbox-showcase, live-edit-loop
depends_on: tk-627f38, tk-288af1
---

## Problem
DESIGN.md §8.8 requires a guarded edit to revalidate its retained frame and selection at the mutation gate, serialized with state and generation changes. `Session::edit` in `compiler/crates/zorn-cli/src/observation_edit.rs` calls `select` before enriching and compiling the edit; `observation_edit/apply.rs` subsequently submits `exec` or `patch` with base and state guards, but no frame guard. The provider can evict the selected presentation or close the window during compilation, allowing mutation after the selected frame has expired.

The sandbox also requires a stricter last-accepted-frame policy. Capture mailbox snapshots can be dropped on contention or overflow, so neither the latest captured sequence nor the latest confirmed presentation proves the latest successful submission. The host-owned per-window sequence is the authoritative success watermark, independent of rollback and evidence delivery. Sampling it client-side and submitting an edit later is a check-then-act race.

## Scope
Provide bounded, authorized frame-guard validation at the actual standalone host mutation gate for observation-guided state units and producer patches. Preserve the general §8.8 rule that a newer presentation does not invalidate a still-retained frame; the sandbox explicitly opts into its tighter last-accepted policy. For that policy, expose the authoritative per-window successful-submission watermark even when observation evidence is dropped, and compare the selected sequence atomically with the action on the cell thread. Use a provider pin/lease or equivalent serialized validation for retention; do not substitute a client-side requery for the gate. Amend DESIGN.md §11 with §2.3 admission if a new host/provider contract is needed.

## Acceptance
- Deterministically evict the selected frame or close/lose the observation after locate but before dispatch. Both state and producer edits return E_NAVIGATION_STALE_SELECTION reason frame and perform no mutation.
- Under the opt-in sandbox policy, a newer successful submission makes an older selection stale even when the new evidence is dropped for contention or size, before provider confirmation, and if submission occurs during edit compilation. EAGAIN does not advance the watermark.
- Rollback, same-IR generation changes, restart, window replacement and sequence exhaustion cannot reuse a guard or watermark. Ordinary retained-frame edits remain valid across newer presentations when the stricter sandbox policy is not requested.
- Existing object, owner, old-value, scope and generation checks remain atomic and existing capability boundaries are unchanged.

## Verification
- cargo test --manifest-path compiler/Cargo.toml -p zorn-cli --test observation_edits
- sh tests/e2e/linux-language/frame-pick.sh
- Add a focused native sandbox test for the last-accepted watermark and concurrent dispatch race.

This is a prerequisite of tk-64093b; do not make it depend on that ticket.

## Log
- 2026-12-08T07:42:32Z [swarm/omp] created
