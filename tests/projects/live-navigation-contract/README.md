# Live navigation contract vectors

Run the offline oracle with `python3 tests/projects/live-navigation-contract/check.py` from the repository root. The test uses the Python standard library.

- `source.al` is a checked canonical program. `facts.json` pins its source digest, IR hash, declaration spans and static sites. The renderer observations and live object tables in that file are synthetic. Each frame lists the sample records it observed, and context overrides model changes between requests.
- `vectors.json` contains query payloads and expected result or error payloads for §8.8. The runner supplies the common schema and base unless a vector overrides them. `guard: true` in an expected result denotes the complete guard made from the request's base and selection and the expected owner row.
- Guard vectors take the guard emitted by a named successful query and recheck it in the chosen context. `dispatch: true` means the precondition passes and the existing verifier may process the proposed edit. The oracle executes no edit.

The fixture presents an instance value, a shared material and a producer function in one window. An opaque hit hides a decal, an overlap preserves two contributors, and incomplete evidence leaves some selections ambiguous. The vectors also cover a raw framebuffer, an unavailable presentation, a paged result becoming stale, a recycled slot and an asset revision changing under the same IR hash.

`index/` holds the independent facts for the static navigation index (`compiler/crates/al-cli/src/navigation_index.rs`). `base.al` and `edited.al` are canonical programs: the edit renames `Enemy.hp` to `Enemy.health` and moves `clamp` to the end. `expected.json` records every declaration, call site and field access of both, with the canonical source of each site. `check.py` verifies those slices and digests. `cargo test --manifest-path compiler/Cargo.toml -p al-cli --test navigation_index` compares the index with these facts and with `facts.json`, runs the static vectors above, and covers the store: location-independent bytes, recovery from corrupt or mismatched files, reuse of unchanged declarations after the edit, and rollback.
