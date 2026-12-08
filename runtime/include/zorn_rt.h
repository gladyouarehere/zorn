#ifndef ZORN_RT_H
#define ZORN_RT_H

#include <float.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if !defined(__BYTE_ORDER__) || !defined(__ORDER_LITTLE_ENDIAN__) || \
    __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error "zorn ABI 1 requires a little-endian target"
#endif

/* These targets have downward-growing stacks and a physical frame sample. */
#if !(defined(__x86_64__) || defined(__aarch64__) || \
      (defined(__riscv_xlen) && __riscv_xlen == 64))
#error "zorn ABI 1 has no stack frame primitive for this target"
#endif
#if defined(__has_builtin)
#if !__has_builtin(__builtin_frame_address)
#error "zorn ABI 1 requires __builtin_frame_address"
#endif
#elif !defined(__GNUC__)
#error "zorn ABI 1 requires __builtin_frame_address"
#endif

_Static_assert(sizeof(void *) == 8 && sizeof(long) == 8 && sizeof(int) == 4 &&
               sizeof(size_t) == 8 && sizeof(uintptr_t) == 8,
               "zorn ABI 1 requires LP64");
_Static_assert(FLT_EVAL_METHOD == 0, "zorn ABI 1 requires nominal float precision");
_Static_assert(FLT_RADIX == 2 && sizeof(float) == 4 && FLT_MANT_DIG == 24 &&
               FLT_MIN_EXP == -125 && FLT_MAX_EXP == 128 && sizeof(double) == 8 &&
               DBL_MANT_DIG == 53 && DBL_MIN_EXP == -1021 && DBL_MAX_EXP == 1024,
               "zorn ABI 1 requires binary32 and binary64");

#define ZORN_RT_ABI_VERSION 1u
#define ZORN_CELL_DESCRIBE_SYMBOL "zorn_cell_describe"
#define ZORN_UNIT_DESCRIBE_SYMBOL "zorn_unit_describe"
#define ZORN_ARENA_NIL UINT32_MAX
#define ZORN_POLL_DEADLINE UINT32_C(1)
#define ZORN_POLL_INTERRUPT UINT32_C(2)

/* A28 admission ceilings: stack_limit is at least low + 2*F + H. */
#define ZORN_STACK_FRAME_MAX (256u * 1024u)
#define ZORN_STACK_HOST_MAX (256u * 1024u)

#define ZORN_TRAP_INT_OVERFLOW UINT32_C(1)
#define ZORN_TRAP_DIV_ZERO UINT32_C(2)
#define ZORN_TRAP_SHIFT_RANGE UINT32_C(3)
#define ZORN_TRAP_CAST_RANGE UINT32_C(4)
#define ZORN_TRAP_INDEX_OOB UINT32_C(5)
#define ZORN_TRAP_STALE_HANDLE UINT32_C(6)
#define ZORN_TRAP_UNWRAP_NONE UINT32_C(7)
#define ZORN_TRAP_ASSERT UINT32_C(8)
#define ZORN_TRAP_OOM UINT32_C(9)
#define ZORN_TRAP_STACK_OVERFLOW UINT32_C(10)
#define ZORN_TRAP_DEADLINE UINT32_C(11)
#define ZORN_TRAP_INTERRUPT UINT32_C(12)
#define ZORN_TRAP_INVALID_STATE UINT32_C(13)
#define ZORN_TRAP_SIGNAL_BASE UINT32_C(100)

enum {
    ZORN_K_BOOL = 1,
    ZORN_K_I8, ZORN_K_I16, ZORN_K_I32, ZORN_K_I64,
    ZORN_K_U8, ZORN_K_U16, ZORN_K_U32, ZORN_K_U64, ZORN_K_USIZE,
    ZORN_K_F32, ZORN_K_F64,
    ZORN_K_ENUM, ZORN_K_STRUCT, ZORN_K_ARRAY, ZORN_K_OPTION, ZORN_K_HANDLE, ZORN_K_ARENA,
    ZORN_K_BYTES, /* A62 */
    ZORN_K_PAYLOAD_ENUM, /* u32 tag at 0; fields[i] per variant, type UINT32_MAX for a unit variant (DESIGN.md §10.6.3) */
    ZORN_K_SEQ,
    ZORN_K_STRING /* A79: a zorn_bytes_t whose bytes are well-formed UTF-8 (DESIGN.md §10.6.18) */
};
_Static_assert(ZORN_K_ARENA == 18 && ZORN_K_BYTES == 19 && ZORN_K_PAYLOAD_ENUM == 20 &&
               ZORN_K_SEQ == 21 && ZORN_K_STRING == 22,
               "zorn ABI 1 type kinds");

enum { ZORN_UNIT_EVAL = 1, ZORN_UNIT_EXEC = 2 };

typedef void (*zorn_fnptr_t)(void);
typedef struct zorn_handle { uint32_t index, gen; } zorn_handle_t;
typedef struct zorn_str { const char *ptr; size_t len; } zorn_str_t;
typedef struct zorn_arena {
    void *slots;
    uint32_t *gens;
    uint32_t cap, high, len, free_head, stride, align;
} zorn_arena_t;

/* A62: an owned growable byte buffer. data is NULL iff cap is 0; bytes [0, len) are the value. */
typedef struct zorn_bytes {
    uint8_t *data;
    uint32_t len, cap;
} zorn_bytes_t;
#define ZORN_BYTES_MAX UINT32_MAX

/* The same layout as Bytes, with len and cap counted in elements. */
typedef zorn_bytes_t zorn_seq_t;

_Static_assert(sizeof(zorn_handle_t) == 8 && _Alignof(zorn_handle_t) == 4 &&
               offsetof(zorn_handle_t, gen) == 4, "zorn ABI 1 handle layout");
_Static_assert(sizeof(zorn_arena_t) == 40 && _Alignof(zorn_arena_t) == 8 &&
               offsetof(zorn_arena_t, gens) == 8 && offsetof(zorn_arena_t, cap) == 16,
               "zorn ABI 1 arena layout");
_Static_assert(sizeof(zorn_bytes_t) == 16 && _Alignof(zorn_bytes_t) == 8 &&
               offsetof(zorn_bytes_t, len) == 8 && offsetof(zorn_bytes_t, cap) == 12,
               "zorn ABI 1 bytes layout");
_Static_assert(sizeof(zorn_str_t) == 16 && _Alignof(zorn_str_t) == 8 &&
               offsetof(zorn_str_t, len) == 8, "zorn ABI 1 string layout");

typedef struct zorn_host_api zorn_host_api_t;
typedef struct zorn_ctx {
    const zorn_host_api_t *api;
    _Atomic uint32_t poll;
    volatile uint32_t reserved; /* active invariant index + 1; zero when unset */
    uintptr_t stack_limit;
    const zorn_fnptr_t *imports;
    void *host;
} zorn_ctx_t;

_Static_assert(sizeof(zorn_ctx_t) == 40 && _Alignof(zorn_ctx_t) == 8 &&
               offsetof(zorn_ctx_t, reserved) == 12 && offsetof(zorn_ctx_t, stack_limit) == 16,
               "zorn ABI 1 context layout");
_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && sizeof(zorn_fnptr_t) == 8,
               "zorn ABI 1 requires native polls and 64-bit function pointers");

