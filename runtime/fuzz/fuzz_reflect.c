#define _XOPEN_SOURCE 700
/* libFuzzer target: type-table checking and the reflective walker
 * (include/zorn_reflect.h) plus the checkpoint codec on arbitrary
 * verified tables.
 *
 * The input is a byte stream; once it is exhausted every read yields 0, and
 * 0 always selects the canonical valid choice. Byte 0 selects the mode:
 *
 *   even  RAW: an arbitrary descriptor table. Every count, size, index and
 *         offset is an encoded u32 (see small32), and field and variant lists
 *         exist only with at most FUZZ_LIST entries, allocated with exactly
 *         count entries, so the header's precondition "pointers/buffers must be
 *         readable" holds. zorn_reflect_types_problem must accept or name a type
 *         index below the count.
 *   odd   BUILT: a table built from fuzz choices with the layout rules of
 *         generated C (natural scalar layouts, C struct layout, Option as
 *         {u8 tag; T value}, payload enums per DESIGN.md §10.6.3).
 *         zorn_reflect_types_problem must accept it.
 *
 * types_problem checks only part of what a verified native layout guarantees
 * (it never looks at struct offsets, scalar sizes or enum names), so every
 * other function runs only on tables that also pass layout_ok below, the
 * harness's model of the compiler's layout guarantees. On such a table the
 * rest of the input materializes a value: inline bytes from the input, owned
 * buffers (Bytes, String, Seq, Arena) as exactly sized heap blocks whose
 * len/high/free list/tags/UTF-8 the input may make invalid, but whose cap
 * always matches the allocation (validate must be able to read what cap
 * promises). Then:
 *   - zorn_reflect_validate decides;
 *   - on a valid value: zorn_reflect_write succeeds with any options and emits
 *     JSON that parses; zorn_reflect_resolve on a fuzz or a type-guided path
 *     either fails with a code and reason or yields a valid sub-value;
 *     zorn_reflect_clone succeeds into a fresh domain, the clone is valid and
 *     reflects identically; zorn_reflect_walk_owned succeeds on both;
 *     zorn_zornstate_encode succeeds and zorn_zornstate_decode reads it back into a
 *     value that encodes to the same bytes (tables with handles: the decoder
 *     clears resource-token handles, so only success is required);
 *   - nothing leaks. */
#include "zorn_reflect.h"
#include "zorn_store.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size);

#define REQUIRE(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: fuzz_reflect invariant failed: %s\n", __FILE__, __LINE__, #cond); \
        abort(); \
    } \
} while (0)

enum {
    FUZZ_TYPES = 32,           /* at most this many descriptors */
    FUZZ_LIST = 16,            /* field and variant lists are allocated up to this count */
    FUZZ_TYPE_SIZE = 4096,     /* largest inline type the harness materializes */
    FUZZ_BUDGET = 64 * 1024,   /* bytes of owned buffers per input */
    FUZZ_NAME = 16,
};

/* ---- Input ------------------------------------------------------------------ */

typedef struct {
    const uint8_t *p;
    size_t n;
} src_t;

static uint8_t u8(src_t *s)
{
    if (!s->n) return 0;
    s->n--;
    return *s->p++;
}

static uint32_t u32(src_t *s)
{
    uint32_t v = 0;
    for (unsigned i = 0; i < 4; i++) v |= (uint32_t)u8(s) << (8 * i);
    return v;
}

/* 0x00-0xfd literal, 0xfe a little-endian u32 follows, 0xff UINT32_MAX. */
static uint32_t small32(src_t *s)
{
    uint8_t b = u8(s);
    return b < 0xfe ? b : b == 0xfe ? u32(s) : UINT32_MAX;
}

/* ---- Allocations, all released at the end of an input ------------------------- */

typedef struct {
    void **ptrs;
    size_t n, cap;
} pool_t;

static void *track(pool_t *pool, void *p)
{
    REQUIRE(p != NULL);
    if (pool->n == pool->cap) {
        size_t cap = pool->cap ? 2 * pool->cap : 64;
        void **grown = realloc(pool->ptrs, cap * sizeof(*grown));
        REQUIRE(grown != NULL);
        pool->ptrs = grown;
        pool->cap = cap;
    }
    pool->ptrs[pool->n++] = p;
    return p;
}

