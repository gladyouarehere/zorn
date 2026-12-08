#define _XOPEN_SOURCE 700
#include "zorn_mem.h"

#include <assert.h>
#include <setjmp.h>
#include <string.h>

static void expect_handle(zorn_handle_t h, uint32_t index, uint32_t gen)
{
    assert(h.index == index && h.gen == gen);
}

static void expect_domain(const zorn_domain_t *domain, size_t bytes, size_t count)
{
    assert(zorn_domain_bytes(domain) == bytes);
    assert(zorn_domain_count(domain) == count);
}

static zorn_handle_t put_u32(zorn_domain_t *domain, zorn_arena_t *a, uint32_t value)
{
    zorn_handle_t h;
    assert(zorn_arena_alloc_in(domain, a, &value, sizeof value, &h));
    return h;
}

static void expect_u32(const zorn_arena_t *a, zorn_handle_t h, uint32_t expected)
{
    uint32_t value;
    assert(zorn_arena_live(a, h));
    memcpy(&value, zorn_arena_slot(a, h.index), sizeof value);
    assert(value == expected);
}

static uint32_t rng_next(uint32_t *seed)
{
    *seed = *seed * UINT32_C(1664525) + UINT32_C(1013904223);
    return *seed >> 8;
}

static void test_model(void)
{
    enum { GROW_TO = 65, LIMIT = 80, STEPS = 3000 };
    struct { uint32_t gen, value, freed_at; } slots[LIMIT] = {0};
    zorn_handle_t history[STEPS];
    uint32_t seed = UINT32_C(0xe129337b), high = 0, len = 0, issued = 0;
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    zorn_arena_t arenas[2];
    for (size_t i = 0; i < 2; ++i)
        zorn_arena_init_in(&arenas[i], 4, 4);

    for (uint32_t step = 1; step <= STEPS; ++step) {
        uint32_t op = rng_next(&seed) % 4;
        if (step <= GROW_TO || (len < LIMIT && op < 2)) {
            uint32_t index = high, last_free = 0;
            // Find the latest free by timestamp, not by following arena links.
            for (uint32_t i = 0; i < high; ++i) {
                if (slots[i].freed_at > last_free) {
                    last_free = slots[i].freed_at;
                    index = i;
                }
            }
            if (index == high)
                ++high;
            assert(index < LIMIT);
            ++len;
            ++slots[index].gen;
            slots[index].value = rng_next(&seed) ^ (step << 24);
            slots[index].freed_at = 0;
            history[issued++] = (zorn_handle_t){index, slots[index].gen};
            for (size_t i = 0; i < 2; ++i) {
                zorn_handle_t h = put_u32(domain, &arenas[i], slots[index].value);
                expect_handle(h, index, slots[index].gen);
            }
        } else {
            zorn_handle_t h = history[rng_next(&seed) % issued];
            bool live = slots[h.index].gen == h.gen;
            for (size_t i = 0; i < 2; ++i) {
                assert(zorn_arena_live(&arenas[i], h) == live);
                if (op == 2)
                    assert(zorn_arena_free_in(&arenas[i], h) == live);
                else if (live)
                    expect_u32(&arenas[i], h, slots[h.index].value);
            }
            if (op == 2 && live) {
                ++slots[h.index].gen;
                slots[h.index].freed_at = step;
                --len;
            }
        }

        uint32_t cap = 8;
        while (cap < high)
            cap *= 2;
        for (size_t a = 0; a < 2; ++a) {
            assert(arenas[a].cap == cap && arenas[a].high == high && arenas[a].len == len);
            assert(!zorn_arena_live(&arenas[a], (zorn_handle_t){high, 1}));
            for (uint32_t i = 0; i < high; ++i) {
                uint32_t gen = slots[i].gen;
                assert(arenas[a].gens[i] == gen);
                if (gen & 1)
                    expect_u32(&arenas[a], (zorn_handle_t){i, gen}, slots[i].value);
                if (gen > 1)
                    assert(!zorn_arena_live(&arenas[a], (zorn_handle_t){i, gen - 1}));
                if (gen > 2)
                    assert(!zorn_arena_live(&arenas[a], (zorn_handle_t){i, gen - 2}));
            }
        }
    }

    for (size_t i = 0; i < 2; ++i)
        zorn_arena_destroy_in(domain, &arenas[i]);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void test_layouts(void)
{
    const uint32_t sizes[] = {1, 3, 4, 12, 4096};
    const uint32_t aligns[] = {1, 4, 8, 16};
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    for (size_t s = 0; s < sizeof sizes / sizeof sizes[0]; ++s) {
        for (size_t a = 0; a < sizeof aligns / sizeof aligns[0]; ++a) {
            uint32_t size = sizes[s], align = aligns[a];
            uint32_t slot_align = align < 4 ? 4 : align;
            uint32_t min_stride = size < 4 ? 4 : size;
            uint32_t stride = ((min_stride + slot_align - 1) / slot_align) * slot_align;
            zorn_arena_t arena;
            zorn_arena_init_in(&arena, size, align);
            assert(arena.stride == stride);
            unsigned char input[4096];
            zorn_handle_t handles[9];
            for (uint32_t i = 0; i < 9; ++i) {
                memset(input, (int)i + 1, size);
                assert(zorn_arena_alloc_in(domain, &arena, input, size, &handles[i]));
                expect_handle(handles[i], i, 1);
            }
            for (uint32_t i = 0; i < 9; ++i) {
                assert(zorn_arena_live(&arena, handles[i]));
                const unsigned char *slot = zorn_arena_slot(&arena, i);
                assert((uintptr_t)slot % slot_align == 0);
                memset(input, (int)i + 1, size);
                assert(memcmp(slot, input, size) == 0);
            }
            assert(zorn_arena_free_in(&arena, handles[3]));
            assert(!zorn_arena_live(&arena, handles[3]));
            assert(!zorn_arena_free_in(&arena, handles[3]));
            zorn_handle_t reused;
            memset(input, 0xa5, size);
            assert(zorn_arena_alloc_in(domain, &arena, input, size, &reused));
            expect_handle(reused, 3, 3);
            assert(!zorn_arena_live(&arena, handles[3]) && zorn_arena_live(&arena, reused));
            assert(memcmp(zorn_arena_slot(&arena, reused.index), input, size) == 0);
            expect_domain(domain, 16 * (stride + sizeof(uint32_t)), 2);
            zorn_arena_destroy_in(domain, &arena);
            expect_domain(domain, 0, 0);
        }
    }
    zorn_domain_destroy(domain);
}

static void test_retirement(void)
{
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    zorn_arena_t a;
    zorn_arena_init_in(&a, 4, 4);
    zorn_handle_t old = put_u32(domain, &a, 64);
    zorn_handle_t other = put_u32(domain, &a, 128);
    assert(zorn_arena_free_in(&a, other));
    a.gens[old.index] = UINT32_MAX - 2;
    zorn_handle_t last = {old.index, UINT32_MAX - 2};
    expect_u32(&a, last, 64);
    assert(zorn_arena_free_in(&a, last));
    assert(a.gens[old.index] == UINT32_MAX - 1 && a.len == 0);
    assert(!zorn_arena_live(&a, last) && !zorn_arena_free_in(&a, last));
    expect_handle(put_u32(domain, &a, 256), other.index, other.gen + 2);
    expect_handle(put_u32(domain, &a, 512), 2, 1);
    assert(a.gens[old.index] == UINT32_MAX - 1);
    assert(!zorn_arena_live(&a, old) && !zorn_arena_live(&a, last));
    zorn_arena_destroy_in(domain, &a);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void expect_same_arena(const zorn_arena_t *a, const zorn_arena_t *before)
{
    assert(a->slots == before->slots && a->gens == before->gens);
    assert(a->cap == before->cap && a->high == before->high && a->len == before->len);
    assert(a->free_head == before->free_head && a->stride == before->stride && a->align == before->align);
}

static void test_growth_failure(uint32_t old_cap, bool fail_second)
{
    size_t old_bytes = old_cap * (sizeof(uint64_t) + sizeof(uint32_t));
    uint32_t new_cap = old_cap == 0 ? 8 : 2 * old_cap;
    size_t slots_bytes = new_cap * sizeof(uint64_t);
    size_t new_bytes = slots_bytes + new_cap * sizeof(uint32_t);
    zorn_domain_t *domain = zorn_domain_create(old_bytes + new_bytes);
    assert(domain);
    zorn_arena_t a;
    zorn_arena_init_in(&a, 4, 8);
    for (uint32_t i = 0; i < old_cap; ++i)
        expect_handle(put_u32(domain, &a, 3 * i + 1), i, 1);

    // Leave too little room for slots, or enough for slots but not generations.
    size_t fill_bytes = fail_second ? 1 : new_bytes - slots_bytes + 1;
    unsigned char *fill = zorn_domain_alloc(domain, fill_bytes, 1);
    assert(fill);
    memset(fill, 0x7b, fill_bytes);
    size_t old_count = old_cap == 0 ? 0 : 2;
    zorn_arena_t before = a;
    uint32_t value = 99;
    zorn_handle_t h;
    assert(!zorn_arena_alloc_in(domain, &a, &value, sizeof value, &h));
    expect_same_arena(&a, &before);
    expect_domain(domain, old_bytes + fill_bytes, old_count + 1);
    for (size_t i = 0; i < fill_bytes; ++i)
        assert(fill[i] == 0x7b);
    for (uint32_t i = 0; i < old_cap; ++i)
        expect_u32(&a, (zorn_handle_t){i, 1}, 3 * i + 1);

    zorn_domain_free(domain, fill);
    if (old_cap > 0) {
        // The source slot must stay readable until growth copies the new element.
        const void *elem = zorn_arena_slot(&a, old_cap - 1);
        assert(zorn_arena_alloc_in(domain, &a, elem, sizeof value, &h));
        value = 3 * (old_cap - 1) + 1;
    } else {
        h = put_u32(domain, &a, value);
    }
    expect_handle(h, old_cap, 1);
    expect_u32(&a, h, value);
    assert(a.cap == new_cap && a.high == old_cap + 1 && a.len == old_cap + 1);
    for (uint32_t i = 0; i < old_cap; ++i)
        expect_u32(&a, (zorn_handle_t){i, 1}, 3 * i + 1);
    expect_domain(domain, new_bytes, 2);
    zorn_arena_destroy_in(domain, &a);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void test_clone(uint32_t size, uint32_t align, uint32_t stride, bool exact, bool fail_second)
{
    enum { SRC_SIZE = 12, SRC_STRIDE = 16, USED = 10, CAP = 16 };
    const uint32_t free_order[] = {2, 7, 4};
    zorn_domain_t *source_domain = zorn_domain_create(0);
    assert(source_domain);
    zorn_arena_t src;
    zorn_arena_init_in(&src, SRC_SIZE, 8);
    unsigned char input[31];
    zorn_handle_t handles[USED];
    for (uint32_t i = 0; i < USED; ++i) {
        memset(input, (int)i + 1, SRC_SIZE);
        assert(zorn_arena_alloc_in(source_domain, &src, input, SRC_SIZE, &handles[i]));
        expect_handle(handles[i], i, 1);
    }
    assert(zorn_arena_free_in(&src, handles[5]));
    assert(zorn_arena_alloc_in(source_domain, &src, input, SRC_SIZE, &handles[5]));
    expect_handle(handles[5], 5, 3);
    for (size_t i = 0; i < 3; ++i)
        assert(zorn_arena_free_in(&src, handles[free_order[i]]));

    zorn_arena_t src_before = src;
    unsigned char slots_before[CAP * SRC_STRIDE];
    uint32_t gens_before[CAP];
    assert(src.cap == CAP && src.stride == SRC_STRIDE);
    /* Spare payload is not state and must not be copied into a new domain. */
    memset(zorn_arena_slot(&src, USED), 0x5a, (CAP - USED) * SRC_STRIDE);
    memcpy(slots_before, src.slots, sizeof slots_before);
    memcpy(gens_before, src.gens, sizeof gens_before);

    size_t slots_bytes = CAP * stride;
    size_t gen_bytes = sizeof gens_before;
    size_t fill_bytes = fail_second ? 1 : gen_bytes + 1;
    zorn_domain_t *domain = zorn_domain_create(slots_bytes + gen_bytes);
    assert(domain);
    unsigned char *fill = zorn_domain_alloc(domain, fill_bytes, 1);
    assert(fill);
    memset(fill, 0x36, fill_bytes);
    zorn_arena_t dst;
    zorn_arena_init_in(&dst, 32, 32);
    zorn_arena_t dst_before = dst;
    bool ok = exact ? zorn_arena_clone_in(domain, &src, &dst)
                    : zorn_arena_clone_shape_in(domain, &src, &dst, size, align);
    assert(!ok);
    expect_same_arena(&dst, &dst_before);
    expect_same_arena(&src, &src_before);
    assert(memcmp(src.slots, slots_before, sizeof slots_before) == 0);
    assert(memcmp(src.gens, gens_before, gen_bytes) == 0);
    expect_domain(source_domain, sizeof slots_before + gen_bytes, 2);
    expect_domain(domain, fill_bytes, 1);
    for (size_t i = 0; i < fill_bytes; ++i)
        assert(fill[i] == 0x36);

    zorn_domain_free(domain, fill);
    ok = exact ? zorn_arena_clone_in(domain, &src, &dst)
               : zorn_arena_clone_shape_in(domain, &src, &dst, size, align);
    assert(ok);
    assert(dst.slots != src.slots && dst.gens != src.gens);
    assert(dst.cap == src.cap && dst.high == src.high && dst.len == src.len);
    assert(dst.free_head == src.free_head && dst.stride == stride);
    assert(memcmp(dst.gens, gens_before, gen_bytes) == 0);
    if (exact) {
        assert(dst.align == src.align);
        assert(memcmp(dst.slots, slots_before, USED * SRC_STRIDE) == 0);
        unsigned char zero[(CAP - USED) * SRC_STRIDE] = {0};
        assert(memcmp(zorn_arena_slot(&dst, USED), zero, sizeof zero) == 0);
    }
    for (uint32_t i = 0; i < USED; ++i) {
        bool live = (gens_before[i] & 1) != 0;
        assert(zorn_arena_live(&dst, handles[i]) == live);
        if (live) {
            unsigned char *slot = zorn_arena_slot(&dst, i);
            assert((uintptr_t)slot % align == 0);
            if (!exact) {
                for (uint32_t j = 0; j < size; ++j)
                    assert(slot[j] == 0);
            }
            slot[0] = 0xff;
        }
    }
    assert(!zorn_arena_live(&dst, (zorn_handle_t){5, 1}));
    assert(memcmp(src.slots, slots_before, sizeof slots_before) == 0);

    memset(input, 0x58, sizeof input);
    for (size_t j = 3; j > 0; --j) {
        zorn_handle_t original, copied;
        assert(zorn_arena_alloc_in(source_domain, &src, input, SRC_SIZE, &original));
        assert(zorn_arena_alloc_in(domain, &dst, input, size, &copied));
        expect_handle(original, free_order[j - 1], 3);
        expect_handle(copied, original.index, original.gen);
        assert(memcmp(zorn_arena_slot(&dst, copied.index), input, size) == 0);
        assert(!zorn_arena_live(&dst, handles[copied.index]));
    }
    expect_domain(domain, slots_bytes + gen_bytes, 2);
    zorn_arena_destroy_in(source_domain, &src);
    expect_domain(source_domain, 0, 0);
    zorn_domain_destroy(source_domain);
    assert(zorn_arena_live(&dst, handles[0]));
    assert(*(unsigned char *)zorn_arena_slot(&dst, handles[0].index) == 0xff);
    zorn_arena_destroy_in(domain, &dst);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

static void test_empty_and_overflow(void)
{
    zorn_domain_t *domain = zorn_domain_create(1);
    assert(domain);
    void *fill = zorn_domain_alloc(domain, 1, 1);
    assert(fill);
    zorn_arena_t src, dst, shape, expected, overflow;
    zorn_arena_init_in(&src, 3, 1);
    zorn_arena_init_in(&dst, 32, 32);
    zorn_arena_init_in(&shape, 32, 32);
    zorn_arena_init_in(&expected, 12, 8);
    assert(zorn_arena_clone_in(domain, &src, &dst));
    assert(zorn_arena_clone_shape_in(domain, &src, &shape, 12, 8));
    expect_same_arena(&dst, &src);
    expect_same_arena(&shape, &expected);
    expect_domain(domain, 1, 1);
    zorn_arena_destroy_in(domain, &src);
    zorn_arena_destroy_in(domain, &dst);
    zorn_arena_destroy_in(domain, &shape);
    expect_domain(domain, 1, 1);
    zorn_domain_free(domain, fill);
    zorn_domain_destroy(domain);

    domain = zorn_domain_create(1024);
    assert(domain);
    zorn_arena_init_in(&overflow, UINT32_MAX, 4);
    zorn_arena_t before = overflow;
    unsigned char input = 0x7b;
    zorn_handle_t h;
    assert(!zorn_arena_alloc_in(domain, &overflow, &input, UINT32_MAX, &h));
    expect_same_arena(&overflow, &before);
    assert(input == 0x7b);
    expect_domain(domain, 0, 0);
    zorn_arena_destroy_in(domain, &overflow);
    zorn_domain_destroy(domain);
}

static jmp_buf trap_env;
static uint32_t trap_code, trap_site;

static void record_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    (void)ctx;
    trap_code = code;
    trap_site = site;
    longjmp(trap_env, 1);
}

/* zorn_arena_at must trap with TRAP_STALE_HANDLE at the given site for h. */
static void expect_stale_trap(const zorn_arena_t *a, zorn_handle_t h, uint32_t site)
{
    static const zorn_host_api_t api = {.abi_version = ZORN_RT_ABI_VERSION,
                                      .api_size = sizeof(zorn_host_api_t), .trap = record_trap};
    zorn_ctx_t ctx = {.api = &api};
    trap_code = 0;
    trap_site = 0;
    if (setjmp(trap_env) == 0) {
        (void)zorn_arena_at(&ctx, a, h, site);
        assert(!"zorn_arena_at returned for an invalid handle");
    }
    assert(trap_code == ZORN_TRAP_STALE_HANDLE && trap_site == site);
}

/* A handle that is not live is rejected by every entry point and changes nothing. */
static void expect_invalid_handle(zorn_arena_t *a, zorn_handle_t h, uint32_t site)
{
    zorn_arena_t before = *a;
    uint32_t gens_before[16];
    assert(a->cap <= 16);
    memcpy(gens_before, a->gens, a->cap * sizeof(uint32_t));
    assert(!zorn_arena_live(a, h));
    assert(!zorn_arena_free_in(a, h));
    expect_stale_trap(a, h, site);
    assert(a->slots == before.slots && a->gens == before.gens && a->cap == before.cap);
    assert(a->high == before.high && a->len == before.len && a->free_head == before.free_head);
    assert(memcmp(a->gens, gens_before, a->cap * sizeof(uint32_t)) == 0);
}

/* §5.4: never-used, out-of-range, even and stale handles are invalid; live ones work. */
static void test_invalid_handle_probes(void)
{
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    zorn_arena_t a;
    zorn_arena_init_in(&a, 4, 4);
    zorn_handle_t h0 = put_u32(domain, &a, 10), h1 = put_u32(domain, &a, 11);
    zorn_handle_t h2 = put_u32(domain, &a, 12);
    assert(zorn_arena_free_in(&a, h1));
    assert(a.cap == 8 && a.high == 3 && a.len == 2);
    // Slots [high, cap) are allocated but never used: generation 0.
    for (uint32_t i = a.high; i < a.cap; ++i)
        assert(a.gens[i] == 0);

    expect_invalid_handle(&a, (zorn_handle_t){3, 1}, 101);           /* never used, index == high */
    expect_invalid_handle(&a, (zorn_handle_t){7, 1}, 102);           /* never used, last of cap */
    expect_invalid_handle(&a, (zorn_handle_t){3, 0}, 103);           /* never used, gen 0 */
    expect_invalid_handle(&a, (zorn_handle_t){8, 1}, 104);           /* index == cap */
    expect_invalid_handle(&a, (zorn_handle_t){1000, 1}, 105);        /* far beyond cap */
    expect_invalid_handle(&a, (zorn_handle_t){ZORN_ARENA_NIL, 1}, 106); /* free-list sentinel */
    expect_invalid_handle(&a, (zorn_handle_t){UINT32_MAX - 1, UINT32_MAX}, 107);
    expect_invalid_handle(&a, (zorn_handle_t){0, 0}, 108);           /* used slot, gen 0 */
    expect_invalid_handle(&a, (zorn_handle_t){0, 2}, 109);           /* even gen on live slot */
    expect_invalid_handle(&a, (zorn_handle_t){0, 3}, 110);           /* future gen */
    expect_invalid_handle(&a, h1, 111);                            /* stale (freed) */
    expect_invalid_handle(&a, (zorn_handle_t){1, 2}, 112);           /* even gen == free slot's gen */

    // Live handles are unaffected by the probes and still resolve.
    expect_u32(&a, h0, 10);
    expect_u32(&a, h2, 12);
    static const zorn_host_api_t api = {.abi_version = ZORN_RT_ABI_VERSION,
                                      .api_size = sizeof(zorn_host_api_t), .trap = record_trap};
    zorn_ctx_t ctx = {.api = &api};
    assert(zorn_arena_at(&ctx, &a, h2, 113) == zorn_arena_slot(&a, 2));

    // Empty arena: no buffers, every handle is out of range.
    zorn_arena_t empty;
    zorn_arena_init_in(&empty, 4, 4);
    assert(!zorn_arena_live(&empty, (zorn_handle_t){0, 1}));
    assert(!zorn_arena_free_in(&empty, (zorn_handle_t){0, 1}));
    expect_stale_trap(&empty, (zorn_handle_t){0, 1}, 114);
    assert(empty.slots == NULL && empty.gens == NULL && empty.len == 0);

    zorn_arena_destroy_in(domain, &a);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

/* §5.4: LIFO free list. Free slot 0 then slot 2; the next allocations reuse 2, then 0. */
static void test_free_list_order(void)
{
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    zorn_arena_t a;
    zorn_arena_init_in(&a, 4, 4);
    zorn_handle_t h[3];
    for (uint32_t i = 0; i < 3; ++i) {
        h[i] = put_u32(domain, &a, 100 + i);
        expect_handle(h[i], i, 1);
    }
    assert(zorn_arena_free_in(&a, h[0]));
    assert(a.free_head == 0 && a.gens[0] == 2);
    assert(zorn_arena_free_in(&a, h[2]));
    assert(a.free_head == 2 && a.gens[2] == 2 && a.len == 1 && a.high == 3);
    uint32_t link;
    memcpy(&link, zorn_arena_slot(&a, 2), sizeof link);
    assert(link == 0);
    memcpy(&link, zorn_arena_slot(&a, 0), sizeof link);
    assert(link == ZORN_ARENA_NIL);

    zorn_handle_t first = put_u32(domain, &a, 200);
    expect_handle(first, 2, 3);
    assert(a.free_head == 0);
    zorn_handle_t second = put_u32(domain, &a, 201);
    expect_handle(second, 0, 3);
    assert(a.free_head == ZORN_ARENA_NIL && a.high == 3 && a.len == 3);
    expect_handle(put_u32(domain, &a, 202), 3, 1);

    expect_u32(&a, first, 200);
    expect_u32(&a, second, 201);
    expect_u32(&a, h[1], 101);
    assert(!zorn_arena_live(&a, h[0]) && !zorn_arena_live(&a, h[2]));

    // The order is a function of the operations alone: a second arena agrees.
    zorn_arena_t b;
    zorn_arena_init_in(&b, 4, 4);
    for (uint32_t i = 0; i < 3; ++i)
        expect_handle(put_u32(domain, &b, i), i, 1);
    assert(zorn_arena_free_in(&b, (zorn_handle_t){0, 1}));
    assert(zorn_arena_free_in(&b, (zorn_handle_t){2, 1}));
    expect_handle(put_u32(domain, &b, 0), 2, 3);
    expect_handle(put_u32(domain, &b, 0), 0, 3);

    zorn_arena_destroy_in(domain, &a);
    zorn_arena_destroy_in(domain, &b);
    expect_domain(domain, 0, 0);
    zorn_domain_destroy(domain);
}

/* §7.1: a stride that does not fit u32 refuses every allocation without publishing. */
static void test_stride_overflow(void)
{
    static const struct { uint32_t size, align; } cases[] = {
        {UINT32_MAX, 4}, {UINT32_MAX - 2, 8}, {UINT32_MAX - 6, 16},
        {UINT32_C(0x80000001), UINT32_C(0x80000000)}, {1, UINT32_C(0x80000000)}, {12, 8},
    };
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    for (size_t c = 0; c < sizeof cases / sizeof cases[0]; ++c) {
        uint64_t align = cases[c].align < 4 ? 4 : cases[c].align;
        uint64_t size = cases[c].size < 4 ? 4 : cases[c].size;
        uint64_t stride = (size + align - 1) / align * align;
        zorn_arena_t a;
        zorn_arena_init_in(&a, cases[c].size, cases[c].align);
        if (stride <= UINT32_MAX) {
            assert(a.stride == stride);
            continue;
        }
        zorn_arena_t before = a;
        unsigned char input[8] = {0x7b, 0x7b, 0x7b, 0x7b, 0x7b, 0x7b, 0x7b, 0x7b};
        zorn_handle_t h = {0x5a5a5a5a, 0x5a5a5a5a};
        for (int attempt = 0; attempt < 2; ++attempt) {
            assert(!zorn_arena_alloc_in(domain, &a, input, 1, &h));
            expect_same_arena(&a, &before);
            assert(a.slots == NULL && a.gens == NULL && a.cap == 0 && a.len == 0);
            assert(h.index == 0x5a5a5a5a && h.gen == 0x5a5a5a5a);
            expect_domain(domain, 0, 0);
        }
        for (size_t i = 0; i < sizeof input; ++i)
            assert(input[i] == 0x7b);
        zorn_arena_destroy_in(domain, &a);
        expect_domain(domain, 0, 0);
    }
    // Largest stride that fits: computed exactly, growth is refused by the byte count.
    zorn_domain_t *quota = zorn_domain_create(1 << 20);
    assert(quota);
    zorn_arena_t big;
    zorn_arena_init_in(&big, UINT32_MAX - 3, 4);
    assert(big.stride == UINT32_MAX - 3);
    zorn_arena_t before = big;
    unsigned char byte = 1;
    zorn_handle_t h;
    assert(!zorn_arena_alloc_in(quota, &big, &byte, 1, &h));
    expect_same_arena(&big, &before);
    expect_domain(quota, 0, 0);
    zorn_domain_destroy(quota);
    zorn_domain_destroy(domain);
}

/* Probe growth of a full arena described by boundary metadata only: the refused
 * growth must never read, free or replace the existing buffers. */
static void expect_growth_refused(zorn_domain_t *domain, uint32_t cap, uint32_t stride)
{
    uint64_t fake_slots[4] = {0x1111, 0x2222, 0x3333, 0x4444};
    uint32_t fake_gens[4] = {1, 3, 5, 7};
    zorn_arena_t a = {.slots = fake_slots, .gens = fake_gens, .cap = cap, .high = cap, .len = cap,
                    .free_head = ZORN_ARENA_NIL, .stride = stride, .align = 4};
    zorn_arena_t before = a;
    size_t bytes = zorn_domain_bytes(domain), count = zorn_domain_count(domain);
    uint32_t value = 0x7b7b7b7b;
    zorn_handle_t h = {0x5a5a5a5a, 0x5a5a5a5a};
    assert(!zorn_arena_alloc_in(domain, &a, &value, sizeof value, &h));
    expect_same_arena(&a, &before);
    assert(h.index == 0x5a5a5a5a && h.gen == 0x5a5a5a5a && value == 0x7b7b7b7b);
    expect_domain(domain, bytes, count);
    assert(fake_slots[0] == 0x1111 && fake_slots[3] == 0x4444);
    assert(fake_gens[0] == 1 && fake_gens[3] == 7);
}

/* §§7.1, 7.7: slot-count and byte-count overflow refuse growth without a partial publish. */
static void test_byte_count_overflow(void)
{
    zorn_domain_t *unlimited = zorn_domain_create(0);
    zorn_domain_t *quota = zorn_domain_create(1 << 20);
    assert(unlimited && quota);
    // Slot count: cap already at the largest usable count (UINT32_MAX is the NIL index).
    expect_growth_refused(unlimited, UINT32_MAX - 1, 4);
    // cap * stride = 2^62 bytes: representable in size_t, no mapping can hold it.
    expect_growth_refused(unlimited, UINT32_C(0x40000000), UINT32_C(0x80000000));
    // Doubling clamps to UINT32_MAX - 1; (2^32 - 2) * (2^32 - 4) wraps to 8 in 32 bits.
    expect_growth_refused(unlimited, UINT32_C(0x80000000), UINT32_MAX - 3);
    // The same boundaries against a byte quota: refused before anything is charged.
    expect_growth_refused(quota, UINT32_C(0x80000000), 4);
    expect_growth_refused(quota, UINT32_C(0x40000000), UINT32_C(0x80000000));
    expect_growth_refused(quota, UINT32_C(0x80000000), UINT32_MAX - 3);
    // Slots fit the quota but generations do not: the staged slot buffer is released.
    void *fill = zorn_domain_alloc(quota, (1 << 20) - 16 * 4 - 8, 1);
    assert(fill);
    expect_growth_refused(quota, 8, 4);
    zorn_domain_free(quota, fill);
    expect_domain(quota, 0, 0);
    expect_domain(unlimited, 0, 0);
    zorn_domain_destroy(quota);
    zorn_domain_destroy(unlimited);
}

int main(void)
{
    test_model();
    test_layouts();
    test_retirement();
    test_empty_and_overflow();
    test_invalid_handle_probes();
    test_free_list_order();
    test_stride_overflow();
    test_byte_count_overflow();
    for (unsigned second = 0; second < 2; ++second) {
        test_growth_failure(0, second != 0);
        test_growth_failure(8, second != 0);
        test_clone(12, 8, 16, true, second != 0);
        test_clone(31, 16, 32, false, second != 0);
        test_clone(1, 1, 4, false, second != 0);
    }
    return 0;
}