struct zorn_host_api {
    uint32_t abi_version, api_size;
    void (*trap)(zorn_ctx_t *, uint32_t code, uint32_t site);
    void (*safepoint)(zorn_ctx_t *, uint32_t site);
    void (*arena_init)(zorn_ctx_t *, zorn_arena_t *, uint32_t elem_size, uint32_t elem_align);
    void (*arena_destroy)(zorn_ctx_t *, zorn_arena_t *);
    zorn_handle_t (*arena_alloc)(zorn_ctx_t *, zorn_arena_t *, const void *elem,
                               uint32_t elem_size, uint32_t site);
    bool (*arena_free)(zorn_ctx_t *, zorn_arena_t *, zorn_handle_t);
    void (*arena_clone_shape)(zorn_ctx_t *, const zorn_arena_t *src, zorn_arena_t *dst,
                              uint32_t elem_size, uint32_t elem_align, uint32_t site);
    /* A62 additive tail: present iff api_size covers it. */
    void (*bytes_grow)(zorn_ctx_t *, zorn_bytes_t *, uint32_t site); /* cap > len, or TRAP_OOM */
    void (*bytes_destroy)(zorn_ctx_t *, zorn_bytes_t *);
    void (*bytes_clone)(zorn_ctx_t *, const zorn_bytes_t *src, zorn_bytes_t *dst, uint32_t site);
    /* Additive Seq services. */
    void *(*seq_append)(zorn_ctx_t *, zorn_seq_t *, size_t elem_size, uint32_t site);
    void (*seq_remove)(zorn_ctx_t *, zorn_seq_t *, size_t index, size_t elem_size, void *out, uint32_t site);
};

typedef struct zorn_field_desc {
    const char *name;
    uint32_t type, offset;
} zorn_field_desc_t;

typedef struct zorn_type_desc {
    uint32_t kind, size, align, is_copy;
    const char *name, *type_hash;
    uint32_t elem, count, payload_offset;
    const zorn_field_desc_t *fields;
    const char *const *variants;
} zorn_type_desc_t;

typedef struct zorn_trap_site {
    const char *fn;
    uint32_t line, col;
    const char *what;
} zorn_trap_site_t;

typedef struct zorn_import { const char *name, *sig, *cap; } zorn_import_t;

typedef struct zorn_cell_descriptor {
    uint32_t abi_version, descriptor_size;
    const char *cell_name;
    const char *ir_hash;
    const char *base_ir_hash;
    const char *state_type_hash;
    const char *manifest_json, *ir_json, *source_zorn;
    const zorn_type_desc_t *types;
    uint32_t type_count, state_type;
    const zorn_trap_site_t *trap_sites;
    uint32_t trap_site_count;
    const zorn_import_t *imports;
    uint32_t import_count;
    const char *const *caps;
    uint32_t cap_count;
    const char *const *invariants;
    uint32_t invariant_count;
    void (*init)(zorn_ctx_t *, void *state_out);
    void (*step)(zorn_ctx_t *, void *state, double dt);
    void (*destroy)(zorn_ctx_t *, void *state);
    int32_t (*check_invariants)(zorn_ctx_t *, const void *state);
    const char *migrate_from_hash;
    void (*migrate)(zorn_ctx_t *, const void *old_state, void *new_state);
} zorn_cell_descriptor_t;

typedef struct zorn_unit_descriptor {
    uint32_t abi_version, descriptor_size;
    uint32_t kind;
    const char *cell_name, *base_ir_hash, *state_type_hash, *source;
    const zorn_type_desc_t *types;
    uint32_t type_count, result_type; /* UINT32_MAX: no result */
    const zorn_trap_site_t *trap_sites;
    uint32_t trap_site_count;
    const zorn_import_t *imports;
    uint32_t import_count;
    void (*run_eval)(zorn_ctx_t *, const void *state, void *result_out);
    void (*run_exec)(zorn_ctx_t *, void *state, void *result_out);
} zorn_unit_descriptor_t;

typedef union zorn_unit_arg { uint64_t u64; int64_t i64; } zorn_unit_arg_t;
enum { ZORN_UNIT_ARG_U64 = 1, ZORN_UNIT_ARG_I64 = 2 };
typedef struct zorn_param_unit_descriptor {
    zorn_unit_descriptor_t base;
    uint32_t param_count;
    const uint8_t *param_types;
    void (*run_eval_params)(zorn_ctx_t *, const void *state, const zorn_unit_arg_t *args, void *result_out);
} zorn_param_unit_descriptor_t;

__attribute__((visibility("default"))) const zorn_cell_descriptor_t *zorn_cell_describe(void);
__attribute__((visibility("default"))) const zorn_unit_descriptor_t *zorn_unit_describe(void);

/* A standalone header translation unit has no callers. */
#define ZORN_PRIVATE_INLINE static inline __attribute__((__unused__))
/* The trap call is kept out of line and cold, and the tests that reach a trap or a safepoint
 * call are marked unlikely, so that gcc and clang lay out the checked hot path as straight-line
 * code. */
#define ZORN_PRIVATE_COLD static __attribute__((__unused__, __cold__, __noinline__))
#if defined(__has_builtin)
# if __has_builtin(__builtin_expect)
#  define ZORN_PRIVATE_UNLIKELY(x) __builtin_expect(!!(x), 0)
# endif
#elif defined(__GNUC__)
# define ZORN_PRIVATE_UNLIKELY(x) __builtin_expect(!!(x), 0)
#endif
#ifndef ZORN_PRIVATE_UNLIKELY
# define ZORN_PRIVATE_UNLIKELY(x) (x)
#endif

ZORN_PRIVATE_INLINE const char *zorn_trap_name(uint32_t code)
{
    switch (code) {
    case ZORN_TRAP_INT_OVERFLOW: return "TRAP_INT_OVERFLOW";
    case ZORN_TRAP_DIV_ZERO: return "TRAP_DIV_ZERO";
    case ZORN_TRAP_SHIFT_RANGE: return "TRAP_SHIFT_RANGE";
    case ZORN_TRAP_CAST_RANGE: return "TRAP_CAST_RANGE";
    case ZORN_TRAP_INDEX_OOB: return "TRAP_INDEX_OOB";
    case ZORN_TRAP_STALE_HANDLE: return "TRAP_STALE_HANDLE";
    case ZORN_TRAP_UNWRAP_NONE: return "TRAP_UNWRAP_NONE";
    case ZORN_TRAP_ASSERT: return "TRAP_ASSERT";
    case ZORN_TRAP_OOM: return "TRAP_OOM";
    case ZORN_TRAP_STACK_OVERFLOW: return "TRAP_STACK_OVERFLOW";
    case ZORN_TRAP_DEADLINE: return "TRAP_DEADLINE";
    case ZORN_TRAP_INTERRUPT: return "TRAP_INTERRUPT";
    case ZORN_TRAP_INVALID_STATE: return "TRAP_INVALID_STATE";
    default: return code > ZORN_TRAP_SIGNAL_BASE ? "TRAP_SIGNAL" : "TRAP_UNKNOWN";
    }
}

ZORN_PRIVATE_COLD void zorn_trap_slow(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    ctx->api->trap(ctx, code, site);
}

ZORN_PRIVATE_INLINE _Noreturn void zorn_trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    zorn_trap_slow(ctx, code, site);
    for (;;) {}
}

ZORN_PRIVATE_INLINE void zorn_safepoint(zorn_ctx_t *ctx, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(atomic_load_explicit(&ctx->poll, memory_order_relaxed) != 0))
        ctx->api->safepoint(ctx, site);
}

