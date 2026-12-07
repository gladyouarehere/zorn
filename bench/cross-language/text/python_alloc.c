/* Count CPython allocator calls, including objects freed before the end of a run. */
#include <Python.h>
#include <stdatomic.h>
#include <stdint.h>

typedef struct { PyMemAllocatorEx previous; } domain_t;
static domain_t domains[3];
static _Atomic uint64_t counts[3];
static _Atomic int active;
static void *count_malloc(void *ctx, size_t size) {
    domain_t *d = ctx;
    if (atomic_load_explicit(&active, memory_order_relaxed)) atomic_fetch_add_explicit(&counts[d - domains], 1, memory_order_relaxed);
    return d->previous.malloc(d->previous.ctx, size);
}
static void *count_calloc(void *ctx, size_t n, size_t size) {
    domain_t *d = ctx;
    if (atomic_load_explicit(&active, memory_order_relaxed)) atomic_fetch_add_explicit(&counts[d - domains], 1, memory_order_relaxed);
    return d->previous.calloc(d->previous.ctx, n, size);
}
static void *count_realloc(void *ctx, void *ptr, size_t size) {
    domain_t *d = ctx;
    if (atomic_load_explicit(&active, memory_order_relaxed)) atomic_fetch_add_explicit(&counts[d - domains], 1, memory_order_relaxed);
    return d->previous.realloc(d->previous.ctx, ptr, size);
}
static void count_free(void *ctx, void *ptr) {
    domain_t *d = ctx;
    d->previous.free(d->previous.ctx, ptr);
}
void text_alloc_install(void) {
    const PyMemAllocatorDomain which[] = {PYMEM_DOMAIN_RAW, PYMEM_DOMAIN_MEM, PYMEM_DOMAIN_OBJ};
    for (unsigned i = 0; i < 3; ++i) {
        PyMem_GetAllocator(which[i], &domains[i].previous);
        PyMemAllocatorEx hooks = {&domains[i], count_malloc, count_calloc, count_realloc, count_free};
        PyMem_SetAllocator(which[i], &hooks);
    }
}
void text_alloc_start(void) {
    for (unsigned i = 0; i < 3; ++i) atomic_store_explicit(&counts[i], 0, memory_order_relaxed);
    atomic_store_explicit(&active, 1, memory_order_relaxed);
}
uint64_t text_alloc_stop(unsigned domain) {
    atomic_store_explicit(&active, 0, memory_order_relaxed);
    return domain < 3 ? atomic_load_explicit(&counts[domain], memory_order_relaxed) : 0;
}
uint64_t text_alloc_read(unsigned domain) {
    return domain < 3 ? atomic_load_explicit(&counts[domain], memory_order_relaxed) : 0;
}
