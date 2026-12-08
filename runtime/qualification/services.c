#define _XOPEN_SOURCE 700
/* Compiler services of the production host (DESIGN §6 allow-list).
 *
 * Generated cells may call memcpy, memmove, memset, memcmp and
 * __stack_chk_fail directly. The host defines and exports them so that a
 * bundle binds to this code, whose stack use check.py bounds from the final
 * executable, rather than to a libc implementation chosen by IFUNC at run time.
 * The host's own objects call them too.
 *
 * This file is compiled with -ffreestanding -fno-builtin and without stack
 * protection, so none of these functions can turn into a call to itself. It is
 * never instrumented: the sanitizer host links it too, so that bundles and the
 * host bind to this code and not to the sanitizer runtime's interceptors. */
#include <stddef.h>
#include <stdint.h>
#include <signal.h>
#include <unistd.h>

#include "zorn_guard.h"
#include "zorn_native.h"

/* The prototypes of <string.h>, declared here so that a fortified header
 * cannot replace them with inline wrappers. */
void *memcpy(void *restrict dst, const void *restrict src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memset(void *dst, int c, size_t n);
int memcmp(const void *a, const void *b, size_t n);
_Noreturn void __stack_chk_fail(void);

void *memcpy(void *restrict dst, const void *restrict src, size_t n)
{
    unsigned char *restrict d = dst;
    const unsigned char *restrict s = src;
    for (size_t i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

void *memmove(void *dst, const void *src, size_t n)
{
    unsigned char *d = dst;
    const unsigned char *s = src;
    /* Compare addresses, not unrelated pointers. */
    if ((uintptr_t)d <= (uintptr_t)s || (uintptr_t)d - (uintptr_t)s >= n) {
        for (size_t i = 0; i < n; i++) d[i] = s[i];
    } else {
        for (size_t i = n; i > 0; i--) d[i - 1] = s[i - 1];
    }
    return dst;
}

void *memset(void *dst, int c, size_t n)
{
    unsigned char *d = dst;
    for (size_t i = 0; i < n; i++) d[i] = (unsigned char)c;
    return dst;
}

int memcmp(const void *a, const void *b, size_t n)
{
    const unsigned char *x = a, *y = b;
    for (size_t i = 0; i < n; i++)
        if (x[i] != y[i]) return x[i] < y[i] ? -1 : 1;
    return 0;
}

/* A smashed canary in a guarded activation is a tier-2 fault of that
 * activation. Anywhere else the process aborts, as libc's version would,
 * but without formatting a message on a possibly corrupted stack. */
_Noreturn void __stack_chk_fail(void)
{
    zorn_guard_stack_smash();
    for (;;) {
        kill(getpid(), SIGABRT);
        ZORN_EXIT(128 + SIGABRT);
    }
}
