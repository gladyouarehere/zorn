# Regex state machines and source lexer

This suite compares hand-written Thompson-NFA and DFA regular-expression
matchers and a programming-language lexer in Zorn, C, C++, Rust, Zig, Go,
Java (OpenJDK HotSpot), Node.js (V8) and Python. Separately, it measures the
regular-expression engines of the C library, C++, Go, Java, Node.js and Python
as controls. These engines use different algorithms from the measured
state machines, so their results are reported apart. Rust's regex engine is a
crate, not part of the standard library; Zig and Zorn have no regex engine.

Every implementation is built in the same
[benchmark container](../../docker/README.md); a missing toolchain or a failed
check is an error. Choose an available CPU from `taskset -pc $$`:

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/regex_lexer_bench.py \
  --cpu 5 --rounds 1 > regex-lexer-run.json
```

By default the run covers four patterns over a 10 MiB request log in both
matcher modes, two pathological patterns over 256 KiB and 1 MiB inputs, and the
lexer over 10 MiB of generated source. `--sizes`, `--pathological-kib`,
`--workloads`, `--patterns`, `--modes`, `--no-controls` and `--rounds` select
a subset; see `--help`.

The [verification run](../regex-lexer-verification-run.json) covers the
default matrix with one round on one pinned CPU on 8 December 2026. Other
container work was running on the shared host. It shows that every port and
control was built in the container and matched the oracle. Its timings are not
a comparison of performance. It was recorded before the branch was rebased.
Its source hashes match the integrated files, except this README. A round starts a fresh process for every
implementation and case. The order of implementations rotates between cases
and rounds. The Python ports take minutes on the default sizes.

## Regex matching

The runner compiles each pattern to a Thompson NFA (`oracle.py`) and writes
it as a program file. The ports load the program and search the input. Pattern
parsing is not measured, but loading the program is. Lines are the segments
of the input separated by `\n`. A final `\n` does not start another line.
Empty lines count. A line matches if any substring of it matches the pattern
(unanchored search, like `grep -c`). Every port prints the number of lines,
the number of matching lines, and the sum of the 1-based numbers of the
matching lines.

**Program file.** It starts with the ASCII bytes `ZRX1`, followed by the
instruction count *n* (1–65535) and the start instruction, both as
little-endian `u16`. Then come *n* instructions of 8 bytes each:
`op, lo, hi, 0, x (u16 LE), y (u16 LE)`. `op` 0 is MATCH. `op` 1 is RANGE:
the instruction consumes a byte `c` with `lo <= c <= hi` and continues at `x`.
`op` 2 is SPLIT, which continues at both `x` and `y`. `op` 3 is JMP, which
continues at `x`. A port rejects a bad magic, a length other than `8 + 8n`,
an unknown `op`, or a start, `x` or `y` of at least `n`, and exits with a
nonzero status. The ε-closure of a set of instructions follows SPLIT and JMP.
Closures may contain cycles. A *state set* holds only the RANGE and MATCH
members of a closure.

**Search.** For a line `c[0..L)`, let `S0` be the state set of the closure of
`{start}`. For `p = 0, 1, ...`: if `Sp` contains MATCH, the line matches; if
`p = L`, it does not. Otherwise `Sp+1` is the state set of the closure of
`{x(s) : s ∈ Sp a RANGE with lo(s) <= c[p] <= hi(s)} ∪ {start}`. Adding
`start` at every position makes the search unanchored. A port stops reading a
line once it matches.

- **NFA mode** (`nfa`) simulates the sets directly, in `O(n)` time per byte. It
  reports the *step count*: the sum of the number of RANGE members of `Sp`
  over every position `p` the search consumes. Since the sets do not
  depend on the order in which a port visits them, this count is exact. It is
  the number of byte-range tests that a linear-time simulation performs.
- **DFA mode** (`dfa`) builds a DFA lazily. Each distinct state set is one DFA
  state, with a 256-entry transition table filled on first use. The search
  restarts in the state of `S0` at every line and never builds a transition
  for `\n`. The port reports the number of distinct state sets it reached,
  including `S0`. A port that would create a 10,001st state exits with a
  nonzero status.

**Patterns and inputs.** The patterns use only syntax that POSIX ERE,
ECMAScript, RE2, `java.util.regex` and Python `re` read the same way, so the
controls receive the pattern text itself.

| Name | Pattern | Input |
|---|---|---|
| `literal` | `timeout` | request log |
| `alternation` | `(GET\|POST\|DELETE) /api/v[0-9]+/(users\|orders\|items)/[0-9]+ ` | request log |
| `email` | `[a-z0-9._]+@[a-z0-9]+\.(com\|org\|net)` | request log |
| `uuid` | `[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}` | request log |
| `optional-24` | `(a?){24}a{24}` | pathological |
| `nested-plus` | `(a+)+b` | pathological |

The request log is ASCII. Its lines contain HTTP requests, mail addresses,
UUIDs (some with a shortened group) and worker messages. The size is exact:
the last line may be cut short. The pathological input repeats one 385-byte
block of 15 lines of 23 `a`s and one line of 24 `a`s. Only the longer line
matches `optional-24`, and no line matches `nested-plus`. Both patterns cause
exponential work in backtracking engines. A linear-time simulation does the
same work for every block. The runner checks this exactly: the step count must
be the block count times the steps for one block. The default 256 KiB and
1 MiB inputs (680 and 2,723 blocks) show the scaling. A control process may
run for at most `--control-timeout` seconds (default 10) on these
inputs. A timeout is recorded as a result, not as an error. Every other run
must finish.

## Lexer

The lexer reads bytes and emits seven token kinds. 1 is an identifier and 2
a keyword. 3 is an integer, 4 a float, 5 a string, 6 punctuation and 7 a
comment. Spaces, tabs, `\r` and `\n` separate tokens and are not tokens. At
each position, the first rule that applies decides:

1. `//` starts a comment, which runs up to, not including, the next `\n` or
   the end of input.