/* An exactly sized block (so ASan sees overreads) with the given alignment. */
static void *alloc(pool_t *pool, size_t size, size_t align)
{
    void *p = NULL;
    if (align < sizeof(void *)) align = sizeof(void *);
    REQUIRE(posix_memalign(&p, align, size ? size : 1) == 0);
    return track(pool, p);
}

static void pool_free(pool_t *pool)
{
    for (size_t i = 0; i < pool->n; i++) free(pool->ptrs[i]);
    free(pool->ptrs);
    *pool = (pool_t){0};
}

/* ---- RAW tables ---------------------------------------------------------------- */

static const char *name(src_t *s, pool_t *pool)
{
    uint8_t len = u8(s);
    if (len == 0xff) return NULL;
    len %= FUZZ_NAME + 1;
    char *text = alloc(pool, (size_t)len + 1, 1);
    for (uint8_t i = 0; i < len; i++) text[i] = (char)u8(s);
    text[len] = '\0';
    return text;
}

/* kind size align is_copy elem count payload_offset as small32, a flag byte
 * (bit 0: fields, bit 1: variants), then count fields {name, type, offset}
 * and count variant names, each name a length byte (0xff: NULL) and bytes. */
static uint32_t raw_table(src_t *s, pool_t *pool, zorn_type_desc_t *types, uint32_t *root)
{
    uint32_t n = 1 + u8(s) % FUZZ_TYPES;
    for (uint32_t i = 0; i < n; i++) {
        zorn_type_desc_t *t = &types[i];
        *t = (zorn_type_desc_t){0};
        t->kind = small32(s);
        t->size = small32(s);
        t->align = small32(s);
        t->is_copy = small32(s);
        t->elem = small32(s);
        t->count = small32(s);
        t->payload_offset = small32(s);
        uint8_t flags = u8(s);
        if ((flags & 1) && t->count <= FUZZ_LIST) {
            zorn_field_desc_t *f = alloc(pool, t->count * sizeof(*f), _Alignof(zorn_field_desc_t));
            for (uint32_t k = 0; k < t->count; k++) {
                f[k].name = name(s, pool);
                f[k].type = small32(s);
                f[k].offset = small32(s);
            }
            t->fields = f;
        }
        if ((flags & 2) && t->count <= FUZZ_LIST) {
            const char **v = alloc(pool, t->count * sizeof(*v), _Alignof(const char *));
            for (uint32_t k = 0; k < t->count; k++) v[k] = name(s, pool);
            t->variants = v;
        }
    }
    *root = small32(s) % n;
    return n;
}

/* ---- BUILT tables ------------------------------------------------------------- */

static const char *const field_names[] = {"a", "b", "count", "items", "next", "x"};
static const char *const variant_names[] = {"None", "Some", "Ok", "Err", "Empty", "Queue"};
static const char *const enum_names[] = {"red", "green", "blue", "idle", "busy"};

static uint32_t align_up(uint32_t v, uint32_t a) { return (v + a - 1) / a * a; }

static void scalar(zorn_type_desc_t *t, uint32_t kind)
{
    static const uint8_t sizes[] = {
        [ZORN_K_BOOL] = 1, [ZORN_K_I8] = 1, [ZORN_K_I16] = 2, [ZORN_K_I32] = 4, [ZORN_K_I64] = 8,
        [ZORN_K_U8] = 1, [ZORN_K_U16] = 2, [ZORN_K_U32] = 4, [ZORN_K_U64] = 8, [ZORN_K_USIZE] = 8,
        [ZORN_K_F32] = 4, [ZORN_K_F64] = 8,
    };
    *t = (zorn_type_desc_t){.kind = kind, .size = sizes[kind], .align = sizes[kind], .is_copy = 1};
}

/* A type below i, Copy-only if asked; UINT32_MAX if none. */
static uint32_t child(src_t *s, const zorn_type_desc_t *types, uint32_t i, bool copy)
{
    if (!i) return UINT32_MAX;
    uint32_t start = u8(s) % i;
    for (uint32_t k = 0; k < i; k++) {
        uint32_t c = (start + k) % i;
        if ((!copy || types[c].is_copy) && types[c].size <= FUZZ_TYPE_SIZE / 8) return c;
    }
    return UINT32_MAX;
}

