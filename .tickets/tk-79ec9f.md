---
id: tk-79ec9f
type: bug
status: done
priority: high
title: Fix GCC-optimized nested counted loop that never terminates
created_at: 2026-12-07T03:11:02Z
updated_at: 2026-12-07T09:00:41Z
created_by: herdr-tk-e03f62
tags: compiler, codegen, confirmed
depends_on: tk-f26e37
---

GCC 16.2.1 in the shared benchmark image generates a nonterminating cell from a finite nested counted loop, while clang 23.1.5 completes and returns the expected value. This was isolated from tk-e03f62; the benchmark uses equivalent checked while loops as a temporary workaround. The cause has not yet been determined.

Reproducer (`repro.al`):

```agentlang
fn crc_table_entry() -> u32 {
    let mut table: [u32; 256] = [0; 256];
    for i in 0usize..256usize {
        let mut c = cast<u32>(i);
        for j in 0usize..8usize {
            if (c & 1u32) != 0 { c = (c >> 1u32) ^ 0xedb88320u32; }
            else { c = c >> 1u32; }
        }
        table[i] = c;
    }
    return table[255usize];
}
assert(crc_table_entry() == 0x2d02ef8du32);
```

In `bench/docker/run.sh -- COMMAND ...`, build a production host in a temporary directory with `make -C runtime BUILD="$tmp/runtime" -j4 all`, then run `CC=gcc AGENTLANG_HOST="$tmp/runtime/agentlang-host" timeout -k 2 10 "$AGENTLANG" --json run "$tmp/repro.al"`. On the observed image this times out (124); the same command with `CC=clang` exits 0. The emitted C compiled at -O0 also returns the expected 0x2d02ef8d; the -O2 GCC build loops while polling. Confirm the current image/compiler versions and minimize further before choosing a fix.

## Owned Files
`compiler/crates/al-codegen-c/`, `tests/conformance/`, and narrowly necessary compiler test/build support.

## Acceptance criteria
- Identify the source of the nontermination and make this finite program finish with the asserted result under both GCC and clang, without weakening checked arithmetic or the safepoint bound.
- Add a regression that actually executes the optimized generated code, including relevant nearby loop boundaries.
- Preserve the generated-code warning, ABI, and defined-behavior invariants.

## Verification
Run `make test-compiler`, and run the reproducer under both GCC and clang in the shared benchmark image; include both results in the completion note.

## Log
- 2026-12-07T03:11:02Z [herdr-tk-e03f62] created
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
- 2026-12-07T05:04:26Z [agent] release: Swarm stopped before completion. Inspect the worker log and registered branch.
- 2026-12-07T07:57:23Z [omp-codex] claimed (ttl=2h)
- 2026-12-07T07:58:16Z [omp-codex] note: Previous swarm log records no completed work; its clean branch contained only unrelated ticket commits. Reusing the stopped worker worktree on a new branch from origin/main; the original branch is retained.
- 2026-12-07T08:06:18Z [omp-codex] note: Reproduced the timeout with GCC 16.2.1 in the shared image. The emitted C uses defined unsigned shifts, bounded indexing and a finite inner loop; GCC -O2 removes the computation and unconditionally calls its safepoint. The same generated C terminates when GCC tree-loop optimization is disabled; moving the inner induction update from the loop body to the C for-loop update clause also terminates, without changing the poll or arithmetic helpers. Preparing that canonical lowering plus optimized GCC/clang regressions.
- 2026-12-07T08:11:46Z [omp-codex] note: The first local commit inherited the repository automation identity and was not pushed. Recreating the verified change on a fresh origin/main branch with the required worktree-local Joe Schmoe identity; the original local branch remains intact.
- 2026-12-07T08:16:59Z [omp-codex] note: Verified topic commit 739381a9d2 on both remotes: original reproducer exits 0 with GCC 16.2.1 and clang 23.1.5 in the shared image; focused conformance, codegen poll, contextual-repeat and while-strip tests pass, including 4096/4097 boundaries. Workspace-wide make test-compiler was not run; focused checks used instead. Release integration is queued behind two coordinated main pushes.
- 2026-12-07T08:20:27Z [omp-codex] release: Fix integrated as 1ecf0f1d2de5701438d43e75d3ed063d5af2c260 on both origin/main remotes. Focused al-codegen-c conformance, poll, contextual-repeat and while-strip tests passed; the original reproducer passed with GCC 16.2.1 and clang 23.1.5 in the shared image. Ticket remains open: its required workspace-wide make test-compiler was not run.
- 2026-12-07T08:20:40Z [omp] claimed (ttl=45m)
- 2026-12-07T08:23:25Z [omp] note: The required workspace compiler gate is blocked by tk-f26e37: origin/main DESIGN.md registers E_PROTOCOL_VERSION and E_TRANSFER_* but al-cli has no matching explain entries. The original loop fix is integrated as 1ecf0f1d2de5701438d43e75d3ed063d5af2c260; previous owner recorded passing focused tests and both optimized compiler reproducers. The workspace gate has not been run in this session.
- 2026-12-07T08:23:25Z [agent] updated
- 2026-12-07T08:23:25Z [omp] release: Blocked on tk-f26e37 before the required workspace compiler gate; integrated fix and focused results are recorded above.
- 2026-12-07T08:52:06Z [codex] claimed (ttl=45m)
- 2026-12-07T08:52:35Z [codex] note: The recorded handoff worktree is clean and its fix commit is already an ancestor of origin/main. Verifying the integrated result against the current origin/main in a separate worktree so the required workspace-wide gate includes the completed prerequisite.
- 2026-12-07T08:59:41Z [codex] note: Original reproducer passed in the shared benchmark image with GCC 16.2.1 and clang 23.1.5 (both exit 0); optimized counted-loop and 4096-boundary conformance tests also pass. Full make test-compiler is running against origin/main with an explicit worktree host.
- 2026-12-07T09:00:41Z [codex] done: Fix integrated as 1ecf0f1d2de5701438d43e75d3ed063d5af2c260. Full make test-compiler passed on origin/main with AGENTLANG_HOST set to the worktree host. Original reproducer passed in the shared benchmark image with GCC 16.2.1 and clang 23.1.5 (both exit 0); optimized loop boundaries and safepoint tests passed.
