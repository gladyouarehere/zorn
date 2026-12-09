---
id: tk-ba75de
type: task
status: done
priority: high
title: Compile header-backed trusted native bindings written in Zorn
created_at: 2026-12-09T14:16:39Z
updated_at: 2026-12-09T14:33:52Z
created_by: omp-ffi
depends_on:
---

Implement a generic trusted Zorn binding module for the standalone native adapter. Use native C header types and the target compiler, not SDL-specific builtins or pasted C. Express C structs/unions and fields, pointers/out args/null, scalar and string values, function calls, control flow and callback registration. Read binding sources as selected trusted inputs; no managed bypass. Test an independently linked library, plus SDL3 app at integration.
## Owned Files
compiler/crates/zorn-cli/src/{native_project,project_input,pipeline}.rs and new native binding parser/lowering module and focused tests; related CLI call sites if necessary.

## Log
- 2026-12-09T14:16:39Z [omp-ffi] created
- 2026-12-09T14:16:40Z [omp-ffi-binding] claimed (ttl=2h)
- 2026-12-09T14:19:18Z [omp-ffi-binding] note: DESIGN ambiguity resolved by A110 in integration: operator-trusted standalone ABI conversion only; callback uses a permanent native entry and a separate, stateless verified invocation, never active cell state. A109 managed/store exclusions remain.
- 2026-12-09T14:33:52Z [omp-ffi-binding] done: Integrated in 25348b6 on origin/main. Focused native binding, codegen and patch-generation Cargo cases, test_host/test_store, SQLite live callback E2E and real SDL3 GPU window passed. Release host qualified. Sanitized qualification finding tracked separately in tk-76181e; no full gates run.