static uint32_t built_table(src_t *s, pool_t *pool, zorn_type_desc_t *types, uint32_t *root)
{
    uint32_t n = 1 + u8(s) % FUZZ_TYPES;
    for (uint32_t i = 0; i < n; i++) {
        zorn_type_desc_t *t = &types[i];
        uint32_t kind = 1 + u8(s) % ZORN_K_STRING, c;
        switch (kind) {
        case ZORN_K_ENUM: {
            uint32_t count = 1 + u8(s) % 5;
            const char **v = alloc(pool, count * sizeof(*v), _Alignof(const char *));
            for (uint32_t k = 0; k < count; k++) v[k] = enum_names[k];
            *t = (zorn_type_desc_t){.kind = kind, .size = 4, .align = 4, .is_copy = 1, .count = count,
                                  .variants = v};
            break;
        }
        case ZORN_K_HANDLE:
            *t = (zorn_type_desc_t){.kind = kind, .size = 8, .align = 4, .is_copy = 1, .elem = u8(s) % n};
            break;
        case ZORN_K_STRUCT: {
            uint32_t count = 1 + u8(s) % 4, offset = 0, align = 1, is_copy = 1;
            zorn_field_desc_t *f = alloc(pool, count * sizeof(*f), _Alignof(zorn_field_desc_t));
            for (uint32_t k = 0; k < count; k++) {
                c = child(s, types, i, false);
                if (c == UINT32_MAX) c = i ? 0 : UINT32_MAX;
                if (c == UINT32_MAX || types[c].size > FUZZ_TYPE_SIZE / 8) { count = k; break; }
                offset = align_up(offset, types[c].align);
                f[k] = (zorn_field_desc_t){field_names[k], c, offset};
                offset += types[c].size;
                if (types[c].align > align) align = types[c].align;
                is_copy &= types[c].is_copy;
            }
            if (!count) { scalar(t, ZORN_K_U32); break; }
            *t = (zorn_type_desc_t){.kind = kind, .size = align_up(offset, align), .align = align,
                                  .is_copy = is_copy, .count = count, .fields = f};
            break;
        }
        case ZORN_K_ARRAY: {
            c = child(s, types, i, false);
            uint32_t count = 1 + u8(s) % 3;
            if (c == UINT32_MAX) { scalar(t, ZORN_K_U16); break; }
            *t = (zorn_type_desc_t){.kind = kind, .size = count * types[c].size, .align = types[c].align,
                                  .is_copy = types[c].is_copy, .elem = c, .count = count};
            break;
        }
        case ZORN_K_OPTION: {
            c = child(s, types, i, true);
            if (c == UINT32_MAX) { scalar(t, ZORN_K_BOOL); break; }
            uint32_t po = align_up(1, types[c].align);
            *t = (zorn_type_desc_t){.kind = kind, .size = align_up(po + types[c].size, types[c].align),
                                  .align = types[c].align, .is_copy = 1, .elem = c, .payload_offset = po};
            break;
        }
        case ZORN_K_ARENA:
            c = child(s, types, i, true);
            if (c == UINT32_MAX) { scalar(t, ZORN_K_U64); break; }
            *t = (zorn_type_desc_t){.kind = kind, .size = sizeof(zorn_arena_t), .align = _Alignof(zorn_arena_t),
                                  .elem = c};
            break;
        case ZORN_K_BYTES:
        case ZORN_K_STRING:
            *t = (zorn_type_desc_t){.kind = kind, .size = sizeof(zorn_bytes_t), .align = _Alignof(zorn_bytes_t)};
            break;
        case ZORN_K_SEQ:
            c = child(s, types, i, false);
            if (c == UINT32_MAX) { scalar(t, ZORN_K_I32); break; }
            *t = (zorn_type_desc_t){.kind = kind, .size = sizeof(zorn_seq_t), .align = _Alignof(zorn_seq_t),
                                  .elem = c};
            break;
        case ZORN_K_PAYLOAD_ENUM: {
            uint32_t count = 1 + u8(s) % 4, align = 4, max = 0, is_copy = 1;
            zorn_field_desc_t *f = alloc(pool, count * sizeof(*f), _Alignof(zorn_field_desc_t));
            const char **v = alloc(pool, count * sizeof(*v), _Alignof(const char *));
            for (uint32_t k = 0; k < count; k++) {
                uint8_t unit = u8(s);
                c = (unit & 1) ? UINT32_MAX : child(s, types, i, false);
                if (c == UINT32_MAX && k == count - 1 && !max) c = child(s, types, i, false);
                f[k] = (zorn_field_desc_t){variant_names[k], c, 0};
                v[k] = variant_names[k];
                if (c == UINT32_MAX) continue;
                if (types[c].size > max) max = types[c].size;
                if (types[c].align > align) align = types[c].align;
                is_copy &= types[c].is_copy;
            }
            if (!max) { scalar(t, ZORN_K_I8); break; }
            for (uint32_t k = 0; k < count; k++) f[k].offset = align;
            *t = (zorn_type_desc_t){.kind = kind, .size = align + align_up(max, align), .align = align,
                                  .is_copy = is_copy, .count = count, .payload_offset = align,
                                  .fields = f, .variants = v};
            break;
        }
        default:
            scalar(t, kind);
            break;
        }
    }
    *root = n - 1;
    return n;
}

