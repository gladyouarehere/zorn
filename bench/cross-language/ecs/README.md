# Entity-component system and discrete-event simulation

The benchmark runs the same persistent simulation with agentlang (GCC and Clang),
C (GCC and Clang), C++, Rust, Java (OpenJDK HotSpot), Go, Zig, and C# (.NET).
The default world sizes are 100,000 and 1,000,000 entities.

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 5 -- python3 -IB bench/cross-language/ecs/run.py > ecs.json
```

Choose an allowed Linux CPU for `--cpu`. The wrapper builds agentlang and the runner
builds all ports inside the same image, including the .NET SDK and GNU time. The
runner needs every toolchain and exits with an error on any build failure, trap,
missing sample, or checksum mismatch. Use `--sizes`, `--warmup`, `--ticks`, and
`--rounds` to change the run. The defaults are 256 warmup ticks, 1,000 measured ticks,
and two fresh processes per implementation and size with forward and reverse order.

## World and events

Each entity stores four unsigned 32-bit words for its ID, position, accumulated
position, and velocity. Allocation starts with the requested population in slot
order. A four-bucket timing wheel tracks 1,024 entities spaced across the arena,
with 256 lanes due on any tick.

1. Deliver the previous bucket's spawn events through live handles. Each delivery
   adds seven to the target's velocity.
2. Attempt to free the previous generation's retired handles in the due bucket,
   four ticks after retirement. Their slots now hold live replacements. Each
   attempted free must return false.
3. Free the due bucket's 256 live handles in lane order and save them for later
   stale delivery. Allocate 256 fresh entities in lane order from the LIFO free
   list, updating the current handles.
4. Sweep the entire arena in ascending slot order. For each occupied slot, resolve
   its generational handle and add velocity to position, then position to
   accumulated position. Both additions are modulo 2³².

Every port checks index, occupancy, and generation when consuming a handle,
including frees and the sweep. The agentlang port uses `Arena<Entity>`,
`Handle<Entity>`, and `handles` with the shipped runtime, and the harness executes
each tick under the runtime guard. The references use flat entity storage and a
separate generation array. They reserve their known capacity once. Agentlang's
arena grows during population. The timed arena population is constant, while
the free list and event handles turn over at each tick.

After the final tick, each process hashes the tick and event counts, all live
entity fields in slot order, and all current event targets in lane order. The
runner computes the expected 64-bit checksum independently in closed form. It
derives the final slot permutation from the number of LIFO reversals, then sums
the position recurrences over each entity's lifetime. Each timed process must
agree with that result.

## Measurements

Frame times are monotonic wall-clock durations for individual ticks. Initialization,
warmup, the final checksum, and output are outside the frame timers. The report
contains every frame sample, the pooled median, nearest-rank p95 and p99.9, the
maximum, and p99.9 and maximum jitter as deviations above the median. With fewer
than 1,000 measured frames per implementation and size, p99.9 is the maximum.
Sampled times include descheduling and runtime activity seen during ticks.

Agentlang uses its standard build flags with each C compiler. C and C++ use
`-O2`, Rust uses `opt-level=2`, and Zig uses `ReleaseSafe`. Go, HotSpot, and
.NET use their default runtime settings.

Peak memory is the maximum resident set size in KiB from GNU time for each child
process. It includes process startup, initialization, runtime and JIT memory,
and benchmark state. The summary takes the largest process peak across rounds.
The JSON includes execution order, CPU affinity, toolchain versions, source
digests, and agentlang bundle build details. Timings and memory use have no
pass/fail threshold.

## Reference run

The default run on 7 December 2026 used CPU 5 of an Intel Core Ultra 7 255H
on a shared host. All ten implementations matched the oracle after 1,256
ticks at each size, including 321,280 accepted and 320,512 rejected events
per process. The agentlang compiler was built from worktree base `3fa4702`.
Toolchains were GCC/G++ 16.2.1, Clang 23.1.5, Rust 1.100.1, OpenJDK 27.0.1.1,
Go 1.27.4, Zig 0.17.1, and .NET SDK 10.0.114.

Frame durations and maximum jitter are in milliseconds. Peak RSS is in MiB.

### 100,000 entities

Checksum `c3c39d92e60c7130`.

| Implementation | Median | p95 | p99.9 | Max | Max jitter | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|
| agentlang (GCC) | 0.118 | 0.126 | 0.139 | 0.160 | 0.042 | 5.2 |
| agentlang (Clang) | 0.116 | 0.124 | 0.133 | 0.134 | 0.018 | 5.2 |
| C (GCC) | 0.081 | 0.085 | 0.090 | 0.106 | 0.025 | 3.8 |
| C (Clang) | 0.086 | 0.090 | 0.102 | 0.106 | 0.019 | 3.6 |
| C++ | 0.076 | 0.083 | 0.093 | 0.094 | 0.018 | 5.8 |
| Rust | 0.079 | 0.084 | 0.099 | 0.151 | 0.071 | 4.2 |
| Java (HotSpot) | 0.176 | 0.191 | 0.210 | 0.228 | 0.052 | 44.4 |
| Go | 0.105 | 0.110 | 0.124 | 0.137 | 0.032 | 3.8 |
| Zig | 0.110 | 0.114 | 0.123 | 0.136 | 0.027 | 4.1 |
| C# (.NET) | 0.153 | 0.169 | 0.182 | 0.182 | 0.030 | 30.4 |

### 1,000,000 entities

Checksum `9be7deee38f37ef5`.

| Implementation | Median | p95 | p99.9 | Max | Max jitter | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|
| agentlang (GCC) | 1.714 | 2.059 | 2.397 | 2.812 | 1.098 | 22.6 |
| agentlang (Clang) | 1.772 | 2.267 | 2.817 | 2.896 | 1.123 | 22.7 |
| C (GCC) | 1.547 | 2.268 | 4.025 | 6.704 | 5.157 | 20.9 |
| C (Clang) | 1.586 | 1.988 | 3.961 | 4.061 | 2.475 | 20.9 |
| C++ | 1.501 | 1.922 | 2.498 | 3.328 | 1.827 | 23.0 |
| Rust | 1.463 | 1.749 | 2.206 | 2.385 | 0.922 | 21.1 |
| Java (HotSpot) | 2.240 | 2.843 | 6.222 | 6.328 | 4.088 | 62.9 |
| Go | 1.708 | 2.113 | 2.909 | 5.323 | 3.615 | 21.2 |
| Zig | 1.613 | 1.919 | 2.270 | 2.380 | 0.767 | 21.2 |
| C# (.NET) | 1.886 | 2.293 | 4.499 | 4.915 | 3.028 | 48.3 |
