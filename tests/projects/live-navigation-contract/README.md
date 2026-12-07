# Live navigation contract vectors

Run the offline oracle with `python3 tests/projects/live-navigation-contract/check.py` from the repository root. The test uses the Python standard library.

- `source.al` is a checked canonical program. `facts.json` pins its source digest, IR hash, declaration spans and static sites. The renderer observations and live object tables in that file are synthetic. Each frame lists the sample records it observed, and context overrides model changes between requests.
- `vectors.json` contains query payloads and expected result or error payloads for §8.8. The runner supplies the common schema and base unless a vector overrides them. `guard: true` in an expected result denotes the complete guard made from the request's base and selection and the expected owner row.
- Guard vectors take the guard emitted by a named successful query and recheck it in the chosen context. `dispatch: true` means the precondition passes and the existing verifier may process the proposed edit. The oracle executes no edit.

The fixture presents an instance value, a shared material and a producer function in one window. An opaque hit hides a decal, an overlap preserves two contributors, and incomplete evidence leaves some selections ambiguous. The vectors also cover a raw framebuffer, an unavailable presentation, a paged result becoming stale, a recycled slot and an asset revision changing under the same IR hash.
