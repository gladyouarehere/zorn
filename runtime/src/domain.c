#ifdef __linux__
#define _GNU_SOURCE
#endif
#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE
#include "zorn_mem.h"
#include "zorn_native.h"
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

/* Every block is its own anonymous private mapping, so the paths reachable
 * from cell code use mmap, munmap, Linux mremap, memmove and memset: no
 * recursion or indirect calls, and a stack bound readable from machine code.
 * The header sits at the page-aligned start of the
 * mapping and the payload follows it at offset < ZORN_MAX_OFFSET < page size,
 * so rounding a payload pointer down to the page finds its header. */
typedef struct zorn_block {
    struct zorn_block *next, **link;
    size_t size;   /* live payload bytes */
    size_t cap;    /* mapping length, a multiple of the page size */
    size_t offset; /* payload offset from the mapping start */
    bool kept;     /* reset when releasing unkept blocks */
} zorn_block_t;

enum { ZORN_MAX_ALIGN = 64 };
#define ZORN_MAX_OFFSET (sizeof(zorn_block_t) + ZORN_MAX_ALIGN - 1)

struct zorn_domain {
    zorn_block_t *head;
    size_t quota, bytes, count, page;
};

static zorn_block_t *block_of(const zorn_domain_t *domain, const void *ptr) {
    const uintptr_t addr = (uintptr_t)ptr;
    return (zorn_block_t *)(addr - addr % domain->page);
}

/* Smallest payload offset past the header that is a multiple of align from a
 * page-aligned base; align may be any value in 1..64. */
static size_t payload_offset(const zorn_block_t *block, size_t align) {
    const size_t rem = ((uintptr_t)block + sizeof(zorn_block_t)) % align;
    return sizeof(zorn_block_t) + (rem ? align - rem : 0);
}

static void unlink_block(zorn_domain_t *domain, zorn_block_t *block) {
    *block->link = block->next;
    if (block->next) block->next->link = block->link;
    domain->bytes -= block->size;
    --domain->count;
}

static void unmap_blocks(zorn_block_t *block) {
    while (block) {
        zorn_block_t *next = block->next;
        ZORN_SYS_MUNMAP(block, block->cap);
        block = next;
    }
}

zorn_domain_t *zorn_domain_create(size_t quota_bytes) {
    const long page = sysconf(_SC_PAGESIZE);
    if (page <= 0 || (size_t)page < 2 * ZORN_MAX_OFFSET || ((size_t)page & ((size_t)page - 1)))
        return NULL;
    zorn_domain_t *domain = malloc(sizeof(*domain));
    if (domain)
        *domain = (zorn_domain_t){ .quota = quota_bytes ? quota_bytes : SIZE_MAX,
                                 .page = (size_t)page };
    return domain;
}

void zorn_domain_destroy(zorn_domain_t *domain) {
    unmap_blocks(domain->head);
    free(domain);
}

void *zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align) {
    return zorn_domain_realloc(domain, NULL, size, align);
}