ZORN_PRIVATE_INLINE void zorn_stack_check_frame(zorn_ctx_t *ctx, uintptr_t frame, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(frame < ctx->stack_limit))
        zorn_trap(ctx, ZORN_TRAP_STACK_OVERFLOW, site);
}

/* Only a sample in the checked activation covers its actual prologue. */
#define zorn_stack_check(ctx, site) \
    zorn_stack_check_frame((ctx), (uintptr_t)__builtin_frame_address(0), (site))

ZORN_PRIVATE_INLINE size_t zorn_index(zorn_ctx_t *ctx, size_t i, size_t n, uint32_t site)
{
    if (i >= n)
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    return i;
}

ZORN_PRIVATE_INLINE bool zorn_arena_live(const zorn_arena_t *a, zorn_handle_t h)
{
    return h.index < a->high && (h.gen & UINT32_C(1)) != 0 && a->gens[h.index] == h.gen;
}

/* The caller must establish that index denotes an allocated slot. */
ZORN_PRIVATE_INLINE void *zorn_arena_slot(const zorn_arena_t *a, uint32_t index)
{
    return (unsigned char *)a->slots + (size_t)index * a->stride;
}

ZORN_PRIVATE_INLINE void *zorn_arena_at(zorn_ctx_t *ctx, const zorn_arena_t *a, zorn_handle_t h, uint32_t site)
{
    if (!zorn_arena_live(a, h))
        zorn_trap(ctx, ZORN_TRAP_STALE_HANDLE, site);
    return zorn_arena_slot(a, h.index);
}

/* A62 byte buffers: the hot paths are inline, growth goes through the host. */
ZORN_PRIVATE_INLINE void zorn_bytes_push(zorn_ctx_t *ctx, zorn_bytes_t *b, uint8_t v, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(b->len == b->cap))
        ctx->api->bytes_grow(ctx, b, site);
    b->data[b->len] = v;
    b->len += 1u;
}

/* Preserve the per-growth quota and trap boundary while filling one polled loop chunk. */
ZORN_PRIVATE_INLINE void zorn_bytes_fill_chunk(zorn_ctx_t *ctx, zorn_bytes_t *b, uint8_t v,
                                           size_t begin, size_t end, uint32_t site)
{
    while (begin < end) {
        if (ZORN_PRIVATE_UNLIKELY(b->len == b->cap))
            ctx->api->bytes_grow(ctx, b, site);
        size_t n = b->cap - b->len;
        if (n > end - begin) n = end - begin;
        for (size_t i = 0; i < n; ++i) b->data[b->len + i] = v;
        b->len += (uint32_t)n;
        begin += n;
    }
}

ZORN_PRIVATE_INLINE uint8_t zorn_bytes_get(zorn_ctx_t *ctx, const zorn_bytes_t *b, size_t i, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= b->len))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    return b->data[i];
}

ZORN_PRIVATE_INLINE void zorn_bytes_set(zorn_ctx_t *ctx, zorn_bytes_t *b, size_t i, uint8_t v, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= b->len))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    b->data[i] = v;
}

ZORN_PRIVATE_INLINE size_t zorn_bytes_len(const zorn_bytes_t *b) { return b->len; }

/* Clearing keeps the capacity. */
ZORN_PRIVATE_INLINE void zorn_bytes_clear(zorn_bytes_t *b) { b->len = 0u; }

/* The caller initializes the returned slot immediately, without a trap or poll in between. */
ZORN_PRIVATE_INLINE void *zorn_seq_append(zorn_ctx_t *ctx, zorn_seq_t *s, size_t size, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(s->len == s->cap)) {
        if (ctx->api->api_size < offsetof(zorn_host_api_t, seq_append) + sizeof(ctx->api->seq_append))
            zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, site);
        return ctx->api->seq_append(ctx, s, size, site);
    }
    return s->data + s->len++ * size;
}

ZORN_PRIVATE_INLINE void *zorn_seq_at(zorn_ctx_t *ctx, const zorn_seq_t *s, size_t i, size_t size, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= s->len))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    return s->data + i * size;
}

/* out is distinct from the sequence storage. */
ZORN_PRIVATE_INLINE void zorn_seq_remove(zorn_ctx_t *ctx, zorn_seq_t *s, size_t i, size_t size,
                                     void *out, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(ctx->api->api_size <
                            offsetof(zorn_host_api_t, seq_remove) + sizeof(ctx->api->seq_remove)))
        zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, site);
    ctx->api->seq_remove(ctx, s, i, size, out, site);
}

/* arg(i) (DESIGN.md §10.6.5): a new buffer with the bytes of program argument i. count, len and
 * byte are the program's zorn_arg_count, zorn_arg_len and zorn_arg_byte imports. An index at or past
 * the argument count traps; a failed growth traps with TRAP_OOM like bytes_push. */
ZORN_PRIVATE_INLINE void zorn_arg_get(zorn_ctx_t *ctx, zorn_fnptr_t count, zorn_fnptr_t len, zorn_fnptr_t byte, size_t i,
                                  zorn_bytes_t *dst, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= ((size_t (*)(zorn_ctx_t *))count)(ctx)))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    const size_t n = ((size_t (*)(zorn_ctx_t *, size_t))len)(ctx, i);
    *dst = (zorn_bytes_t){0};
    for (size_t j = 0; j < n; ++j) {
        if (j % 4096u == 0) zorn_safepoint(ctx, site);
        zorn_bytes_push(ctx, dst, ((uint8_t (*)(zorn_ctx_t *, size_t, size_t))byte)(ctx, i, j), site);
    }
}

/* A79 UTF-8 text. Offsets are byte offsets, and a boundary is the end of the string
 * or the start of a code point. Writers publish the new length only on success. */

enum { ZORN_PRIVATE_STRING_CHUNK = 4096 };

ZORN_PRIVATE_INLINE size_t zorn_private_string_chunk(size_t n)
{
    return n < ZORN_PRIVATE_STRING_CHUNK ? n : ZORN_PRIVATE_STRING_CHUNK;
}

/* Bound the combined work of the search's nested loops between safepoints. */
ZORN_PRIVATE_INLINE void zorn_private_string_tick(zorn_ctx_t *ctx, uint32_t site, size_t *left)
{
    if (ZORN_PRIVATE_UNLIKELY(--*left == 0)) {
        zorn_safepoint(ctx, site);
        *left = ZORN_PRIVATE_STRING_CHUNK;
    }
}

/* Preserve the ordering result so Clang cannot replace memcmp with disallowed bcmp. */
static __attribute__((__unused__, __noinline__)) int
zorn_private_string_memcmp(zorn_ctx_t *ctx, const uint8_t *a, const uint8_t *b, size_t n, uint32_t site)
{
    while (n) {
        size_t chunk = zorn_private_string_chunk(n);
        zorn_safepoint(ctx, site);
        int cmp = __builtin_memcmp(a, b, chunk);
        if (cmp) return cmp;
        a += chunk;
        b += chunk;
        n -= chunk;
    }
    return 0;
}

/* Decode the width of one scalar in p[0, n), n >= 1. On invalid input, return the
 * length of the maximal ill-formed subpart (Unicode §3.9), at least 1. */
