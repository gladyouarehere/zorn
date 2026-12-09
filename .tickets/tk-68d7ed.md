---
id: tk-68d7ed
type: bug
status: open
priority: low
title: x--; reports E_PARSE_UNEXPECTED_TOKEN instead of E_PARSE_NO_INCREMENT
created_at: 2026-12-09T16:21:52Z
updated_at: 2026-12-09T16:21:52Z
created_by: claude
model: claude-opus-5-5
tags: parser, diagnostics, confirmed
depends_on:
---

Found while writing zorn doc (tk-599412). `x++;` gets E_PARSE_NO_INCREMENT with a fix, but `x--;` only gets the generic E_PARSE_UNEXPECTED_TOKEN ("Expected expression, found ;").

Reproduction: `printf 'let mut x = 1;\nx--;\nprintln("a");\n' > b.zorn && zorn --json check b.zorn` -> first code E_PARSE_UNEXPECTED_TOKEN.
Expected: E_PARSE_NO_INCREMENT with the fix `x -= 1;`. Verify: zorn-syntax parser test for both `x++` and `x--`.

## Log
- 2026-12-09T16:21:52Z [claude] created
