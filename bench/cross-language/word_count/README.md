# File word-count comparison

This measures the shipped `examples/word-count` through `agentlang run` with a
prebuilt bundle and its file capability, alongside GNU `wc`/`sort`, C, C++,
Rust, Go, Java, Node.js and Python. Every invocation is a new process. Timings
include opening the input, counting, sorting and writing the complete output,
including CLI/host startup for agentlang. Compilation, corpus creation, SHA-256
checking and removal of files are outside the timed interval.

Run all sizes in the same pinned container, with a directory on a real host
filesystem (choose an allowed CPU):

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 0 --io-dir /path/to/benchmark-files -- \
  python3 -IB bench/cross-language/word_count_bench.py --cpu 0 --rounds 9 > word-count-results.json
```

The runner requires the wrapper's `/io-work` mount. Input, output and GNU
pipeline intermediate files live there, not on Docker OverlayFS. Builds are
on the wrapper's `/tmp` tmpfs. The run does **not** flush caches or claim a
cold disk: repeated reads and writes can be served by the OS page cache. The
filesystem and host workload should be recorded with published measurements.
Use `--sizes 1 10 100` to select cases and `--rounds` to change the number of
fresh process runs. Execution order rotates between rounds; multiples of nine
place each implementation equally often in each position. Fewer rounds are
useful for smoke checks but are not balanced. Each JSON sample
contains wall nanoseconds, input MiB/s, output SHA-256, and peak RSS in KiB.
`wait4_peak_rss_kib` is Linux's high-water RSS for the waited process tree's
largest individual process, not the sum of the CLI and host. A monitor samples
`/proc/<pid>/smaps_rollup` approximately every 10 ms across the process tree,
reporting the largest sampled sums of RSS and PSS and the number of successful
samples. These are approximate snapshots: short-lived processes can be missed,
RSS can double-count shared pages, and PSS is apportioned shared memory. Zero
samples means `/proc` data was unavailable or the process exited too quickly.
The sampling thread runs on the same pinned CPU and has measurement overhead.

The exact-size inputs contain 10,000, 100,000 and 250,000 distinct words at
1, 10 and 100 MiB respectively, with accented, Greek, CJK, Cyrillic, Arabic,
Devanagari, combining and supplementary-plane characters. A fixed sequence of
unique words and all Unicode White_Space separators is repeated to the size;
the final padding consists of spaces. The independent oracle derives counts
from the number of generated complete blocks and partial records, without
running a word-count implementation on the input. It sorts by UTF-8 bytes and
hashes the complete `word<TAB>decimal-count<LF>` output. Every measured run is
checked against this SHA-256; a mismatch or nonzero exit fails the run. The GNU
pipeline also checks `wc -l` of the normalized token stream against the known
number of tokens. `iconv` validates UTF-8 by transcoding through UTF-16LE;
`gawk` emits one word per line;
`wc -l`, bytewise `sort`, `uniq -c` and `sed` then count and format the output.
It materializes the token stream so `wc` and `sort` use the same bytes; this
extra I/O is included in that pipeline's measurement.

All adapters accept strictly valid UTF-8, reject malformed input before writing
counts, preserve case and punctuation, perform no normalization, and use the
same fixed Unicode White_Space set as the example: U+0009–U+000D, U+0020,
U+0085, U+00A0, U+1680, U+2000–U+200A, U+2028, U+2029, U+202F, U+205F and
U+3000. They sort by the unsigned UTF-8 byte sequence, including supplementary
scalars and embedded NUL. The implementations use their ordinary language
containers and may have different allocation and buffering strategies; this is
an application comparison, not a controlled comparison of a single algorithm.
