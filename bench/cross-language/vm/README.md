# Bytecode and recursive expression dispatch

This benchmark executes one stack VM and one recursive expression evaluator in
Zorn, C, C++, Rust, Java, Go, Zig, Node.js, LuaJIT and Python. Zorn decodes the
guest to a 32-variant payload enum once before timing and uses an exhaustive
`match` for every instruction. Its expression nodes are another payload enum.
The other ports use tagged instructions and recursive evaluation over the same
fixtures. C and C++ compile the same C-compatible kernel; the Rust and Zig
kernels use the same C timing and fixture launcher. Other languages have their
own launchers and kernels.

From the repository root, choose an available CPU (15 is an example):

```sh
bench/docker/run.sh test
bench/docker/run.sh --cpu 15 -- \
  python3 -IB bench/cross-language/vm/bench.py --cpu 15 --warmup 1 --samples 1 > vm-report.json
```

All compilers and programs, including Zorn, run in that container on the same
CPU. The defaults are two warmups and three samples for each case. Use
`--rounds N` for more samples with rotated implementation order and
`--programs fib sieve sorting opcodes` to select cases. A report is emitted
only after **every warmup and measured invocation** passes validation. A failed
build, missing language, malformed response, wrong register, memory location,
instruction count, expression value, visit count or timing fails the run.
The report records sample times, medians, execution order, CPU, Git revision,
dirty status, tool versions, source and fixture hashes and bundle identity.

## Guest contract

The four deterministic programs are assembled to `(opcode, immediate)` pairs
before timing. Code is limited to 512 instructions. Values are signed i64,
with an operand stack of 1024 values, 128 array elements, and 64 call frames
with eight locals each. The operand stack starts empty; the array and locals are zeroed. `PUSH`
uses the immediate. Binary operations pop the right operand then the left and
push their result; comparisons push 0 or 1. `LOAD`/`STORE` address a local in
the current frame. Branches use absolute instruction indexes, and conditional
branches pop the condition. `CALL` pops one argument, saves the return address,
clears eight locals in the new frame and puts the argument in local 0. `RET`
returns to the caller with the result still on the operand stack. `ALOAD` pops
an array index; `ASTORE` pops a value then an index. `HALT` requires an empty
operand and call stack. The instruction counter includes `HALT` and every
executed branch.

| Opcode | Operations |
| --- | --- |
| 0–4 | `HALT PUSH DROP DUP SWAP` |
| 5–9 | `ADD SUB MUL DIV MOD` |
| 10–15 | `EQ NE LT LE GT GE` |
| 16–22 | `JMP JZ JNZ LOAD STORE CALL RET` |
| 23–24 | `ALOAD ASTORE` |
| 25–31 | `AND OR XOR SHL SHR NEG NOP` |

`fib` recursively calculates Fibonacci(16); `sieve` marks composites through
64; `sorting` bubble-sorts 24 deterministic values; and `opcodes` exercises all
32 instructions. The runner compares **all eight output registers and all
128 array elements**, not only a checksum. The expected contents come from
direct algorithms rather than an interpreter. Instruction counts are derived
from the guests' control flow (and are 31932, 1717, 7319 and 76 respectively).
Tests check all opcodes are reached and deliberately corrupt each category of
output. These are trusted, bounded fixtures, not a general VM verifier. The
fixtures avoid i64 overflow, zero divisors and invalid indexes or shifts. Their
bitwise operands also fit the signed 32-bit operations of JavaScript and
LuaJIT. Native ports have language-specific safety and overflow behavior; this
suite makes no claim about malformed or overflowing guests.

The AST benchmark uses a complete 511-node tree of constants, addition,
subtraction and multiplication, with heap-order child indexes. It is the same
tree for each guest; its construction happens before timing. Recursive
interpreters visit 511 nodes and produce 121. The runner independently
calculates the value bottom-up.

## Timing and interpretation

Fixture parsing, VM decoding, tree construction, output printing and comparison
are outside the clocks. Each VM invocation includes zeroing its locals and
memory and executing the complete guest; each AST invocation evaluates the
whole tree. Zorn also includes a guarded cell dispatch. Results are captured
before the next invocation and every warmup is checked. Native C/C++, Rust and
Zig use monotonic `clock_gettime` in the same driver; the other ports use their
runtime's monotonic clock. The report retains individual samples and medians.

Memory layouts, safety checks, allocation, JIT compilation and garbage
collection differ between languages. In particular, the dynamic ports may
allocate during a timed invocation, and Java and JavaScript timings with few
warmups do not establish peak JIT steady state. Rust uses overflow checks and
Zig uses `ReleaseSafe`; the fixed, non-overflowing guests do not test overflow
traps across implementations. These are whole-interpreter comparisons and do
not isolate branch prediction from indexing, checks, dispatch, safepoints or
runtime overhead.