ZORN_PRIVATE_INLINE size_t zorn_utf8_step(const uint8_t *p, size_t n, bool *ok)
{
    uint8_t c = p[0], lo = 0x80u, hi = 0xBFu;
    size_t w;
    *ok = false;
    if (c < 0x80u) {
        *ok = true;
        return 1;
    }
    if (c >= 0xC2u && c <= 0xDFu) {
        w = 2;
    } else if (c >= 0xE0u && c <= 0xEFu) {
        w = 3;
        if (c == 0xE0u) lo = 0xA0u;
        if (c == 0xEDu) hi = 0x9Fu;
    } else if (c >= 0xF0u && c <= 0xF4u) {
        w = 4;
        if (c == 0xF0u) lo = 0x90u;
        if (c == 0xF4u) hi = 0x8Fu;
    } else {
        return 1;
    }
    for (size_t k = 1; k < w; k++) {
        if (k >= n || p[k] < lo || p[k] > hi) return k;
        lo = 0x80u;
        hi = 0xBFu;
    }
    *ok = true;
    return w;
}

/* The length of the longest well-formed prefix of p[0, n). The host may omit polls. */
ZORN_PRIVATE_INLINE size_t zorn_utf8_valid_prefix(zorn_ctx_t *ctx, const uint8_t *p, size_t n, uint32_t site)
{
    size_t i = 0;
    while (i < n) {
        /* A scalar starting before the cut may read up to three bytes past it. */
        size_t end = i + zorn_private_string_chunk(n - i);
        if (end < n) end -= 3;
        if (ctx) zorn_safepoint(ctx, site);
        while (i < end) {
            if (p[i] < 0x80u) {
                uint64_t word;
                if (end - i >= sizeof word) {
                    __builtin_memcpy(&word, p + i, sizeof word);
                    if (!(word & UINT64_C(0x8080808080808080))) {
                        i += sizeof word;
                        continue;
                    }
                }
                ++i;
                continue;
            }
            bool ok;
            size_t w = zorn_utf8_step(p + i, n - i, &ok);
            if (!ok) return i;
            i += w;
        }
    }
    return n;
}

ZORN_PRIVATE_INLINE bool zorn_utf8_is_cont(uint8_t c) { return (c & 0xC0u) == 0x80u; }

ZORN_PRIVATE_INLINE size_t zorn_utf8_lead_width(uint8_t c)
{
    return c < 0x80u ? 1u : c < 0xE0u ? 2u : c < 0xF0u ? 3u : 4u;
}

ZORN_PRIVATE_INLINE bool zorn_string_boundary(const zorn_bytes_t *s, size_t i)
{
    return i == s->len || (i < s->len && !zorn_utf8_is_cont(s->data[i]));
}

ZORN_PRIVATE_INLINE zorn_str_t zorn_string_view(const zorn_bytes_t *s)
{
    return (zorn_str_t){s->data ? (const char *)s->data : "", s->len};
}

/* Grow via the Bytes capacity schedule. Apply each successful growth to the
 * header immediately: a subsequent OOM may keep that space, never new bytes. */
ZORN_PRIVATE_INLINE void zorn_string_reserve(zorn_ctx_t *ctx, zorn_bytes_t *s, size_t extra, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(extra > (size_t)(ZORN_BYTES_MAX - s->len)))
        zorn_trap(ctx, ZORN_TRAP_OOM, site);
    while (ZORN_PRIVATE_UNLIKELY((size_t)(s->cap - s->len) < extra)) {
        zorn_bytes_t full = *s;
        full.len = full.cap; /* bytes_grow acts on full buffers. */
        zorn_safepoint(ctx, site);
        ctx->api->bytes_grow(ctx, &full, site);
        s->data = full.data;
        s->cap = full.cap;
    }
}

/* Append n bytes that are known to keep the string well-formed. */
ZORN_PRIVATE_INLINE void zorn_string_push_raw(zorn_ctx_t *ctx, zorn_bytes_t *s, const void *p, size_t n,
                                         uint32_t site)
{
    if (!n) return;
    zorn_string_reserve(ctx, s, n, site);
    uint8_t *dst = s->data + s->len;
    const uint8_t *src = p;
    for (size_t i = 0; i < n;) {
        size_t chunk = zorn_private_string_chunk(n - i);
        zorn_safepoint(ctx, site);
        __builtin_memcpy(dst + i, src + i, chunk);
        i += chunk;
    }
    s->len += (uint32_t)n;
}

/* A literal is well-formed UTF-8 by construction. */
ZORN_PRIVATE_INLINE void zorn_string_push_str(zorn_ctx_t *ctx, zorn_bytes_t *s, zorn_str_t lit, uint32_t site)
{
    zorn_string_push_raw(ctx, s, lit.ptr, lit.len, site);
}

ZORN_PRIVATE_INLINE void zorn_string_append(zorn_ctx_t *ctx, zorn_bytes_t *s, const zorn_bytes_t *t, uint32_t site)
{
    zorn_string_push_raw(ctx, s, t->data, t->len, site);
}

ZORN_PRIVATE_INLINE void zorn_string_push_char(zorn_ctx_t *ctx, zorn_bytes_t *s, uint32_t c, uint32_t site)
{
    uint8_t buf[4];
    size_t n;
    if (ZORN_PRIVATE_UNLIKELY((c >= 0xD800u && c <= 0xDFFFu) || c > 0x10FFFFu))
        zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site);
    if (c < 0x80u) {
        buf[0] = (uint8_t)c;
        n = 1;
    } else if (c < 0x800u) {
        buf[0] = (uint8_t)(0xC0u | (c >> 6));
        buf[1] = (uint8_t)(0x80u | (c & 0x3Fu));
        n = 2;
    } else if (c < 0x10000u) {
        buf[0] = (uint8_t)(0xE0u | (c >> 12));
        buf[1] = (uint8_t)(0x80u | ((c >> 6) & 0x3Fu));
        buf[2] = (uint8_t)(0x80u | (c & 0x3Fu));
        n = 3;
    } else {
        buf[0] = (uint8_t)(0xF0u | (c >> 18));
        buf[1] = (uint8_t)(0x80u | ((c >> 12) & 0x3Fu));
        buf[2] = (uint8_t)(0x80u | ((c >> 6) & 0x3Fu));
        buf[3] = (uint8_t)(0x80u | (c & 0x3Fu));
        n = 4;
    }
    zorn_string_push_raw(ctx, s, buf, n, site);
}

ZORN_PRIVATE_INLINE size_t zorn_string_len(const zorn_bytes_t *s) { return zorn_bytes_len(s); }

/* Host-side reflection operates on the whole buffer without cell safepoints. */
ZORN_PRIVATE_INLINE size_t zorn_private_string_count(const uint8_t *p, size_t n)
{
    size_t count = 0;
    for (size_t i = 0; i < n; i++) count += !zorn_utf8_is_cont(p[i]);
    return count;
}

ZORN_PRIVATE_INLINE size_t zorn_string_char_count(zorn_ctx_t *ctx, const zorn_bytes_t *s, uint32_t site)
{
    size_t count = 0;
    for (size_t i = 0; i < s->len;) {
        size_t chunk = zorn_private_string_chunk(s->len - i);
        zorn_safepoint(ctx, site);
        count += zorn_private_string_count(s->data + i, chunk);
        i += chunk;
    }
    return count;
}

ZORN_PRIVATE_INLINE uint8_t zorn_string_byte(zorn_ctx_t *ctx, const zorn_bytes_t *s, size_t i, uint32_t site)
{
    return zorn_bytes_get(ctx, s, i, site);
}

