# Seeded live-edit game

The default recipe records the seed and expected program and workload digests for each tier. Run this command from the repository root to generate a project.

```sh
python3 bench/live-edit/corpus.py --tier 100k --output /tmp/game-corpus
```

Use `--seed` to generate different rooms and move both edit tasks. The output directory contains the game source, ordered project manifests, a source-reference index, and `workload.json` with the room numbers, player inputs and requested changes. Give the editing agent that directory and the relevant task. Keep the seed recipes, verifier and verification report in the operator workspace.

Build the CLI and host with `make build-compiler`. Use `--play` to run a terminal session or `--verify` to replay the workloads and apply both oracle edits to a paused native cell. Both modes use the full selected project. `AGENTLANG` and `AGENTLANG_HOST` can select an existing toolchain. Generated files are temporary unless `--output` is set.

```sh
python3 bench/live-edit/corpus.py --tier small --play --output /tmp/game-play
python3 bench/live-edit/corpus.py --tier small --verify
python3 bench/live-edit/corpus.py --tier million --verify
```

Collect the two crystals in each room to open the exit. Every room has its own terrain, heat cost, crystal placement, rendering rules and point rewards. The room selector can load any room directly. The live verifier compares the exact framebuffer, player position, stamina and score at each step. It checks that both patches preserve the current scene and verifies each changed route alongside the other route.

The JSON report accounts for nonblank, noncomment source lines, source bytes, project manifest bytes and index bytes. Reachable counts come from the emitted source references. Compiled declaration counts come from the native bundle manifest. Live-state bytes measure the root state's ABI size, including the framebuffer and input queue. A successful replay records the subsystems and outputs actually exercised.

The report tracks source generation, indexing, static checking, native compilation, replay and live edits as individual stages. A tool or resource limit retains the full requested line count and records the stage where verification stopped. The default per-command timeout is 120 seconds and can be increased with `--timeout`. The two large tiers return success on a recorded limit. Ordinary verification failures and any failure at the small tier return a failing exit status.
