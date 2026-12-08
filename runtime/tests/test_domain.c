#ifdef __linux__
#define _GNU_SOURCE
#endif
#define _XOPEN_SOURCE 700
#include "zorn_mem.h"
#include <assert.h>
#include <string.h>
#include <unistd.h>
#ifdef __linux__
#include <errno.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#endif

static void usage(const zorn_domain_t *domain, size_t bytes, size_t count) {
    assert(zorn_domain_bytes(domain) == bytes);
    assert(zorn_domain_count(domain) == count);
}

static void filled(const unsigned char *block, size_t size, unsigned char byte) {
    for (size_t i = 0; i < size; ++i) assert(block[i] == byte);
}

static void alignments_and_destroy(void) {
    enum { ALIGNMENTS = 64, SMALL = 13, LARGE = 32 };
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char *blocks[ALIGNMENTS];
    for (size_t i = 0; i < ALIGNMENTS; ++i) {
        const size_t align = i + 1;
        blocks[i] = zorn_domain_alloc(domain, SMALL, align);
        assert(blocks[i] && (uintptr_t)blocks[i] % align == 0);
        filled(blocks[i], SMALL, 0);
        memset(blocks[i], (int)align, SMALL);
    }
    usage(domain, ALIGNMENTS * SMALL, ALIGNMENTS);

    for (size_t i = 0; i < ALIGNMENTS; ++i) {
        const size_t align = ALIGNMENTS - i;
        blocks[i] = zorn_domain_realloc(domain, blocks[i], LARGE, align);
        assert(blocks[i] && (uintptr_t)blocks[i] % align == 0);
        filled(blocks[i], SMALL, (unsigned char)(i + 1));
        filled(blocks[i] + SMALL, LARGE - SMALL, 0);
        usage(domain, ALIGNMENTS * SMALL + (i + 1) * (LARGE - SMALL), ALIGNMENTS);
    }
    zorn_domain_destroy(domain);
}