/* TRAP_INDEX_OOB unless i starts a code point; its lead byte decides the width. */
ZORN_PRIVATE_INLINE uint32_t zorn_string_char_at(zorn_ctx_t *ctx, const zorn_bytes_t *s, size_t i, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= s->len || zorn_utf8_is_cont(s->data[i])))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    const uint8_t *p = s->data + i;
    uint32_t c = p[0];
    switch (zorn_utf8_lead_width(p[0])) {
    case 1: return c;
    case 2: return ((c & 0x1Fu) << 6) | ((uint32_t)p[1] & 0x3Fu);
    case 3: return ((c & 0x0Fu) << 12) | (((uint32_t)p[1] & 0x3Fu) << 6) | ((uint32_t)p[2] & 0x3Fu);
    default:
        return ((c & 0x07u) << 18) | (((uint32_t)p[1] & 0x3Fu) << 12) |
               (((uint32_t)p[2] & 0x3Fu) << 6) | ((uint32_t)p[3] & 0x3Fu);
    }
}

ZORN_PRIVATE_INLINE size_t zorn_string_next(zorn_ctx_t *ctx, const zorn_bytes_t *s, size_t i, uint32_t site)
{
    if (ZORN_PRIVATE_UNLIKELY(i >= s->len || zorn_utf8_is_cont(s->data[i])))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    return i + zorn_utf8_lead_width(s->data[i]);
}

/* A copy of bytes [start, end) into out, which owns nothing on entry. */
ZORN_PRIVATE_INLINE void zorn_string_slice(zorn_ctx_t *ctx, const zorn_bytes_t *s, size_t start, size_t end,
                                       zorn_bytes_t *out, uint32_t site)
{
    *out = (zorn_bytes_t){0};
    if (ZORN_PRIVATE_UNLIKELY(start > end || !zorn_string_boundary(s, start) ||
                            !zorn_string_boundary(s, end)))
        zorn_trap(ctx, ZORN_TRAP_INDEX_OOB, site);
    if (start != end) zorn_string_push_raw(ctx, out, s->data + start, end - start, site);
}

/* Crochemore-Perrin two-way search: the maximal suffix of x[0, m) under the byte order
 * (reverse: the opposite order). Returns the index before the suffix (SIZE_MAX for the whole
 * string) and its period in *period. Unsigned wraparound of SIZE_MAX + k is intended. */
ZORN_PRIVATE_INLINE size_t zorn_private_max_suffix(zorn_ctx_t *ctx, const uint8_t *x, size_t m,
                                             bool reverse, size_t *period, size_t *left, uint32_t site)
{
    size_t ip = SIZE_MAX, jp = 0, k = 1, p = 1;
    while (jp + k < m) {
        zorn_private_string_tick(ctx, site, left);
        uint8_t a = x[ip + k], b = x[jp + k];
        if (a == b) {
            if (k == p) {
                jp += p;
                k = 1;
            } else {
                ++k;
            }
        } else if (reverse ? a < b : a > b) {
            jp += k;
            k = 1;
            p = jp - ip;
        } else {
            ip = jp++;
            k = p = 1;
        }
    }
    *period = p;
    return ip;
}

/* First occurrence of x[0, m) in h[0, n), 1 <= m <= n, in linear time and constant space. */
ZORN_PRIVATE_INLINE bool zorn_private_two_way(zorn_ctx_t *ctx, const uint8_t *h, size_t n,
                                         const uint8_t *x, size_t m, size_t *at, uint32_t site)
{
    size_t p, q, left = 1;
    size_t ms = zorn_private_max_suffix(ctx, x, m, false, &p, &left, site);
    size_t ms2 = zorn_private_max_suffix(ctx, x, m, true, &q, &left, site);
    if (ms2 + 1u > ms + 1u) {
        ms = ms2;
        p = q;
    }
    /* Critical factorization x = x[0, ms + 1) x[ms + 1, m). */
    size_t mem0;
    if (ms == SIZE_MAX || zorn_private_string_memcmp(ctx, x, x + p, ms + 1u, site) == 0) {
        mem0 = m - p;
    } else {
        mem0 = 0;
        p = (ms > m - ms - 1u ? ms : m - ms - 1u) + 1u;
    }
    size_t pos = 0, mem = 0;
    while (n - pos >= m) {
        zorn_private_string_tick(ctx, site, &left);
        const uint8_t *y = h + pos;
        size_t k = ms + 1u > mem ? ms + 1u : mem;
        while (k < m && x[k] == y[k]) {
            zorn_private_string_tick(ctx, site, &left);
            ++k;
        }
        if (k < m) {
            pos += k - ms;
            mem = 0;
            continue;
        }
        k = ms + 1u;
        while (k > mem && x[k - 1u] == y[k - 1u]) {
            zorn_private_string_tick(ctx, site, &left);
            --k;
        }
        if (k <= mem) {
            *at = pos;
            return true;
        }
        pos += p;
        mem = mem0;
    }
    return false;
}

/* A nonempty well-formed p starts at a boundary in every byte match. An empty
 * p finds the first boundary at or after from, including the end of t. */
ZORN_PRIVATE_INLINE bool zorn_string_find(zorn_ctx_t *ctx, const zorn_bytes_t *t, const zorn_bytes_t *p,
                                    size_t from, size_t *at, uint32_t site)
{
    size_t n = t->len, m = p->len;
    if (from > n) return false;
    if (!m) {
        while (from < n && zorn_utf8_is_cont(t->data[from])) ++from;
        *at = from;
        return true;
    }
    if (m > n - from) return false;
    size_t i;
    if (!zorn_private_two_way(ctx, t->data + from, n - from, p->data, m, &i, site)) return false;
    *at = from + i;
    return true;
}

ZORN_PRIVATE_INLINE bool zorn_string_eq(zorn_ctx_t *ctx, const zorn_bytes_t *a, const zorn_bytes_t *b, uint32_t site)
{
    size_t n = a->len;
    if (n != b->len) return false;
    if (n >= sizeof(uint64_t) && n <= 2 * sizeof(uint64_t)) {
        zorn_safepoint(ctx, site);
        uint64_t x, y;
        __builtin_memcpy(&x, a->data, sizeof x);
        __builtin_memcpy(&y, b->data, sizeof y);
        if (x != y) return false;
        if (n == sizeof x) return true;
        __builtin_memcpy(&x, a->data + n - sizeof x, sizeof x);
        __builtin_memcpy(&y, b->data + n - sizeof y, sizeof y);
        return x == y;
    }
    return zorn_private_string_memcmp(ctx, a->data, b->data, n, site) == 0;
}

ZORN_PRIVATE_INLINE int32_t zorn_string_cmp(zorn_ctx_t *ctx, const zorn_bytes_t *a, const zorn_bytes_t *b,
                                       uint32_t site)
{
    size_t n = a->len < b->len ? a->len : b->len;
    int r = zorn_private_string_memcmp(ctx, a->data, b->data, n, site);
    if (r) return r < 0 ? -1 : 1;
    return a->len < b->len ? -1 : a->len > b->len ? 1 : 0;
}

ZORN_PRIVATE_INLINE void zorn_string_clear(zorn_bytes_t *s) { zorn_bytes_clear(s); }

ZORN_PRIVATE_INLINE bool zorn_string_push_utf8(zorn_ctx_t *ctx, zorn_bytes_t *s, const zorn_bytes_t *b, uint32_t site)
{
    size_t n = b->len;
    if (zorn_utf8_valid_prefix(ctx, b->data, n, site) != n) return false;
    zorn_string_push_raw(ctx, s, b->data, n, site);
    return true;
}