/* ---- The layout guarantees of generated C ------------------------------------- */

static bool pow2(uint32_t v) { return v && !(v & (v - 1)); }

static bool layout_ok(const zorn_type_desc_t *types, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++) {
        const zorn_type_desc_t *t = &types[i];
        if (!t->size || !pow2(t->align) || t->align > 64 || t->size % t->align || t->size > FUZZ_TYPE_SIZE)
            return false;
        switch (t->kind) {
        case ZORN_K_BOOL: case ZORN_K_I8: case ZORN_K_I16: case ZORN_K_I32: case ZORN_K_I64:
        case ZORN_K_U8: case ZORN_K_U16: case ZORN_K_U32: case ZORN_K_U64: case ZORN_K_USIZE:
        case ZORN_K_F32: case ZORN_K_F64: {
            zorn_type_desc_t want;
            scalar(&want, t->kind);
            if (t->size != want.size || t->align != want.align || t->is_copy != 1) return false;
            break;
        }
        case ZORN_K_ENUM:
            if (t->size != 4 || t->align != 4 || t->is_copy != 1 || !t->count || !t->variants) return false;
            for (uint32_t k = 0; k < t->count; k++)
                if (!t->variants[k]) return false;
            break;
        case ZORN_K_HANDLE:
            if (t->size != 8 || t->align != 4 || t->is_copy != 1) return false;
            break;
        case ZORN_K_STRUCT: {
            uint32_t end = 0, align = 1, is_copy = 1;
            if (!t->count || !t->fields) return false;
            for (uint32_t k = 0; k < t->count; k++) {
                const zorn_field_desc_t *f = &t->fields[k];
                if (!f->name || f->type >= n) return false;
                const zorn_type_desc_t *ft = &types[f->type];
                if (!pow2(ft->align) || f->offset % ft->align || f->offset < end ||
                    ft->size > t->size || f->offset > t->size - ft->size)
                    return false;
                end = f->offset + ft->size;
                if (ft->align > align) align = ft->align;
                is_copy &= (uint32_t)(ft->is_copy == 1);
            }
            if (t->align != align || t->is_copy != is_copy) return false;
            break;
        }
        case ZORN_K_ARRAY:
            if (!t->count || t->elem >= n || (uint64_t)t->count * types[t->elem].size != t->size ||
                t->align != types[t->elem].align || t->is_copy != (uint32_t)(types[t->elem].is_copy == 1))
                return false;
            break;
        case ZORN_K_OPTION: {
            if (t->elem >= n) return false;
            const zorn_type_desc_t *e = &types[t->elem];
            if (e->is_copy != 1 || t->is_copy != 1 || !pow2(e->align) || t->align < e->align ||
                t->payload_offset < 1 || t->payload_offset % e->align || e->size > t->size ||
                t->payload_offset > t->size - e->size)
                return false;
            break;
        }
        case ZORN_K_ARENA:
            if (t->size != sizeof(zorn_arena_t) || t->align != _Alignof(zorn_arena_t) || t->is_copy ||
                t->elem >= n || types[t->elem].is_copy != 1)
                return false;
            break;
        case ZORN_K_PAYLOAD_ENUM:
            for (uint32_t k = 0; k < t->count; k++)
                if (!t->fields[k].name) return false; /* checked by types_problem; kept explicit */
            break;
        case ZORN_K_BYTES: case ZORN_K_STRING: case ZORN_K_SEQ:
            break; /* fully checked by types_problem */
        default:
            return false;
        }
    }
    return true;
}