static void quota_and_realloc(void) {
    zorn_domain_t *domain = zorn_domain_create(20);
    assert(domain);
    usage(domain, 0, 0);
    unsigned char *a = zorn_domain_realloc(domain, NULL, 8, 3);
    unsigned char *b = zorn_domain_alloc(domain, 5, 7);
    assert(a && b);
    memset(a, 0xab, 8);
    memset(b, 0xcd, 5);
    usage(domain, 13, 2);

    assert(!zorn_domain_alloc(domain, 8, 1));
    assert(!zorn_domain_realloc(domain, a, 16, 64));
    usage(domain, 13, 2);
    filled(a, 8, 0xab);
    filled(b, 5, 0xcd);

    a = zorn_domain_realloc(domain, a, 15, 64);
    assert(a && (uintptr_t)a % 64 == 0);
    usage(domain, 20, 2);
    filled(a, 8, 0xab);
    filled(a + 8, 7, 0);
    filled(b, 5, 0xcd);
    memset(a + 8, 0xab, 7);
    assert(!zorn_domain_alloc(domain, 1, 1));

    unsigned char *empty = zorn_domain_alloc(domain, 0, 17);
    assert(empty && (uintptr_t)empty % 17 == 0);
    usage(domain, 20, 3);
    zorn_domain_free(domain, empty);
    zorn_domain_free(domain, NULL);

    a = zorn_domain_realloc(domain, a, 3, 1);
    assert(a);
    usage(domain, 8, 2);
    filled(a, 3, 0xab);
    a = zorn_domain_realloc(domain, a, 15, 11);
    assert(a && (uintptr_t)a % 11 == 0);
    usage(domain, 20, 2);
    filled(a, 3, 0xab);
    filled(a + 3, 12, 0);
    filled(b, 5, 0xcd);
    zorn_domain_free(domain, b);
    usage(domain, 15, 1);
    zorn_domain_free(domain, a);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void overflow(void) {
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    assert(!zorn_domain_alloc(domain, SIZE_MAX, 64));
    assert(!zorn_domain_alloc(domain, 1, 0));
    assert(!zorn_domain_alloc(domain, 1, 65));
    usage(domain, 0, 0);

    unsigned char *block = zorn_domain_alloc(domain, 4, 17);
    assert(block);
    memset(block, 0x5a, 4);
    assert(!zorn_domain_realloc(domain, block, SIZE_MAX - 1, 1));
    usage(domain, 4, 1);
    filled(block, 4, 0x5a);
    zorn_domain_free(domain, block);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void retain_only(void) {
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char *first = zorn_domain_alloc(domain, 5, 3);
    unsigned char *discard = zorn_domain_alloc(domain, 7, 17);
    unsigned char *last = zorn_domain_alloc(domain, 11, 64);
    enum { KEEP_SIZE = 6 };
    void **keep = zorn_domain_alloc(domain, KEEP_SIZE * sizeof(*keep), _Alignof(void *));
    assert(first && discard && last && keep);
    memset(first, 0x51, 5);
    memset(last, 0x61, 11);
    unsigned char foreign;
    keep[0] = last;
    keep[1] = first;
    keep[2] = last;
    keep[3] = discard + 1;
    keep[4] = &foreign;
    keep[5] = NULL;
    for (size_t i = 0; i < KEEP_SIZE; ++i) zorn_domain_keep_block(domain, keep[i], true);
    assert(zorn_domain_release_unkept(domain) == 2);
    usage(domain, 16, 2);
    filled(first, 5, 0x51);
    filled(last, 11, 0x61);
    assert(zorn_domain_release_unkept(domain) == 2);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void every_alignment(void) {
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    for (size_t align = 1; align <= 64; ++align) {
        unsigned char *block = zorn_domain_alloc(domain, 1, align);
        assert(block && (uintptr_t)block % align == 0);
        filled(block, 1, 0);
        block = zorn_domain_realloc(domain, block, 1, 65 - align);
        assert(block && (uintptr_t)block % (65 - align) == 0);
    }
    usage(domain, 64, 64);
    zorn_domain_destroy(domain);
}

static void multi_page(void) {
    const size_t page = (size_t)sysconf(_SC_PAGESIZE);
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    const size_t size = 5 * page + 123;
    unsigned char *block = zorn_domain_alloc(domain, size, 64);
    assert(block && (uintptr_t)block % 64 == 0);
    filled(block, size, 0);
    memset(block, 0x77, size);
    usage(domain, size, 1);

    /* Exact page multiples and sizes straddling a page boundary. */
    for (size_t k = 1; k <= 4; ++k) {
        for (size_t delta = 0; delta < 3; ++delta) {
            const size_t len = k * page - 1 + delta;
            unsigned char *other = zorn_domain_alloc(domain, len, 3);
            assert(other && (uintptr_t)other % 3 == 0);
            filled(other, len, 0);
            memset(other, 0x11, len);
            zorn_domain_free(domain, other);
        }
    }
    filled(block, size, 0x77);
    zorn_domain_free(domain, block);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void in_place_and_moving(void) {
    const size_t page = (size_t)sysconf(_SC_PAGESIZE);
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char *block = zorn_domain_alloc(domain, 100, 8);
    assert(block);
    memset(block, 0x42, 100);

    /* Growth within the first page stays in place and zeroes the new bytes. */
    unsigned char *grown = zorn_domain_realloc(domain, block, 1000, 8);
    assert(grown == block);
    filled(grown, 100, 0x42);
    filled(grown + 100, 900, 0);
    memset(grown, 0x43, 1000);

    /* Shrink, then grow again: stale bytes beyond the shrunk size are zeroed. */
    unsigned char *shrunk = zorn_domain_realloc(domain, grown, 10, 8);
    assert(shrunk == grown);
    usage(domain, 10, 1);
    unsigned char *regrown = zorn_domain_realloc(domain, shrunk, 1000, 8);
    assert(regrown == shrunk);
    filled(regrown, 10, 0x43);
    filled(regrown + 10, 990, 0);
    usage(domain, 1000, 1);

    /* A change of alignment within capacity moves the payload in place. */
    memset(regrown, 0x44, 1000);
    unsigned char *realigned = zorn_domain_realloc(domain, regrown, 1000, 64);
    assert(realigned && (uintptr_t)realigned % 64 == 0);
    assert((uintptr_t)realigned / page == (uintptr_t)regrown / page);
    filled(realigned, 1000, 0x44);

    /* Growth beyond the mapping moves to a new one and keeps the prefix. */
    unsigned char *moved = zorn_domain_realloc(domain, realigned, 3 * page, 64);
    assert(moved && (uintptr_t)moved % 64 == 0);
    filled(moved, 1000, 0x44);
    filled(moved + 1000, 3 * page - 1000, 0);
    usage(domain, 3 * page, 1);

    /* Zero-size blocks are distinct and freeable. */
    unsigned char *empty = zorn_domain_realloc(domain, NULL, 0, 1);
    unsigned char *empty2 = zorn_domain_alloc(domain, 0, 64);
    assert(empty && empty2 && empty != empty2);
    usage(domain, 3 * page, 3);
    empty = zorn_domain_realloc(domain, empty, 0, 1);
    assert(empty);
    zorn_domain_free(domain, empty);
    zorn_domain_free(domain, empty2);
    zorn_domain_free(domain, moved);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void quota_across_pages(void) {
    const size_t page = (size_t)sysconf(_SC_PAGESIZE);
    zorn_domain_t *domain = zorn_domain_create(2 * page);
    assert(domain);
    unsigned char *a = zorn_domain_alloc(domain, page, 16);
    assert(a);
    memset(a, 0x99, page);
    assert(!zorn_domain_alloc(domain, page + 1, 1));
    unsigned char *b = zorn_domain_alloc(domain, page, 1);
    assert(b);
    usage(domain, 2 * page, 2);
    assert(!zorn_domain_alloc(domain, 1, 1));
    assert(!zorn_domain_realloc(domain, a, page + 1, 16));
    filled(a, page, 0x99);
    usage(domain, 2 * page, 2);

    /* Shrinking frees quota for growth elsewhere, in place or moved. */
    a = zorn_domain_realloc(domain, a, page / 2, 16);
    assert(a);
    filled(a, page / 2, 0x99);
    b = zorn_domain_realloc(domain, b, page + page / 2, 1);
    assert(b);
    filled(b + page, page / 2, 0);
    usage(domain, 2 * page, 2);
    assert(!zorn_domain_realloc(domain, a, page / 2 + 1, 16));
    zorn_domain_destroy(domain);
}

static void many_blocks(void) {
    enum { MANY = 1000 };
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char **blocks = zorn_domain_alloc(domain, MANY * sizeof(*blocks), _Alignof(void *));
    assert(blocks);
    size_t bytes = MANY * sizeof(*blocks);
    for (size_t i = 0; i < MANY; ++i) {
        const size_t size = i % 97 + (i % 7 == 0 ? 9000 : 0);
        blocks[i] = zorn_domain_alloc(domain, size, i % 64 + 1);
        assert(blocks[i] && (uintptr_t)blocks[i] % (i % 64 + 1) == 0);
        memset(blocks[i], (int)(i & 0xff), size);
        bytes += size;
    }
    usage(domain, bytes, MANY + 1);
    for (size_t i = 0; i < MANY; ++i) {
        const size_t size = i % 97 + (i % 7 == 0 ? 9000 : 0);
        filled(blocks[i], size, (unsigned char)(i & 0xff));
    }
    /* Keep every other block plus the pointer array that lists them. */
    size_t kept_bytes = MANY * sizeof(*blocks);
    for (size_t i = 0; i < MANY; i += 2) {
        zorn_domain_keep_block(domain, blocks[i], false);
        kept_bytes += i % 97 + (i % 7 == 0 ? 9000 : 0);
    }
    zorn_domain_keep_block(domain, blocks, false);
    assert(zorn_domain_release_unkept(domain) == MANY / 2);
    usage(domain, kept_bytes, MANY / 2 + 1);
    for (size_t i = 0; i < MANY; i += 2) {
        const size_t size = i % 97 + (i % 7 == 0 ? 9000 : 0);
        filled(blocks[i], size, (unsigned char)(i & 0xff));
    }
    zorn_domain_destroy(domain);
}

#ifdef __linux__
#ifdef MAP_FIXED_NOREPLACE
static void relocated_growth(void) {
    const size_t page = (size_t)sysconf(_SC_PAGESIZE);
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char *left = zorn_domain_alloc(domain, 3, 7);
    unsigned char *block = zorn_domain_alloc(domain, page / 2, 3);
    unsigned char *right = zorn_domain_alloc(domain, 5, 11);
    assert(left && block && right);
    memset(left, 0x11, 3);
    memset(block, 0x33, page / 2);
    memset(right, 0x55, 5);

    uintptr_t base = (uintptr_t)block - (uintptr_t)block % page;
    void *barrier = mmap((void *)(base + page), page, PROT_NONE,
                         MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
    assert(barrier != MAP_FAILED || errno == EEXIST);
    block = zorn_domain_realloc(domain, block, 3 * page, 5);
    assert(block && (uintptr_t)block % 5 == 0 && (uintptr_t)block / page != base / page);
    filled(block, page / 2, 0x33);
    filled(block + page / 2, 3 * page - page / 2, 0);
    memset(block, 0x77, 3 * page);

    block = zorn_domain_realloc(domain, block, page / 4, 17);
    assert(block && (uintptr_t)block % 17 == 0);
    block = zorn_domain_realloc(domain, block, 8 * page, 29);
    assert(block && (uintptr_t)block % 29 == 0);
    filled(block, page / 4, 0x77);
    filled(block + page / 4, 8 * page - page / 4, 0);
    filled(left, 3, 0x11);
    filled(right, 5, 0x55);
    if (barrier != MAP_FAILED) assert(munmap(barrier, page) == 0);

    zorn_domain_keep_block(domain, left, true);
    zorn_domain_keep_block(domain, block, true);
    assert(zorn_domain_release_unkept(domain) == 1);
    usage(domain, 8 * page + 3, 2);
    zorn_domain_free(domain, block);
    zorn_domain_free(domain, left);
    usage(domain, 0, 0);
    zorn_domain_destroy(domain);
}
#endif

static void real_oom(void) {
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    unsigned char *block = zorn_domain_alloc(domain, 64, 1);
    assert(block);
    memset(block, 0xa5, 64);
    pid_t pid = fork();
    assert(pid >= 0);
    if (pid == 0) {
        struct rlimit limit;
        if (getrlimit(RLIMIT_AS, &limit)) _exit(1);
        if (limit.rlim_cur > 64 * 1024 * 1024) limit.rlim_cur = 64 * 1024 * 1024;
        if (setrlimit(RLIMIT_AS, &limit)) _exit(2);
        if (zorn_domain_realloc(domain, block, 256 * 1024 * 1024, 1)) _exit(3);
        if (zorn_domain_bytes(domain) != 64 || zorn_domain_count(domain) != 1) _exit(4);
        for (size_t i = 0; i < 64; ++i) if (block[i] != 0xa5) _exit(5);
        zorn_domain_destroy(domain);
        _exit(0);
    }
    int status;
    assert(waitpid(pid, &status, 0) == pid);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    zorn_domain_destroy(domain);
}
#endif

int main(void) {
    alignments_and_destroy();
    quota_and_realloc();
    overflow();
    retain_only();
    every_alignment();
    multi_page();
    in_place_and_moving();
    quota_across_pages();
#ifdef __linux__
#ifdef MAP_FIXED_NOREPLACE
    relocated_growth();
#endif
    real_oom();
#endif
    many_blocks();
    return 0;
}
