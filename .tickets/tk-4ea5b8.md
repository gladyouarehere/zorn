---
id: tk-4ea5b8
type: task
status: done
priority: medium
title: Provide a TextMate grammar for GitHub Linguist to recognize Zorn
created_at: 2026-12-12T04:41:58Z
updated_at: 2026-12-12T04:49:36Z
created_by: codex
depends_on:
---

GitHub Linguist requires a TextMate grammar for a new language. Provide an MIT-licensed source.zorn grammar for .zorn programs and patches in a discoverable location. Base it on DESIGN.md and the shipped lexer. Document how to use it and the distinction between local highlighting and GitHub recognition. Avoid ineffective Linguist overrides. Upstream acceptance depends on independently demonstrated usage.

## Owned Files
- syntaxes/zorn.tmLanguage.json
- syntaxes/README.md (if needed)
- README.md (link only)

## Acceptance criteria
- The grammar identifies .zorn only, covers standard tokens, declarations, borrows and patch syntax, and uses the existing project license.
- Verify representative programs and patches with a TextMate tokenizer, including comments, escape sequences, ranges and version hashes. Verify compatibility with Linguist's grammar parser when available.

## Verification
- jq -e '.scopeName == "source.zorn" and .fileTypes == ["zorn"]' syntaxes/zorn.tmLanguage.json
- Exercise the grammar with vscode-textmate and vscode-oniguruma against tests/conformance/syntax/pass/*.zorn and examples.
- git diff --check

## Log
- 2026-12-12T04:41:58Z [codex] created
- 2026-12-12T04:42:03Z [codex] claimed (ttl=45m)
- 2026-12-12T04:49:36Z [codex] done: Integrated in 05d34b88dee54b7116ad9b4442c83ddc34524db7. Checked grammar metadata with jq, git diff --cached --check, vscode-textmate 9.4.1 and vscode-oniguruma 2.0.1 over 910 files and 29 focused assertions. Tested a local Linguist draft using script/update-ids, script/add-grammar and the blob, language, language_id, samples, grammars and pedantic tests (1,839 passed). Local github-linguist counted 832 Zorn files (8.59%). Upstream registration is separate and still lacks the required evidence of distributed public usage.