void *zorn_domain_realloc(zorn_domain_t *domain, void *ptr, size_t size, size_t align) {
    if (align == 0 || align > ZORN_MAX_ALIGN) return NULL;

    zorn_block_t *block = ptr ? block_of(domain, ptr) : NULL;
    const size_t old_size = block ? block->size : 0;
    const size_t base_bytes = domain->bytes - old_size;
    if (size > domain->quota - base_bytes) return NULL;
    const size_t preserved = old_size < size ? old_size : size;

    if (block) {
        const size_t offset = payload_offset(block, align);
        if (offset <= block->cap && size <= block->cap - offset) {
            unsigned char *base = (unsigned char *)block;
            if (preserved && offset != block->offset)
                memmove(base + offset, base + block->offset, preserved);
            /* Bytes past the old size may be stale after an earlier shrink. */
            if (size > preserved) memset(base + offset + preserved, 0, size - preserved);
            block->offset = offset;
            block->size = size;
            domain->bytes = base_bytes + size;
            return base + offset;
        }
    }

    /* Room for the header, the worst-case alignment padding and the payload. */
    const size_t page = domain->page;
    if (size > SIZE_MAX - ZORN_MAX_OFFSET - page) return NULL;
    const size_t need = ZORN_MAX_OFFSET + size;
    const size_t len = need + (page - need % page) % page;
#ifdef __linux__
    if (block) {
        const size_t old_cap = block->cap;
        const size_t old_offset = block->offset;
#if defined(ZORN_HAS_ASAN) && !defined(ZORN_SANITIZED_SERVICES)
        void *map = mremap(block, old_cap, len, MREMAP_MAYMOVE);
#else
        void *map = (void *)syscall(SYS_mremap, block, old_cap, len, MREMAP_MAYMOVE);
#endif
        if (map != MAP_FAILED) {
            zorn_block_t *grown = map;
            const size_t offset = payload_offset(grown, align);
            unsigned char *base = map;
            if (preserved && offset != old_offset)
                memmove(base + offset, base + old_offset, preserved);
            /* Only the old mapping can contain stale bytes after a shrink. */
            size_t retained = old_cap - offset;
            if (retained > size) retained = size;
            if (retained > preserved) memset(base + offset + preserved, 0, retained - preserved);
            grown->cap = len;
            grown->offset = offset;
            grown->size = size;
            *grown->link = grown;
            if (grown->next) grown->next->link = &grown->next;
            domain->bytes = base_bytes + size;
            return base + offset;
        }
    }
#endif
    void *map = ZORN_SYS_MMAP(NULL, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (map == MAP_FAILED) return NULL;

    zorn_block_t *fresh = map;
    fresh->cap = len;
    fresh->offset = payload_offset(fresh, align);
    fresh->size = size;
    unsigned char *payload = (unsigned char *)map + fresh->offset;
    /* A fresh mapping is already zero beyond the preserved prefix. */
    if (preserved) memcpy(payload, (unsigned char *)block + block->offset, preserved);

    if (block) {
        fresh->next = block->next;
        fresh->link = block->link;
        ZORN_SYS_MUNMAP(block, block->cap);
    } else {
        fresh->next = domain->head;
        fresh->link = &domain->head;
        ++domain->count;
    }
    *fresh->link = fresh;
    if (fresh->next) fresh->next->link = &fresh->next;
    domain->bytes = base_bytes + size;
    return payload;
}

void zorn_domain_free(zorn_domain_t *domain, void *ptr) {
    if (!ptr) return;
    zorn_block_t *block = block_of(domain, ptr);
    unlink_block(domain, block);
    ZORN_SYS_MUNMAP(block, block->cap);
}

size_t zorn_domain_quota(const zorn_domain_t *domain) {
    return domain->quota;
}

bool zorn_domain_set_quota(zorn_domain_t *domain, size_t quota_bytes) {
    size_t quota = quota_bytes ? quota_bytes : SIZE_MAX;
    if (domain->bytes > quota) return false;
    domain->quota = quota;
    return true;
}

size_t zorn_domain_bytes(const zorn_domain_t *domain) {
    return domain->bytes;
}

size_t zorn_domain_count(const zorn_domain_t *domain) {
    return domain->count;
}

void zorn_domain_keep_block(zorn_domain_t *domain, const void *ptr, bool check_owner) {
    if (!ptr) return;
    if (!check_owner) {
        block_of(domain, ptr)->kept = true;
        return;
    }
    /* A signal may leave foreign pointers in state. Only touch known headers. */
    for (zorn_block_t *block = domain->head; block; block = block->next) {
        if ((unsigned char *)block + block->offset == ptr) {
            block->kept = true;
            return;
        }
    }
}

size_t zorn_domain_release_unkept(zorn_domain_t *domain) {
    const size_t old_count = domain->count;
    for (zorn_block_t *block = domain->head; block;) {
        zorn_block_t *next = block->next;
        if (block->kept) {
            block->kept = false;
        } else {
            unlink_block(domain, block);
            ZORN_SYS_MUNMAP(block, block->cap);
        }
        block = next;
    }
    return old_count - domain->count;
}
