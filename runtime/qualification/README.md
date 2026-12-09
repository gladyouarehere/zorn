# Native-service stack qualification (DESIGN §§6, 7.4 / A28)

A production `zorn-host` loads a cell only if a record written by `check.py` qualifies **this executable and the shared objects loaded now**. The record must give every native service a finite stack bound proven from machine code, within **H = 256 KiB**; the guard's dispatch to the first wrapper must fit **F = 256 KiB**. Otherwise the host exits 1 with `E_TARGET_UNSUPPORTED` before loading a DSO, creating a socket, starting a cell thread or running an extension. `--print-platform` always works.

| `details.reason` | Meaning |
|---|---|
| `native_stack_unqualified` | No record next to the executable (`<exe>.profile`). |
| `profile_mismatch` | The record names another host build ID, or a loaded object (by basename and build ID) differs, is missing or is extra. |
| `profile_incomplete` | A service this host offers has no bound, or the record lists an unknown service. |
| `profile_over_budget` | A bound exceeds its limit, or the record was checked against another H. |
| `profile_malformed` | Unknown format or unreadable line. |
| `profile_binding` | `memcpy`, `memmove`, `memset`, `memcmp` or `__stack_chk_fail` does not resolve, in the global scope, to the host's qualified definition. |

There is no compiled-in bound and no override. `profile.c` holds only the admission check.

## Admitted profiles

The reference configuration is SysV AMD64 Linux with glibc 2.44 (Arch), GCC 16.2.1 or Clang 23.1.3, both in release and with ASan+UBSan. `LC_ALL=C python3 qualification/check.py` reports the build ID, loaded objects and bounds for each build. These IDs pin the evidence; they are not an allow-list. A record cannot admit a different build, including one made with different flags or dependencies.

## How a profile is qualified

`make -C runtime` links the host and then runs:

```sh
python3 qualification/check.py --host build/zorn-host --record build/zorn-host.profile \
    > build/zorn-host.evidence.json
```

`make asan` does the same for `build/asan/zorn-host`. If the checker rejects the host, the build still succeeds. The record is then absent, so the host refuses cells, and `make test` checks that refusal instead of the positive tests. `make test` prints which case applies. To regenerate the evidence for all four profiles from clean builds, run `LC_ALL=C python3 qualification/check.py` with no arguments; it exits 1 if any of them is unsupported. Run it on a trusted build machine, because it executes `ldd` and `--print-platform`.

The RPC qualification cases run against the admitted production host in both normal
and sanitizer builds. The `control_fd` cases exercise a real inherited Unix stream,
including invalid descriptors, no discovery, a durable patch, and store recovery
after idle and in-flight disconnects.

### Services

The roots are:

- every function of the `zorn_host_api_t` table as `host.c` wires it (`trap`, `safepoint`, `arena_*`, `bytes_*`);
- every platform import;
- the compiler services a generated object may call directly;
- the dispatcher. `dispatch` runs from `zorn_guard_run`'s sampled frame (its `%rbp`, the `__builtin_frame_address`) through `call_init`/`call_step`/`call_inv`/`call_migrate`/`call_destroy` (and the store's `store_call_init`, init on a restart without `--restore`) to the entry of the cell's wrapper. `dispatch_trap` covers the trap that the dispatcher's own stack check can take.

`check.py` also scans `src/*.c` for the entries passed to `zorn_host_run_guarded`/`invoke`/`zorn_guard_run`. Any entry not in `DISPATCH` is an unknown edge and rejects the profile.

### Bound from machine code

`check.py` disassembles the final executable and every object that `ldd` lists. It then interprets `%rsp` and stack-derived values in general-purpose registers over every path of each service:

- It models `push`/`pop`, `call`/`ret`, `leave`, `sub|add $imm,%rsp`, and `lea` or register restores to `%rsp` at a known depth. A call costs its return address plus the callee's bound. Followed calls rebase register depths at entry and on return; opaque dispatcher calls use SysV caller/callee-saved registers.
- A direct jump continues at the same depth, including tail calls and `.cold` parts. A jump into another object is a tail call and must happen at depth 0.
- PLT calls are resolved the way the dynamic linker resolves them: the executable first, then the libraries in load order; in each object the requested symbol version or a definition without a version. The latter is how an interposer binds, for example a sanitizer runtime's `mmap`.
- Every function is charged the full 128 B red zone below its deepest `%rsp`. An address `disp(base)` with a known stack-derived base starts at the base's depth minus `disp`. An operand that starts more than 128 B below the current `%rsp` is rejected, including a `lea` into another register that computes such an address before a dereference happens. A `lea` into `%rsp` changes the frame instead.
- Full-width register copies, simple `lea` and immediate addition/subtraction preserve exact depths. A computation that loses the exact depth retains stack provenance, so an address made from it cannot silently count as non-stack.

No bound (`null`, never zero) results from any of the following:

- an indirect call or jump;
- an IFUNC or IRELATIVE target;
- a cycle, or a depth that does not converge;
- any other write to `%rsp`, or an unmodelled implicit stack instruction (`enter`, `int`, …);
- a `ret` with bytes left on the stack;
- a stack address whose lowest byte cannot be proven: a stack-derived index, a stack-derived base with an index, a partial-width base, or a stack-derived base of unknown depth;
- an unresolved import, or code that falls off the end of a section.

Compiler `.su` files are not used.

To make every service boundable, the cell-reachable paths no longer reach unboundable code:

| Path | Now |
|---|---|
| Log `str`/`i64`/`f64` | Appends a typed record to a 64 KiB thread-local buffer. `zorn_host_run_guarded` formats the records and delivers them to the sink after every activation, whatever its outcome (DESIGN §8.5, A44). After the first record that does not fit, the rest of the activation's records are dropped too; the delivered prefix is followed by one loss line. |
| Clock | Each clock import samples `CLOCK_MONOTONIC` through a Linux syscall, never the vDSO on the cell stack. Successful samples are published; a failure returns the last published reading. The host also refreshes it before each activation and on watchdog wakes for poll timers. |
| `floor`/`ceil` | Pure C on the IEEE representation. `sqrt` compiles to `sqrtss`/`sqrtsd` (`-fno-math-errno`). |
| Domain allocator | Each block is its own anonymous mapping: only libc `mmap`/`munmap`, which are bounded from libc's machine code. |
| `memcpy`, `memmove`, `memset`, `memcmp`, `__stack_chk_fail` | Defined and exported by the host (`services.c`, `exports.list`). Bundles bind to them, not to libc IFUNC choices. A smashed canary in a guarded activation is a tier-2 SIGABRT fault of that activation. |
| Dispatcher | Its stack check calls `zorn_guard_trap` directly. One entry function per descriptor function replaces the `switch`, whose jump table hid the edge into the cell. |
| Trap | `zorn_guard_trap` and `zorn_guard_stack_smash` take the landing armed by `zorn_guard_run` with `__builtin_longjmp` (`include/zorn_native.h`), staying out of glibc `siglongjmp`. |

### Reviewed facts

`check.py` accepts `__builtin_longjmp`'s load of `%rsp` only inside `zorn_guard_trap` and `zorn_guard_stack_smash` of the host executable (`LANDING_JUMPS`, kept out of line with `ZORN_LANDING_JUMPER`): the landing frame of `zorn_guard_run` is shallower than every running service, so nothing below the current `%rsp` is used afterwards. On x86-64 GCC and Clang, both release and sanitizer hosts use this landing path, so qualification requires **zero** glibc-build-ID-pinned `reviewed_edges` and does not break across glibc rebuilds.

The `REVIEWED` table remains available for builds that link glibc's `siglongjmp`, where the interpretation cannot derive three facts without pinning one libc build ID:

1. **`0x3e30d`, not taken.** The branch to `sigprocmask` runs only if the jump buffer saved the signal mask. `zorn_guard_run` arms its landing with `sigsetjmp(landing, 0)`, and that landing is the only buffer the closure jumps to.
2. **`0x96a89`, dead call.** `__pthread_cleanup_upto` calls the cancellation cleanup handlers of the frames the jump discards. Those frames are cell code (no libc access) and services of this closure. The checker verifies that the closure reaches none of the cleanup-registration entry points (`CLEANUP`).
3. **`0x3e44c`, nonlocal exit.** `__longjmp` loads the `%rsp` of the landing frame, which is shallower than every running service. Nothing below the current `%rsp` is used afterwards.

### Sanitizer profiles

A sanitizer build is qualified by the same checker against the same limits, with no reviewed fact of its own. Two things would make its closure unboundable: the instrumentation (checks that call into the sanitizer runtime's reporting) and the runtime's interceptors of `mmap`, `munmap`, `siglongjmp` and `_exit`, which call the real function through a pointer. So, in a sanitizer build only:

- The host links its own copy of the runtime, compiled with `ZORN_SANITIZED_SERVICES` (`include/zorn_native.h`). The closure's functions carry `ZORN_SERVICE` (`no_sanitize("address", "undefined")`), and so do the inline header helpers they call (such as `zorn_resource_token`): GCC does not inline across differing sanitizer attributes and would otherwise emit an instrumented out-of-line copy inside the closure; the allocator (`arena.c`, `domain.c`, with the inline helpers of `zorn_rt.h` it instantiates) and `services.c` are compiled with `-fno-sanitize=all`. The rest of the host stays instrumented, and the unit tests keep linking the fully instrumented archive (which retains `sigsetjmp`/`siglongjmp` so ASan's interceptor unpoisons instrumented test frames).
- The guard arms and takes its landing with `__builtin_setjmp`/`__builtin_longjmp` (as in x86-64 release hosts; the mask is not saved, as with `sigsetjmp(landing, 0)`).
- Domain blocks are mapped with `syscall(SYS_mmap, …)`/`syscall(SYS_munmap, …)`, which the sanitizer runtimes do not intercept, and `__stack_chk_fail` exits with `_Exit`, the same libc code as `_exit`.
- `services.c` is linked and exported as in the release host, so bundles and the host bind `memcpy`, `memmove`, `memset`, `memcmp` and `__stack_chk_fail` to it rather than to the interceptors.
- The dispatcher must not call a sanitizer runtime (`SANITIZER`): such a call (`__asan_handle_no_return` before the trap of its stack check) would run on the cell stack outside every bound. `zorn_guard_run` is therefore uninstrumented too.

A release build expands the syscall and `_Exit` macros to the plain libc spellings (`mmap`, `munmap`, `_exit`), while sharing `__builtin_setjmp`/`__builtin_longjmp` on x86-64 GCC/Clang. What the sanitizers do not see in this profile is the closure itself: allocator, providers, guard entry and exit, and the compiler services. Those are covered by the instrumented unit tests.

### What the record does not cover

- **Identity, not integrity.** A build ID identifies a build; it does not detect tampering. The executable, its record and the system libraries are trusted like any installed binary.
- **Provenance through memory.** The checker follows register values, not pointer values stored in and retrieved from memory. It does not infer a stack address from a load, a pop, or an external argument.
- **Signals on the cell thread.** Every signal with a handler is either blocked (`SIGINT`/`SIGTERM`) or delivered on the alternate stack (`SA_ONSTACK`, the guard's tier-2 backstop), so no signal frame lands on the cell stack. A new handler must keep that property.
- **Other platforms and other instrumentation.** These need their own proof. The fixture executable `build/tests/fixture-host` skips admission. It is a native test harness only, used by `make test` where no profile is admitted; never point the CLI or E2E acceptance at it.