/* ---- Materializing a value ------------------------------------------------------ */

typedef struct {
    src_t *s;
    pool_t *pool;
    const zorn_type_desc_t *types;
    size_t budget;
} mat_t;

/* Mostly a valid tag below count; 0xf0-0xff give count.. and UINT32_MAX. */
static uint32_t tag(mat_t *m, uint32_t count)
{
    uint8_t b = u8(m->s);
    if (b < 0xf0) return count ? b % count : 0;
    return b == 0xff ? UINT32_MAX : count + (b - 0xf0);
}

static uint32_t cap_for(mat_t *m, uint32_t max, size_t unit)
{
    uint32_t cap = u8(m->s) % (max + 1);
    if (!unit || (size_t)cap * unit > m->budget) return 0;
    m->budget -= (size_t)cap * unit;
    return cap;
}

/* len below cap, or an invalid one; data present iff cap, or the opposite. */
static void lengths(mat_t *m, uint32_t cap, uint32_t *len, bool *flip)
{
    uint8_t b = u8(m->s);
    *flip = false;
    if (b < 0xf0) { *len = b % (cap + 1); return; }
    *len = cap;
    switch (b & 3) {
    case 0: *len = cap + 1; break;
    case 1: *flip = true; break;
    case 2: *len = UINT32_MAX; break;
    default: *flip = true; *len = 0; break;
    }
}

static void fill(mat_t *m, uint32_t type, unsigned char *p);

static void fill_bytes(mat_t *m, unsigned char *p)
{
    zorn_bytes_t b = {0};
    bool flip;
    b.cap = cap_for(m, 12, 1);
    lengths(m, b.cap, &b.len, &flip);
    if (b.cap) {
        b.data = alloc(m->pool, b.cap, 1);
        for (uint32_t i = 0; i < b.cap; i++) b.data[i] = u8(m->s);
    }
    if (flip) b.data = b.cap ? NULL : alloc(m->pool, 1, 1);
    memcpy(p, &b, sizeof(b));
}

static void fill_seq(mat_t *m, const zorn_type_desc_t *t, unsigned char *p)
{
    const zorn_type_desc_t *e = &m->types[t->elem];
    zorn_seq_t q = {0};
    bool flip;
    q.cap = cap_for(m, 4, e->size);
    lengths(m, q.cap, &q.len, &flip);
    uint8_t misalign = u8(m->s);
    if (q.cap) {
        bool skew = misalign == 0xff && e->align > 1;
        unsigned char *data = alloc(m->pool, (size_t)q.cap * e->size + skew, e->align);
        memset(data, misalign, (size_t)q.cap * e->size + skew);
        q.data = data + skew;
        for (uint32_t i = 0; i < q.cap; i++) fill(m, t->elem, q.data + (size_t)i * e->size);
    }
    if (flip) q.data = q.cap ? NULL : alloc(m->pool, e->size, e->align);
    memcpy(p, &q, sizeof(q));
}