/* Size the result before writing it so OOM leaves the string's bytes unchanged. */
ZORN_PRIVATE_INLINE size_t zorn_string_push_utf8_lossy(zorn_ctx_t *ctx, zorn_bytes_t *s, const zorn_bytes_t *b,
                                                   uint32_t site)
{
    size_t n = b->len, out = 0, bad = 0, left = 0;
    for (size_t i = 0; i < n;) {
        if (ZORN_PRIVATE_UNLIKELY(left < 4)) {
            zorn_safepoint(ctx, site);
            left = ZORN_PRIVATE_STRING_CHUNK;
        }
        bool ok;
        size_t w = zorn_utf8_step(b->data + i, n - i, &ok);
        out += ok ? w : 3u;
        bad += !ok;
        left -= w;
        i += w;
    }
    if (!bad) {
        zorn_string_push_raw(ctx, s, b->data, n, site);
        return 0;
    }
    zorn_string_reserve(ctx, s, out, site);
    uint8_t *d = s->data + s->len;
    left = 0;
    for (size_t i = 0; i < n;) {
        if (ZORN_PRIVATE_UNLIKELY(left < 4)) {
            zorn_safepoint(ctx, site);
            left = ZORN_PRIVATE_STRING_CHUNK;
        }
        bool ok;
        size_t w = zorn_utf8_step(b->data + i, n - i, &ok);
        if (ok) {
            __builtin_memcpy(d, b->data + i, w);
            d += w;
            left -= w;
        } else {
            d[0] = 0xEFu;
            d[1] = 0xBFu;
            d[2] = 0xBDu;
            d += 3;
            left -= 3;
        }
        i += w;
    }
    s->len += (uint32_t)out;
    return bad;
}

ZORN_PRIVATE_INLINE void zorn_string_to_bytes(zorn_ctx_t *ctx, const zorn_bytes_t *s, zorn_bytes_t *out, uint32_t site)
{
    *out = (zorn_bytes_t){0};
    zorn_string_push_raw(ctx, out, s->data, s->len, site);
}


/* Integer arithmetic. Define ZORN_FORCE_PORTABLE_OVERFLOW to test the fallback. */
#if !defined(ZORN_FORCE_PORTABLE_OVERFLOW)
# if defined(__has_builtin)
#  if __has_builtin(__builtin_add_overflow) && __has_builtin(__builtin_sub_overflow) && \
      __has_builtin(__builtin_mul_overflow) && __has_builtin(__builtin_constant_p)
#   define ZORN_PRIVATE_OVERFLOW_BUILTINS 1
#  endif
# elif defined(__GNUC__) && __GNUC__ >= 5
#  define ZORN_PRIVATE_OVERFLOW_BUILTINS 1
# endif
#endif

#ifdef ZORN_PRIVATE_OVERFLOW_BUILTINS
# define ZORN_PRIVATE_CHECK_BIN(OP, T, OPERATOR, OVERFLOW) \
    T out; \
    if (ZORN_PRIVATE_UNLIKELY(__builtin_##OP##_overflow(a, b, &out))) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
    return out;
# define ZORN_PRIVATE_CONSTANT(x) __builtin_constant_p(x)
#else
# define ZORN_PRIVATE_CHECK_BIN(OP, T, OPERATOR, OVERFLOW) \
    if (OVERFLOW) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
    return (T)(a OPERATOR b);
# define ZORN_PRIVATE_CONSTANT(x) 0
#endif

#define ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, OP, OPERATOR, OVERFLOW) \
    ZORN_PRIVATE_INLINE T zorn_##OP##_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        ZORN_PRIVATE_CHECK_BIN(OP, T, OPERATOR, OVERFLOW) \
    }

/* Multiplication. When one operand is a compile-time constant c, BY_CONSTANT (the overflow test
 * for b == c) folds to comparisons of the other operand with constant bounds. They run beside a
 * plain product instead of a widening multiply on the dependency chain. zorn_mul_by_constant_*
 * is correct for any b; only its speed depends on b being constant. */
#define ZORN_PRIVATE_DEF_CHECK_MUL(TAG, T, BY_CONSTANT, OVERFLOW) \
    ZORN_PRIVATE_INLINE T zorn_mul_by_constant_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (ZORN_PRIVATE_UNLIKELY(BY_CONSTANT)) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
        return (T)(a * b); \
    } \
    ZORN_PRIVATE_INLINE T zorn_mul_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (ZORN_PRIVATE_CONSTANT(b)) return zorn_mul_by_constant_##TAG(ctx, a, b, site); \
        if (ZORN_PRIVATE_CONSTANT(a)) return zorn_mul_by_constant_##TAG(ctx, b, a, site); \
        ZORN_PRIVATE_CHECK_BIN(mul, T, *, OVERFLOW) \
    }

#define ZORN_PRIVATE_SIGNED_ARITH(TAG, T, MIN, MAX) \
    ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, add, +, \
        (b > 0 && a > (MAX) - b) || (b < 0 && a < (MIN) - b)) \
    ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, sub, -, \
        (b > 0 && a < (MIN) + b) || (b < 0 && a > (MAX) + b)) \
    ZORN_PRIVATE_DEF_CHECK_MUL(TAG, T, \
        b > 0 ? a > (MAX) / b || a < (MIN) / b \
              : b < -1 ? a < (MAX) / b || a > (MIN) / b : b == -1 && a == (MIN), \
        a > 0 ? (b > 0 ? a > (MAX) / b : b < (MIN) / a) \
              : a < 0 && (b > 0 ? a < (MIN) / b : b < 0 && a < (MAX) / b)) \
    ZORN_PRIVATE_INLINE T zorn_div_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (b == 0) zorn_trap(ctx, ZORN_TRAP_DIV_ZERO, site); \
        if (a == (MIN) && b == -1) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
        return (T)(a / b); \
    } \
    ZORN_PRIVATE_INLINE T zorn_rem_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (b == 0) zorn_trap(ctx, ZORN_TRAP_DIV_ZERO, site); \
        if (b == -1) return 0; \
        return (T)(a % b); \
    } \
    ZORN_PRIVATE_INLINE T zorn_neg_##TAG(zorn_ctx_t *ctx, T a, uint32_t site) { \
        if (a == (MIN)) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
        return (T)-a; \
    }

/* Use the bound test for unsigned addition even with builtins: Clang can narrow
 * the result independently of the overflow test when only its low bits are used. */
#define ZORN_PRIVATE_UNSIGNED_ARITH(TAG, T, MAX) \
    ZORN_PRIVATE_INLINE T zorn_add_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (ZORN_PRIVATE_UNLIKELY((uint64_t)a > (uint64_t)(MAX) - b)) zorn_trap(ctx, ZORN_TRAP_INT_OVERFLOW, site); \
        return (T)(a + b); \
    } \
    ZORN_PRIVATE_DEF_CHECK_BIN(TAG, T, sub, -, a < b) \
    ZORN_PRIVATE_DEF_CHECK_MUL(TAG, T, b != 0 && (uint64_t)a > (uint64_t)(MAX) / b, \
        b != 0 && (uint64_t)a > (uint64_t)(MAX) / b) \
    ZORN_PRIVATE_INLINE T zorn_div_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (b == 0) zorn_trap(ctx, ZORN_TRAP_DIV_ZERO, site); \
        return (T)(a / b); \
    } \
    ZORN_PRIVATE_INLINE T zorn_rem_##TAG(zorn_ctx_t *ctx, T a, T b, uint32_t site) { \
        if (b == 0) zorn_trap(ctx, ZORN_TRAP_DIV_ZERO, site); \
        return (T)(a % b); \
    }