2. `[A-Za-z_][A-Za-z0-9_]*` is an identifier. It is a keyword if it is one of
   `fn let mut if else while for in return struct cell true false null match
   inout`.
3. A digit starts a number: `[0-9]+`, then optionally `.` followed by at least
   one digit, then optionally `e` or `E` with an optional sign followed by
   at least one digit. A fraction or exponent is taken only when its digit is
   present. Any directly following `[A-Za-z0-9_]*` is a suffix of the
   number. The number is a float if it has a fraction or an exponent and an
   integer otherwise. So `0..10` is integer, punctuation, integer; `1.e5` is
   integer, `.`, identifier; `1e+` is integer `1e`, then `+`; and `7u32` is
   one integer.
4. `"` starts a string that ends at the next unescaped `"`. A backslash
   escapes the byte after it. A raw `\n`, a backslash before `\n`, or the end
   of input inside a string is an error. Other bytes, including non-ASCII
   bytes, are accepted without UTF-8 validation.
5. Punctuation is the longest of `-> == != <= >= && || .. += -= *= /= :: =>`
   or one of `{ } ( ) [ ] , ; : . + - * / % < > = ! & | ^ ~ ? @ #`.
6. Any other byte is an error.

On an error the port reports the offset of the token being scanned: the
opening `"` of a bad string, or the byte that starts no token. Otherwise it
reports the token count, the count of each kind, and a 32-bit hash. The hash
starts at `h = 2166136261`. For each token it applies
`h = (h XOR v) * 16777619 mod 2^32` with `v` the kind, then the byte offset of
the token's start, then its length.

The generated source mixes Zorn-like functions and JSON-like records.
Strings contain Latin, Greek, Cyrillic, Arabic, CJK, emoji, a combining
sequence and escapes, and comments contain non-ASCII text. The fixture is
cut at a line boundary and padded with spaces to the exact size. The oracle
tokenizes with a single master regular expression in Python, a different
technique from the hand-written ports.

## Command interface

A measured port takes `OP PROGRAM INPUT`, where `OP` is `nfa`, `dfa` or `lex`
(`lex` ignores `PROGRAM`). It prints one line:

- regex: `LINES MATCHED LINESUM WORK NS`, where `WORK` is the step count or the
  number of DFA states;
- lexer: `ok TOKENS HASH C1 C2 C3 C4 C5 C6 C7 NS` or `error OFFSET NS`.

`NS` is the port's own monotonic-clock time for loading the program (if any)
and the kernel. The input is already in memory. A control takes
`PATTERN INPUT` and prints `LINES MATCHED LINESUM 0 NS`. Each control
searches every line with its engine: `regexec` with `REG_EXTENDED | REG_NOSUB`,
`std::regex_search` with ECMAScript grammar, `regexp.Match`, `Matcher.find`
on a Latin-1 decoded line, `RegExp.test` on a Latin-1 decoded line, and
`re.search` on `bytes`.

C, C++, Rust and Zig implement the C ABI in `native.h` and share the I/O
adapter `native.c`. It does not implement any measured kernel. Zorn runs in
`agent_host.c`, which installs the program and input as `Bytes` in the cell's
state and times one guarded `step`.

## Verification and measurement scope

The runner computes every expected result in `oracle.py`. It checks the
regex results against both the oracle's set simulation and Python `re`
(except on pathological inputs). It checks the pathological step counts
against the exact per-block count. It checks lexer results against the
oracle's master-regex tokenizer. The fixture SHA-256 digests for the default
sizes are pinned in the runner. Any disagreement, missing tool, failed
process or malformed output fails the whole run. The tests also cover empty
input, empty lines, a missing final newline, `\r`, non-ASCII bytes, an
always-matching pattern, the DFA state limit, malformed programs, every
lexer error rule, and deliberately wrong outputs.

Each result reports `kernel_ns` from the port and kernel throughput in MiB/s.
It also reports the process wall time (startup, reading files, the kernel and
teardown) and peak RSS from `wait4`. The report records tool versions, source
hashes, flags, the Zorn bundle identity, machine conditions before and after,
and the order of execution. A single round is a correctness and measurement
smoke run, not a statistical comparison. Managed runtimes start cold, with no
warmup, so `kernel_ns` includes JIT compilation. Use several rounds on a
quiet, pinned CPU for performance conclusions.