static void fill_arena(mat_t *m, const zorn_type_desc_t *t, unsigned char *p)
{
    const zorn_type_desc_t *e = &m->types[t->elem];
    zorn_arena_t a;
    zorn_arena_init_in(&a, e->size, e->align);
    uint8_t shape = u8(m->s);
    if (shape >= 0xf0) {
        if (shape & 1) a.stride += 1;
        else a.align *= 2;
    }
    a.cap = cap_for(m, 8, (size_t)a.stride + 4);
    uint8_t high = u8(m->s);
    a.high = high < 0xf0 ? high % (a.cap + 1) : a.cap + 1 + (high & 3u);
    if (a.cap) {
        a.slots = alloc(m->pool, (size_t)a.cap * a.stride, a.align);
        a.gens = alloc(m->pool, (size_t)a.cap * sizeof(uint32_t), _Alignof(uint32_t));
        memset(a.slots, u8(m->s), (size_t)a.cap * a.stride);
    }
    uint32_t live = 0, reusable[8], nreusable = 0;
    for (uint32_t i = 0; i < a.cap; i++) {
        uint32_t gen = 0;
        if (i < a.high) {
            uint8_t g = u8(m->s);
            switch (g & 3) {
            case 0: gen = 1 + 2 * (uint32_t)(g >> 2); break;
            case 1: gen = 2 + 2 * (uint32_t)(g >> 2); break;
            case 2: gen = ZORN_ARENA_NIL - 1; break;
            default: gen = g == 0xff ? ZORN_ARENA_NIL : (g & 0x80) ? u32(m->s) : 0; break;
            }
        } else if (u8(m->s) == 0xff) {
            gen = 1; /* used beyond high */
        }
        a.gens[i] = gen;
        if (gen & 1) {
            live++;
            if (gen != ZORN_ARENA_NIL) fill(m, t->elem, zorn_arena_slot(&a, i));
        } else if (gen && gen != ZORN_ARENA_NIL - 1) {
            reusable[nreusable++] = i;
        }
    }
    /* Free list: the reusable slots in order (or reversed), or fuzzed links. */
    uint8_t list = u8(m->s);
    if (list < 0xc0) {
        a.free_head = ZORN_ARENA_NIL;
        for (uint32_t k = 0; k < nreusable; k++) {
            uint32_t i = reusable[(list & 1) ? k : nreusable - 1 - k];
            memcpy(zorn_arena_slot(&a, i), &a.free_head, sizeof(uint32_t));
            a.free_head = i;
        }
    } else {
        for (uint32_t k = 0; k < nreusable; k++) {
            uint8_t l = u8(m->s);
            uint32_t link = l < 0xf0 ? (l % (a.high + 1) == a.high ? ZORN_ARENA_NIL : l % (a.high + 1)) : u32(m->s);
            memcpy(zorn_arena_slot(&a, reusable[k]), &link, sizeof(link));
        }
        uint8_t h = u8(m->s);
        a.free_head = h % (a.high + 1) == a.high ? ZORN_ARENA_NIL : h % (a.high + 1);
    }
    uint8_t count = u8(m->s);
    a.len = count < 0xf0 ? live : count == 0xff ? live + 1 : count & 15;
    memcpy(p, &a, sizeof(a));
}

static void fill(mat_t *m, uint32_t type, unsigned char *p)
{
    const zorn_type_desc_t *t = &m->types[type];
    switch (t->kind) {
    case ZORN_K_BOOL: {
        uint8_t b = u8(m->s);
        *p = b < 0xf0 ? (b & 1) : b;
        break;
    }
    case ZORN_K_ENUM: {
        uint32_t v = tag(m, t->count);
        memcpy(p, &v, sizeof(v));
        break;
    }
    case ZORN_K_PAYLOAD_ENUM: {
        uint32_t v = tag(m, t->count);
        memcpy(p, &v, sizeof(v));
        if (v < t->count && t->fields[v].type != UINT32_MAX) fill(m, t->fields[v].type, p + t->payload_offset);
        break;
    }
    case ZORN_K_OPTION: {
        uint8_t b = u8(m->s);
        *p = b < 0xf0 ? (b & 1) : b;
        if (*p == 1) fill(m, t->elem, p + t->payload_offset);
        break;
    }
    case ZORN_K_STRUCT:
        for (uint32_t k = 0; k < t->count; k++) fill(m, t->fields[k].type, p + t->fields[k].offset);
        break;
    case ZORN_K_ARRAY:
        for (uint32_t k = 0; k < t->count; k++) fill(m, t->elem, p + (size_t)k * m->types[t->elem].size);
        break;
    case ZORN_K_ARENA: fill_arena(m, t, p); break;
    case ZORN_K_BYTES: case ZORN_K_STRING: fill_bytes(m, p); break;
    case ZORN_K_SEQ: fill_seq(m, t, p); break;
    default:
        for (uint32_t k = 0; k < t->size; k++) p[k] = u8(m->s);
        break;
    }
}

/* ---- Checks on a valid value ---------------------------------------------------- */

static char *reflect(const zorn_type_desc_t *types, uint32_t type, const void *p, const zorn_reflect_options_t *opts)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    REQUIRE(zorn_reflect_write(types, type, p, opts, &j, &page));
    const char *text = zorn_json_data(&j);
    REQUIRE(text != NULL);
    zorn_json_doc_t doc = {0};
    zorn_json_error_t err;
    REQUIRE(zorn_json_parse_artifact(&doc, text, zorn_json_size(&j), &err));
    zorn_json_doc_destroy(&doc);
    char *copy = malloc(zorn_json_size(&j) + 1);
    REQUIRE(copy != NULL);
    memcpy(copy, text, zorn_json_size(&j) + 1);
    zorn_json_destroy(&j);
    return copy;
}