ZORN_PRIVATE_SIGNED_ARITH(i8, int8_t, INT8_MIN, INT8_MAX)
ZORN_PRIVATE_SIGNED_ARITH(i16, int16_t, INT16_MIN, INT16_MAX)
ZORN_PRIVATE_SIGNED_ARITH(i32, int32_t, INT32_MIN, INT32_MAX)
ZORN_PRIVATE_SIGNED_ARITH(i64, int64_t, INT64_MIN, INT64_MAX)
ZORN_PRIVATE_UNSIGNED_ARITH(u8, uint8_t, UINT8_MAX)
ZORN_PRIVATE_UNSIGNED_ARITH(u16, uint16_t, UINT16_MAX)
ZORN_PRIVATE_UNSIGNED_ARITH(u32, uint32_t, UINT32_MAX)
ZORN_PRIVATE_UNSIGNED_ARITH(u64, uint64_t, UINT64_MAX)
ZORN_PRIVATE_UNSIGNED_ARITH(usize, size_t, SIZE_MAX)

#undef ZORN_PRIVATE_UNSIGNED_ARITH
#undef ZORN_PRIVATE_SIGNED_ARITH
#undef ZORN_PRIVATE_DEF_CHECK_MUL
#undef ZORN_PRIVATE_DEF_CHECK_BIN
#undef ZORN_PRIVATE_CONSTANT
#undef ZORN_PRIVATE_CHECK_BIN
#undef ZORN_PRIVATE_OVERFLOW_BUILTINS

/* Reconstruct signed low bits without an out-of-range unsigned-to-signed cast. */
#define ZORN_PRIVATE_SIGNED_TRUNC(TAG, T, U, MAX, UMAX) \
    ZORN_PRIVATE_INLINE T zorn_trunc_u64_to_##TAG(uint64_t a) { \
        U bits = (U)a; \
        return bits <= (U)(MAX) ? (T)bits : (T)(-1 - (T)((UMAX) - bits)); \
    }

#define ZORN_PRIVATE_UNSIGNED_TRUNC(TAG, T) \
    ZORN_PRIVATE_INLINE T zorn_trunc_u64_to_##TAG(uint64_t a) { return (T)a; }

/* Use uint64_t so narrow operands cannot promote to signed int. */
#define ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, OP, OPERATOR) \
    ZORN_PRIVATE_INLINE T zorn_##OP##_##TAG(T a, T b) { \
        return zorn_trunc_u64_to_##TAG((uint64_t)a OPERATOR (uint64_t)b); \
    }

#define ZORN_PRIVATE_LOW_BITS(TAG, T, WIDTH) \
    ZORN_PRIVATE_INLINE T zorn_trunc_i64_to_##TAG(int64_t a) { \
        return zorn_trunc_u64_to_##TAG((uint64_t)a); \
    } \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, wrapping_add, +) \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, wrapping_sub, -) \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, wrapping_mul, *) \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, and, &) \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, or, |) \
    ZORN_PRIVATE_DEF_MOD_BIN(TAG, T, xor, ^) \
    ZORN_PRIVATE_INLINE T zorn_not_##TAG(T a) { \
        return zorn_trunc_u64_to_##TAG(~(uint64_t)a); \
    } \
    ZORN_PRIVATE_INLINE T zorn_shl_##TAG(zorn_ctx_t *ctx, T a, uint32_t amount, uint32_t site) { \
        if (amount >= (WIDTH)) zorn_trap(ctx, ZORN_TRAP_SHIFT_RANGE, site); \
        return zorn_trunc_u64_to_##TAG((uint64_t)a << amount); \
    }

#define ZORN_PRIVATE_SIGNED_BITS(TAG, T, U, MAX, UMAX, WIDTH) \
    ZORN_PRIVATE_SIGNED_TRUNC(TAG, T, U, MAX, UMAX) \
    ZORN_PRIVATE_LOW_BITS(TAG, T, WIDTH) \
    ZORN_PRIVATE_INLINE T zorn_shr_##TAG(zorn_ctx_t *ctx, T a, uint32_t amount, uint32_t site) { \
        if (amount >= (WIDTH)) zorn_trap(ctx, ZORN_TRAP_SHIFT_RANGE, site); \
        /* Flip the bits of a negative value before the logical shift and restore them after. */ \
        uint64_t fill = a < 0 ? UINT64_MAX : UINT64_C(0); \
        return zorn_trunc_u64_to_##TAG((((uint64_t)a ^ fill) >> amount) ^ fill); \
    }

#define ZORN_PRIVATE_UNSIGNED_BITS(TAG, T, WIDTH) \
    ZORN_PRIVATE_UNSIGNED_TRUNC(TAG, T) \
    ZORN_PRIVATE_LOW_BITS(TAG, T, WIDTH) \
    ZORN_PRIVATE_INLINE T zorn_shr_##TAG(zorn_ctx_t *ctx, T a, uint32_t amount, uint32_t site) { \
        if (amount >= (WIDTH)) zorn_trap(ctx, ZORN_TRAP_SHIFT_RANGE, site); \
        return (T)((uint64_t)a >> amount); \
    }

ZORN_PRIVATE_SIGNED_BITS(i8, int8_t, uint8_t, INT8_MAX, UINT8_MAX, 8)
ZORN_PRIVATE_SIGNED_BITS(i16, int16_t, uint16_t, INT16_MAX, UINT16_MAX, 16)
ZORN_PRIVATE_SIGNED_BITS(i32, int32_t, uint32_t, INT32_MAX, UINT32_MAX, 32)
ZORN_PRIVATE_SIGNED_BITS(i64, int64_t, uint64_t, INT64_MAX, UINT64_MAX, 64)
ZORN_PRIVATE_UNSIGNED_BITS(u8, uint8_t, 8)
ZORN_PRIVATE_UNSIGNED_BITS(u16, uint16_t, 16)
ZORN_PRIVATE_UNSIGNED_BITS(u32, uint32_t, 32)
ZORN_PRIVATE_UNSIGNED_BITS(u64, uint64_t, 64)
ZORN_PRIVATE_UNSIGNED_BITS(usize, size_t, 64)

#undef ZORN_PRIVATE_UNSIGNED_BITS
#undef ZORN_PRIVATE_SIGNED_BITS
#undef ZORN_PRIVATE_LOW_BITS
#undef ZORN_PRIVATE_DEF_MOD_BIN
#undef ZORN_PRIVATE_UNSIGNED_TRUNC
#undef ZORN_PRIVATE_SIGNED_TRUNC

/* Strip-mined counted loops (DESIGN.md §7.4): a range loop polls once per chunk of at most k
 * iterations. zorn_strip_end_<T>(i, h, k) is the end of the chunk that starts at i: min(h, i + k),
 * or i when the range is empty. The distance h - i of a non-empty range is exact in uint64_t, and
 * i + k is computed only when it is below h, so it fits T. */
