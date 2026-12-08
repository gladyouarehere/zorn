# Word count

A run-once Zorn program counts case-sensitive UTF-8 words from standard input or one file.
Each output line is `word<TAB>count`, sorted by the UTF-8 bytes of the word. Unicode White_Space
characters separate words; punctuation and all other characters remain part of the word. Text is
not normalized or case-folded. Invalid UTF-8 is reported as an error without partial counts.

Install Zorn into an absolute prefix, then package and install the tool beside it:

```sh
make install PREFIX="$HOME/.local"
sh examples/word-count/install.sh "$HOME/.local"
printf 'café apple café\n' | "$HOME/.local/bin/word-count"
```

For a file, explicitly grant a directory and pass a relative path inside it:

```sh
ZORN_FILES_ROOT="$PWD" "$HOME/.local/bin/word-count" notes/input.txt
```

File components must be regular names under that root; absolute paths, `.` and `..`, symlinks,
and non-regular files are refused. With no argument, input is read from stdin and no file root is
needed. One file argument is supported. Input is read in chunks; memory grows with the current
word and the distinct words and counts, subject to the runtime's allocation limit. Exit status is
0 on success, 1 for an input/output or UTF-8 error, and 2 for incorrect arguments. A failed write
can leave already written output in the destination.