static bool count_arena(const zorn_arena_t *arena, uint32_t elem, void *user)
{
    (void)arena;
    (void)elem;
    ++*(size_t *)user;
    return true;
}

static bool count_bytes(const zorn_bytes_t *bytes, void *user)
{
    (void)bytes;
    ++*(size_t *)user;
    return true;
}

/* A path guided by the type: field and variant names, handle members and indices. */
static void guided_path(src_t *s, const zorn_type_desc_t *types, uint32_t type, char *out, size_t cap)
{
    size_t len = 0;
    out[0] = '\0';
    for (unsigned seg = 0; seg < 4; seg++) {
        while (types[type].kind == ZORN_K_OPTION) type = types[type].elem;
        const zorn_type_desc_t *t = &types[type];
        const char *member = NULL;
        uint32_t next = UINT32_MAX;
        if ((t->kind == ZORN_K_STRUCT || t->kind == ZORN_K_PAYLOAD_ENUM) && t->count) {
            const zorn_field_desc_t *f = &t->fields[u8(s) % t->count];
            member = f->name;
            next = f->type;
        } else if (t->kind == ZORN_K_HANDLE) {
            member = (u8(s) & 1) ? "gen" : "index";
        } else {
            break;
        }
        int n = snprintf(out + len, cap - len, "%s%s", seg ? "." : "", member);
        if (n < 0 || (size_t)n >= cap - len) break;
        len += (size_t)n;
        if (next == UINT32_MAX) break;
        type = next;
        while (types[type].kind == ZORN_K_OPTION) type = types[type].elem;
        uint32_t k = types[type].kind;
        if ((k == ZORN_K_ARRAY || k == ZORN_K_SEQ || k == ZORN_K_ARENA) && (u8(s) & 1)) {
            n = snprintf(out + len, cap - len, "[%u]", (unsigned)(u8(s) % 6));
            if (n < 0 || (size_t)n >= cap - len) break;
            len += (size_t)n;
            type = types[type].elem;
        }
    }
}

static bool has_handles(const zorn_type_desc_t *types, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++)
        if (types[i].kind == ZORN_K_HANDLE) return true;
    return false;
}

typedef struct {
    unsigned char *data;
    size_t len, cap;
} buf_t;

static bool buf_sink(void *user, const void *bytes, size_t len)
{
    buf_t *b = user;
    if (b->cap - b->len < len) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap - b->len < len) cap *= 2;
        unsigned char *grown = realloc(b->data, cap);
        REQUIRE(grown != NULL);
        b->data = grown;
        b->cap = cap;
    }
    memcpy(b->data + b->len, bytes, len);
    b->len += len;
    return true;
}

typedef struct {
    const unsigned char *data;
    size_t len;
} mem_t;

static bool mem_read_at(void *user, uint64_t offset, void *out, size_t len)
{
    const mem_t *m = user;
    REQUIRE(offset <= m->len && len <= m->len - offset);
    memcpy(out, m->data + offset, len);
    return true;
}

static void codec_round_trip(const zorn_type_desc_t *types, uint32_t n, uint32_t root, const void *value)
{
    static const char hash[] = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const zorn_zornstate_anchor_t anchor = {"x86_64-unknown-linux-gnu", 3, 2, 1, hash, hash};
    buf_t first = {0}, second = {0};
    zorn_zornstate_error_t err;
    REQUIRE(zorn_zornstate_encode(types, root, value, &anchor, buf_sink, &first, NULL, &err));
    mem_t m = {first.data, first.len};
    zorn_zornstate_reader_t reader = {mem_read_at, &m, first.len};
    void *state = NULL;
    zorn_domain_t *domain = NULL;
    REQUIRE(zorn_zornstate_decode(&reader, &anchor, types, root, NULL, &state, &domain, &err));
    const char *why = NULL;
    REQUIRE(zorn_reflect_validate(types, root, state, &why));
    if (!has_handles(types, n)) {
        REQUIRE(zorn_zornstate_encode(types, root, state, &anchor, buf_sink, &second, NULL, &err));
        REQUIRE(second.len == first.len && memcmp(second.data, first.data, first.len) == 0);
        zorn_reflect_options_t all = ZORN_REFLECT_UNPAGED;
        char *x = reflect(types, root, value, &all), *y = reflect(types, root, state, &all);
        REQUIRE(strcmp(x, y) == 0);
        free(x);
        free(y);
    }
    zorn_domain_destroy(domain);
    free(first.data);
    free(second.data);
}