#define ZORN_PRIVATE_STRIP_END(TAG, T, W) \
    ZORN_PRIVATE_INLINE T zorn_strip_end_##TAG(T i, T h, uint32_t k) { \
        if (!(i < h)) return i; \
        if ((uint64_t)h - (uint64_t)i <= k) return h; \
        return (T)((W)i + (W)k); \
    }

ZORN_PRIVATE_STRIP_END(i8, int8_t, int64_t)
ZORN_PRIVATE_STRIP_END(i16, int16_t, int64_t)
ZORN_PRIVATE_STRIP_END(i32, int32_t, int64_t)
ZORN_PRIVATE_STRIP_END(i64, int64_t, int64_t)
ZORN_PRIVATE_STRIP_END(u8, uint8_t, uint64_t)
ZORN_PRIVATE_STRIP_END(u16, uint16_t, uint64_t)
ZORN_PRIVATE_STRIP_END(u32, uint32_t, uint64_t)
ZORN_PRIVATE_STRIP_END(u64, uint64_t, uint64_t)
ZORN_PRIVATE_STRIP_END(usize, size_t, uint64_t)

#undef ZORN_PRIVATE_STRIP_END

/* Checked integer casts share their source-width range comparisons. */
ZORN_PRIVATE_INLINE int64_t zorn_private_cast_i64_range(zorn_ctx_t *ctx, int64_t a,
                                                int64_t min, int64_t max, uint32_t site) {
    if (a < min || a > max) zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site);
    return a;
}

ZORN_PRIVATE_INLINE uint64_t zorn_private_cast_u64_range(zorn_ctx_t *ctx, uint64_t a,
                                                 uint64_t max, uint32_t site) {
    if (a > max) zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site);
    return a;
}

#define ZORN_PRIVATE_COMMON_INT_CASTS(TAG, T, MAX) \
    ZORN_PRIVATE_INLINE T zorn_cast_u64_to_##TAG(zorn_ctx_t *ctx, uint64_t a, uint32_t site) { \
        return (T)zorn_private_cast_u64_range(ctx, a, (MAX), site); \
    } \
    ZORN_PRIVATE_INLINE T zorn_cast_bool_to_##TAG(bool a) { return (T)a; }

#define ZORN_PRIVATE_SIGNED_CASTS(TAG, T, MIN, MAX) \
    ZORN_PRIVATE_COMMON_INT_CASTS(TAG, T, MAX) \
    ZORN_PRIVATE_INLINE T zorn_cast_i64_to_##TAG(zorn_ctx_t *ctx, int64_t a, uint32_t site) { \
        return (T)zorn_private_cast_i64_range(ctx, a, (MIN), (MAX), site); \
    }

#define ZORN_PRIVATE_UNSIGNED_CASTS(TAG, T, MAX) \
    ZORN_PRIVATE_COMMON_INT_CASTS(TAG, T, MAX) \
    ZORN_PRIVATE_INLINE T zorn_cast_i64_to_##TAG(zorn_ctx_t *ctx, int64_t a, uint32_t site) { \
        if (a < 0) zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site); \
        return zorn_cast_u64_to_##TAG(ctx, (uint64_t)a, site); \
    }

ZORN_PRIVATE_SIGNED_CASTS(i8, int8_t, INT8_MIN, INT8_MAX)
ZORN_PRIVATE_SIGNED_CASTS(i16, int16_t, INT16_MIN, INT16_MAX)
ZORN_PRIVATE_SIGNED_CASTS(i32, int32_t, INT32_MIN, INT32_MAX)
ZORN_PRIVATE_SIGNED_CASTS(i64, int64_t, INT64_MIN, INT64_MAX)
ZORN_PRIVATE_UNSIGNED_CASTS(u8, uint8_t, UINT8_MAX)
ZORN_PRIVATE_UNSIGNED_CASTS(u16, uint16_t, UINT16_MAX)
ZORN_PRIVATE_UNSIGNED_CASTS(u32, uint32_t, UINT32_MAX)
ZORN_PRIVATE_UNSIGNED_CASTS(u64, uint64_t, UINT64_MAX)
ZORN_PRIVATE_UNSIGNED_CASTS(usize, size_t, SIZE_MAX)

#undef ZORN_PRIVATE_UNSIGNED_CASTS
#undef ZORN_PRIVATE_SIGNED_CASTS
#undef ZORN_PRIVATE_COMMON_INT_CASTS

/* Check representability after truncation; ordered comparisons also reject NaN. */
#define ZORN_PRIVATE_FLOAT_CASTS(TAG, T, LOWER_TEST, UPPER) \
    ZORN_PRIVATE_INLINE T zorn_cast_f64_to_##TAG(zorn_ctx_t *ctx, double a, uint32_t site) { \
        if (!((LOWER_TEST) && a < (UPPER))) zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site); \
        return (T)a; \
    } \
    ZORN_PRIVATE_INLINE T zorn_cast_f32_to_##TAG(zorn_ctx_t *ctx, float a, uint32_t site) { \
        return zorn_cast_f64_to_##TAG(ctx, (double)a, site); \
    }

ZORN_PRIVATE_FLOAT_CASTS(i8, int8_t, a > -0x1p7 - 1.0, 0x1p7)
ZORN_PRIVATE_FLOAT_CASTS(i16, int16_t, a > -0x1p15 - 1.0, 0x1p15)
ZORN_PRIVATE_FLOAT_CASTS(i32, int32_t, a > -0x1p31 - 1.0, 0x1p31)
/* No binary64 value lies strictly between INT64_MIN - 1 and INT64_MIN. */
ZORN_PRIVATE_FLOAT_CASTS(i64, int64_t, a >= -0x1p63, 0x1p63)
ZORN_PRIVATE_FLOAT_CASTS(u8, uint8_t, a > -1.0, 0x1p8)
ZORN_PRIVATE_FLOAT_CASTS(u16, uint16_t, a > -1.0, 0x1p16)
ZORN_PRIVATE_FLOAT_CASTS(u32, uint32_t, a > -1.0, 0x1p32)
ZORN_PRIVATE_FLOAT_CASTS(u64, uint64_t, a > -1.0, 0x1p64)
ZORN_PRIVATE_FLOAT_CASTS(usize, size_t, a > -1.0, 0x1p64)

#undef ZORN_PRIVATE_FLOAT_CASTS

/* The supported targets use IEEE-754 round-to-nearest-even. */
ZORN_PRIVATE_INLINE float zorn_cast_i64_to_f32(int64_t a) { return (float)a; }
ZORN_PRIVATE_INLINE float zorn_cast_u64_to_f32(uint64_t a) { return (float)a; }
ZORN_PRIVATE_INLINE double zorn_cast_i64_to_f64(int64_t a) { return (double)a; }
ZORN_PRIVATE_INLINE double zorn_cast_u64_to_f64(uint64_t a) { return (double)a; }
ZORN_PRIVATE_INLINE double zorn_cast_f32_to_f64(float a) { return (double)a; }
ZORN_PRIVATE_INLINE float zorn_cast_f64_to_f32(double a) { return (float)a; }

ZORN_PRIVATE_INLINE uint32_t zorn_cast_enum_to_u32(uint32_t a) { return a; }

ZORN_PRIVATE_INLINE uint32_t zorn_cast_u32_to_enum(zorn_ctx_t *ctx, uint32_t a,
                                           uint32_t variant_count, uint32_t site) {
    if (a >= variant_count) zorn_trap(ctx, ZORN_TRAP_CAST_RANGE, site);
    return a;
}

#undef ZORN_PRIVATE_INLINE

#endif
