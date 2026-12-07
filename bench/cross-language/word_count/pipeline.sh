#!/bin/bash
# Materialize the token stream so wc and sort examine exactly the same words.
set -euo pipefail
export LC_ALL=C.UTF-8
# Conversion through UTF-16LE also rejects scalars beyond U+10FFFF; glibc's
# UTF-8-to-UTF-8 fast path alone accepts some of them.
iconv -f UTF-8 -t UTF-16LE "$1" | iconv -f UTF-16LE -t UTF-8 | gawk -f "$(dirname "$0")/tokenize.awk" > "$2"
wc -l < "$2" > "$3"
LC_ALL=C sort "$2" | uniq -c | LC_ALL=C sed -E 's/^ *([0-9]+) (.*)$/\2\t\1/'