static void deep(src_t *s, pool_t *pool, const zorn_type_desc_t *types, uint32_t n, uint32_t root)
{
    const zorn_type_desc_t *rt = &types[root];
    mat_t m = {s, pool, types, FUZZ_BUDGET};
    unsigned char *value = alloc(pool, rt->size, rt->align);
    memset(value, u8(s), rt->size);
    fill(&m, root, value);

    const char *why = NULL;
    if (!zorn_reflect_validate(types, root, value, &why)) {
        REQUIRE(why != NULL);
        return;
    }
    REQUIRE(why == NULL);

    /* Reflection with fuzzed paging. */
    uint8_t lb = u8(s), db = u8(s);
    zorn_reflect_options_t opts = {.offset = u8(s) % 4, .limit = lb ? lb % 16 : 64,
                                 .depth = db ? db % 6 : SIZE_MAX, .unpaged = u8(s) & 1};
    free(reflect(types, root, value, &opts));

    /* Path resolution. */
    char path[96];
    if (u8(s) & 1) {
        size_t len = u8(s) % (sizeof(path) - 1);
        for (size_t i = 0; i < len; i++) path[i] = (char)u8(s);
        path[len] = '\0';
    } else {
        guided_path(s, types, root, path, sizeof(path));
    }
    uint32_t type_out = UINT32_MAX;
    const void *ptr_out = NULL;
    zorn_path_error_t perr;
    if (zorn_reflect_resolve(types, n, root, value, path, &type_out, &ptr_out, &perr)) {
        REQUIRE(type_out < n && ptr_out != NULL);
        REQUIRE(zorn_reflect_validate(types, type_out, ptr_out, &why));
        zorn_reflect_options_t sub = ZORN_REFLECT_DEFAULTS;
        free(reflect(types, type_out, ptr_out, &sub));
    } else {
        REQUIRE(perr.code != NULL && perr.reason != NULL);
        if (perr.fields) REQUIRE(perr.field_count > 0);
    }

    /* Clone into a fresh domain. */
    size_t owned = 0, cloned = 0;
    REQUIRE(zorn_reflect_walk_owned(types, root, value, count_arena, count_bytes, &owned));
    zorn_domain_t *domain = zorn_domain_create(0);
    REQUIRE(domain != NULL);
    void *block = NULL;
    REQUIRE(posix_memalign(&block, rt->align < sizeof(void *) ? sizeof(void *) : rt->align, rt->size) == 0);
    unsigned char *copy = block;
    REQUIRE(zorn_reflect_clone(types, root, value, copy, domain));
    REQUIRE(zorn_reflect_validate(types, root, copy, &why));
    REQUIRE(zorn_reflect_walk_owned(types, root, copy, count_arena, count_bytes, &cloned));
    REQUIRE(owned == cloned);
    zorn_reflect_options_t all = ZORN_REFLECT_UNPAGED;
    char *x = reflect(types, root, value, &all), *y = reflect(types, root, copy, &all);
    REQUIRE(strcmp(x, y) == 0);
    free(x);
    free(y);
    free(copy);
    zorn_domain_destroy(domain);

    codec_round_trip(types, n, root, value);
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    src_t s = {data, size};
    pool_t pool = {0};
    zorn_type_desc_t types[FUZZ_TYPES];
    uint32_t root = 0, index = UINT32_MAX;
    bool built = u8(&s) & 1;
    uint32_t n = built ? built_table(&s, &pool, types, &root) : raw_table(&s, &pool, types, &root);
    const char *problem = zorn_reflect_types_problem(types, n, &index);
    if (built) {
        if (problem) fprintf(stderr, "fuzz_reflect: built table rejected at %u: %s\n", (unsigned)index, problem);
        REQUIRE(problem == NULL && layout_ok(types, n));
    }
    if (problem) REQUIRE(index < n);
    else if (layout_ok(types, n)) deep(&s, &pool, types, n, root);
    pool_free(&pool);
    return 0;
}
