---
id: tk-a7c1d6
type: bug
status: open
priority: low
title: formatter_projects checks native-math with the base platform (E_EXTERN_UNKNOWN)
created_at: 2026-12-09T16:44:36Z
updated_at: 2026-12-09T16:44:36Z
created_by: claude
model: claude-opus-5-5
tags: tests, cli, native
depends_on:
---

cargo test --locked -p zorn-cli --test formatter_projects fails in corpus_and_example_projects_keep_their_ir_hash: it checks every examples/**/*.zornproj with pipeline::check on the base platform, but examples/native-math/math.zornproj (added in 8d6bc01, A109) declares project-defined imports such as twice that only Platform::with_native resolves, so the check reports E_EXTERN_UNKNOWN 'platform does not provide import twice'. compiler/crates/zorn-cli/tests/formatter_projects.rs was not updated with the native example. Fix: check native projects (manifest with native) through the native platform path or skip them in this formatter identity test with a comment. Found while running the zorn-cli tests for tk-599412 (unrelated change). Verify: cd compiler && cargo test --locked -p zorn-cli --test formatter_projects

## Log
- 2026-12-09T16:44:36Z [claude] created
