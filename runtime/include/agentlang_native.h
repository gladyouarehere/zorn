#ifndef AGENTLANG_NATIVE_H
#define AGENTLANG_NATIVE_H

/* Bindings of the native-service closure (runtime/qualification/README.md).
 *
 * check.py bounds the stack of every function a cell can reach from the final
 * machine code. On x86-64 GCC/Clang, both release and sanitizer hosts arm and
 * take the guard landing with __builtin_setjmp/__builtin_longjmp rather than
 * libc's siglongjmp:
 *   - in release builds, avoiding glibc siglongjmp keeps qualification
 *     independent of glibc's build ID (no reviewed edges in __longjmp or
 *     __pthread_cleanup_upto);
 *   - in sanitizer builds (AL_SANITIZED_SERVICES), avoiding siglongjmp also
 *     avoids the sanitizer interceptor's indirect calls;
 *   - AL_LANDING_JUMPER keeps the guard's jumpers out of line (noipa on GCC,
 *     noinline on Clang) so check.py accepts the landing %rsp load only inside
 *     LANDING_JUMPS and never sees an inlined or constant-propagated clone.
 *
 * In a sanitizer build the Makefile compiles the host's own copy of the
 * runtime, and services.c, with AL_SANITIZED_SERVICES; the allocator (arena.c,
 * domain.c) and services.c without any instrumentation. There:
 *   AL_SERVICE              leaves a closure function uninstrumented;
 *   AL_SYS_MMAP, AL_SYS_MUNMAP
 *                           map domain blocks with the system call itself, not
 *                           with the intercepted libc wrappers;
 *   AL_EXIT                 is _Exit, the same libc code as _exit, which the
 *                           sanitizer runtime does not intercept.
 *
 * Instrumented ASan unit-test archives (compiled with AddressSanitizer and
 * without AL_SANITIZED_SERVICES) retain sigsetjmp/siglongjmp so ASan's
 * interceptor unpoisons instrumented test frames; non-x86-64 or non-GCC/Clang
 * builds also fall back to sigsetjmp/siglongjmp. Linux stream I/O uses the
 * system calls directly to avoid libc's cancellation machinery and sanitizer
 * interceptors on the cell stack. */

#ifdef __linux__
#include <sys/syscall.h>
long syscall(long number, ...);
#define AL_SYS_READ(fd, buf, len) syscall(SYS_read, (fd), (buf), (len))
#define AL_SYS_WRITE(fd, buf, len) syscall(SYS_write, (fd), (buf), (len))
#ifdef SYS_poll
#define AL_SYS_POLL(fds, count, timeout) syscall(SYS_poll, (fds), (count), (timeout))
#else
#include <poll.h>
#include <time.h>

/* Linux architectures such as AArch64 only expose ppoll. A null signal
 * mask preserves poll's signal semantics and ppoll updates only this copy. */
static inline long AL_SYS_POLL(struct pollfd *fds, nfds_t count, int timeout_ms)
{
    struct timespec timeout = {
        .tv_sec = timeout_ms / 1000,
        .tv_nsec = (timeout_ms % 1000) * 1000000L,
    };
    return syscall(SYS_ppoll, fds, count, timeout_ms < 0 ? NULL : &timeout, NULL, 0UL);
}
#endif
#else
#define AL_SYS_READ read
#define AL_SYS_WRITE write
#define AL_SYS_POLL poll
#endif

#if defined(__SANITIZE_ADDRESS__)
#define AL_HAS_ASAN 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define AL_HAS_ASAN 1
#endif
#endif

#if defined(AL_SANITIZED_SERVICES)
#include <stdlib.h>
#include <sys/types.h>

#define AL_SERVICE __attribute__((no_sanitize("address", "undefined")))
#if defined(__GNUC__) && !defined(__clang__)
#define AL_LANDING_JUMPER __attribute__((no_sanitize("address", "undefined"), noipa))
#else
#define AL_LANDING_JUMPER __attribute__((no_sanitize("address", "undefined"), noinline))
#endif
#define AL_BUILTIN_LANDING 1
#define AL_SYS_MMAP(addr, len, prot, flags, fd, off) \
    ((void *)syscall(SYS_mmap, (addr), (len), (prot), (flags), (fd), (off_t)(off)))
#define AL_SYS_MUNMAP(addr, len) syscall(SYS_munmap, (addr), (len))
#define AL_EXIT _Exit
#else
#define AL_SERVICE
#if defined(__x86_64__) && (defined(__GNUC__) || defined(__clang__)) && !defined(AL_HAS_ASAN)
#if defined(__GNUC__) && !defined(__clang__)
#define AL_LANDING_JUMPER __attribute__((noipa))
#else
#define AL_LANDING_JUMPER __attribute__((noinline))
#endif
#define AL_BUILTIN_LANDING 1
#else
#define AL_LANDING_JUMPER
#endif
#define AL_SYS_MMAP mmap
#define AL_SYS_MUNMAP munmap
#define AL_EXIT _exit
#endif

#ifdef AL_BUILTIN_LANDING
/* __builtin_setjmp saves the frame and stack pointers and the landing
 * address; the signal mask is not saved, as with sigsetjmp(landing, 0). */
typedef void *al_landing_t[5];
#define AL_LANDING_SET(landing) __builtin_setjmp(landing)
#define AL_LANDING_JUMP(landing) __builtin_longjmp(landing, 1)
#else
#define al_landing_t sigjmp_buf
#define AL_LANDING_SET(landing) sigsetjmp(landing, 0)
#define AL_LANDING_JUMP(landing) siglongjmp(landing, 1)
#endif

#endif
