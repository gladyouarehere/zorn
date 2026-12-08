#define _XOPEN_SOURCE 700
/* Deterministic generator of the binary seed corpora (make fuzz-corpus):
 *
 *   OUT/zornstate/  checkpoints of the states of tests/test_zornstate.c, written by
 *                 the real encoder zorn_zornstate_encode, in each fuzz_zornstate mode;
 *   OUT/reflect/  type tables in fuzz_reflect's RAW encoding (the tables of
 *                 tests/test_zornstate.c and tests/test_reflect.c, and rejected
 *                 variants), each followed by value bytes, and BUILT-mode inputs.
 *
 * The output depends only on this program: make fuzz-replay checks that the
 * checked-in corpus equals it. */
#include "zorn_reflect.h"
#include "zorn_store.h"
#include "fuzz_tables.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static const char *out_dir;

static void die(const char *what)
{
    fprintf(stderr, "gen_corpus: %s\n", what);
    exit(1);
}

typedef struct {
    unsigned char *data;
    size_t len, cap;
} buf_t;

static void put(buf_t *b, const void *bytes, size_t len)
{
    if (b->cap - b->len < len) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap - b->len < len) cap *= 2;
        unsigned char *grown = realloc(b->data, cap);
        if (!grown) die("out of memory");
        b->data = grown;
        b->cap = cap;
    }
    if (len) memcpy(b->data + b->len, bytes, len);
    b->len += len;
}

static void put_u8(buf_t *b, unsigned v)
{
    unsigned char c = (unsigned char)v;
    put(b, &c, 1);
}

static bool sink(void *user, const void *bytes, size_t len)
{
    put(user, bytes, len);
    return true;
}

static void make_dir(const char *sub)
{
    char path[4096];
    snprintf(path, sizeof(path), "%s", out_dir);
    if (mkdir(path, 0755) != 0 && errno != EEXIST) die("cannot create the output directory");
    snprintf(path, sizeof(path), "%s/%s", out_dir, sub);
    if (mkdir(path, 0755) != 0 && errno != EEXIST) die("cannot create a corpus directory");
}

static void emit(const char *sub, const char *name, const buf_t *b)
{
    char path[4096];
    snprintf(path, sizeof(path), "%s/%s/gen-%s", out_dir, sub, name);
    FILE *f = fopen(path, "wb");
    if (!f || fwrite(b->data, 1, b->len, f) != b->len || fclose(f) != 0) die(path);
}

/* A fixed linear congruential sequence: the same bytes on every host. */
static void put_lcg(buf_t *b, uint32_t seed, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        seed = seed * 1103515245u + 12345u;
        put_u8(b, seed >> 16);
    }
}

/* ---- zornstate ------------------------------------------------------------------ */

static void build_golden(zorn_domain_t *d, fz_golden_t *g)
{
    memset(g, 0, sizeof(*g));
    g->z = -0.0f;
    g->matrix[0][0] = 1; g->matrix[0][1] = 2; g->matrix[1][0] = 3; g->matrix[1][1] = 4;
    zorn_arena_init_in(&g->empty, 1, 1);
    zorn_arena_init_in(&g->slots, 2, 2);
    zorn_arena_t *a = &g->slots;
    a->cap = 8;
    a->slots = zorn_domain_alloc(d, (size_t)a->cap * a->stride, a->align);
    a->gens = zorn_domain_alloc(d, (size_t)a->cap * sizeof(uint32_t), _Alignof(uint32_t));
    if (!a->slots || !a->gens) die("out of memory");
    a->high = 4;
    a->len = 1;
    a->free_head = 2;
    const uint32_t gens[8] = {2, 3, 4, ZORN_ARENA_NIL - 1, 0, 0, 0, 0};
    memcpy(a->gens, gens, sizeof(gens));
    uint32_t nil = ZORN_ARENA_NIL, zero = 0;
    uint16_t value = 0x1234;
    memcpy(zorn_arena_slot(a, 0), &nil, 4);
    memcpy(zorn_arena_slot(a, 1), &value, 2);
    memcpy(zorn_arena_slot(a, 2), &zero, 4);
}

static void alloc_ok(bool ok)
{
    if (!ok) die("arena allocation failed");
}

static void build_rich(zorn_domain_t *d, fz_rich_t *s)
{
    memset(s, 0, sizeof(*s));
    s->on = true;
    s->inner.i = (fz_ints_t){INT8_MIN, -2, INT32_MAX, INT64_MIN};
    s->inner.u = (fz_uints_t){UINT8_MAX, 0xbeef, 0xdeadbeefu, UINT64_MAX - 1, (size_t)1 << 40};
    uint32_t fbits = 0x7fc12345u;
    memcpy(&s->inner.fl.f, &fbits, 4);
    s->inner.fl.g = -0.0;
    for (uint32_t i = 0; i < 3; i++) s->items[i] = (fz_item_t){i == 1, i, {100 + i, 2 * i + 1}};
    s->some.tag = 1;
    s->some.value = (fz_item_t){false, 2, {7, 9}};
    s->real.tag = 1;
    uint64_t dbits = 0x7ff80000000abcdeull;
    memcpy(&s->real.value, &dbits, 8);
    s->color = 1;
    zorn_arena_init_in(&s->numbers, sizeof(uint64_t), _Alignof(uint64_t));
    zorn_handle_t h[10];
    for (uint64_t i = 0; i < 10; i++) {
        uint64_t v = i * 0x0101010101010101ull;
        alloc_ok(zorn_arena_alloc_in(d, &s->numbers, &v, sizeof(v), &h[i]));
    }
    s->numbers.gens[5] = ZORN_ARENA_NIL - 2;
    alloc_ok(zorn_arena_free_in(&s->numbers, (zorn_handle_t){5, ZORN_ARENA_NIL - 2}));
    alloc_ok(zorn_arena_free_in(&s->numbers, h[1]));
    alloc_ok(zorn_arena_free_in(&s->numbers, h[7]));
    alloc_ok(zorn_arena_free_in(&s->numbers, h[3]));
    zorn_arena_init_in(&s->things, sizeof(fz_item_t), _Alignof(fz_item_t));
    for (uint32_t i = 0; i < 6; i++) {
        fz_item_t it = {i & 1, i % 3, {i, i + 1}};
        alloc_ok(zorn_arena_alloc_in(d, &s->things, &it, sizeof(it), &h[i]));
    }
    alloc_ok(zorn_arena_free_in(&s->things, h[0]));
    alloc_ok(zorn_arena_free_in(&s->things, h[4]));
}

static void build_pe(zorn_domain_t *d, fz_pe_root_t *s, bool queue)
{
    memset(s, 0, sizeof(*s));
    s->r.tag = 0;
    s->r.payload.v0 = -5;
    s->e.tag = 1;
    s->e.payload.v1 = 7;
    s->q.tag = queue;
    s->f.tag = queue;
    if (!queue) return;
    s->f.payload.v1 = 1;
    zorn_arena_t *a = &s->q.payload.v1;
    zorn_arena_init_in(a, 4, 4);
    zorn_handle_t h[3];
    for (uint32_t i = 0; i < 3; i++) {
        uint32_t v = 10 * (i + 1);
        alloc_ok(zorn_arena_alloc_in(d, a, &v, sizeof(v), &h[i]));
    }
    alloc_ok(zorn_arena_free_in(a, h[1]));
}

static void encode(const fuzz_table_t *t, const void *state, buf_t *file)
{
    zorn_zornstate_anchor_t a = {FUZZ_TARGET, FUZZ_COMMIT, FUZZ_GEN, FUZZ_TICK, FUZZ_HASH1, FUZZ_HASH2};
    zorn_zornstate_error_t err;
    file->len = 0;
    if (!zorn_zornstate_encode(t->types, t->root, state, &a, sink, file, NULL, &err)) die(err.reason);
}

enum { PAYLOAD_OFF = ZORN_ZORNSTATE_MAGIC_LEN + 2 + sizeof(FUZZ_TARGET) - 1 + 24 + 128 + 8 };

/* One checkpoint in every mode of fuzz_zornstate. */
static void emit_checkpoint(uint32_t table, const char *label, const buf_t *file)
{
    static const struct { const char *suffix; unsigned mode, options; } modes[] = {
        {"raw", FUZZ_RAW, 0},
        {"framed", FUZZ_FRAMED, 0},
        {"other-anchor", FUZZ_OTHER_ANCHOR, 0},
        {"bad-crc", FUZZ_BAD_CRC, 0},
        {"quota", FUZZ_FRAMED, 0x30}, /* mem_limit 128 bytes */
        {"deny1", FUZZ_FRAMED, 0x02}, /* the second allocation fails */
    };
    for (size_t i = 0; i < sizeof(modes) / sizeof(modes[0]); i++) {
        buf_t b = {0};
        put_u8(&b, modes[i].mode << 3 | table);
        put_u8(&b, modes[i].options);
        if (modes[i].mode == FUZZ_RAW) put(&b, file->data, file->len);
        else put(&b, file->data + PAYLOAD_OFF, file->len - PAYLOAD_OFF - 4);
        char name[128];
        snprintf(name, sizeof(name), "%s-%s", label, modes[i].suffix);
        emit("zornstate", name, &b);
        free(b.data);
    }
}

static void gen_zornstate(void)
{
    make_dir("zornstate");
    zorn_domain_t *d = zorn_domain_create(0);
    if (!d) die("out of memory");
    buf_t file = {0};

    fz_golden_t golden;
    build_golden(d, &golden);
    encode(&fuzz_tables[0], &golden, &file);
    emit_checkpoint(0, "golden", &file);

    fz_rich_t rich;
    build_rich(d, &rich);
    encode(&fuzz_tables[1], &rich, &file);
    emit_checkpoint(1, "rich", &file);

    fz_pe_root_t pe;
    build_pe(d, &pe, true);
    encode(&fuzz_tables[2], &pe, &file);
    emit_checkpoint(2, "payload-enum-queue", &file);
    build_pe(d, &pe, false);
    encode(&fuzz_tables[2], &pe, &file);
    emit_checkpoint(2, "payload-enum-empty", &file);

    uint64_t item = UINT64_C(0x67452301efcdab89);
    fz_seq_row_t rows[] = {
        {.id = UINT64_C(0x1122334455667788), .valid = true, .items = {(uint8_t *)&item, 1, 1}},
        {.id = 7},
    };
    zorn_seq_t outer = {(uint8_t *)rows, 2, 2};
    encode(&fuzz_tables[3], &outer, &file);
    emit_checkpoint(3, "seq", &file);

    static uint8_t raw[] = {0x00, 0xff, 0x80, 0x7f};
    static uint8_t name[] = "h\xc3\xa9llo \xe2\x82\xac";
    static uint8_t tag0[] = "a", tag1[] = "\xf0\x9f\x98\x80";
    zorn_bytes_t tags[] = {{tag0, 1, 1}, {tag1, 4, 4}};
    fz_text_t text = {
        .raw = {raw, sizeof(raw), sizeof(raw)},
        .name = {name, sizeof(name) - 1, sizeof(name) - 1},
        .tags = {(uint8_t *)tags, 2, 2},
        .port = {1, 8080},
    };
    encode(&fuzz_tables[4], &text, &file);
    emit_checkpoint(4, "text", &file);
    fz_text_t empty = {0};
    encode(&fuzz_tables[4], &empty, &file);
    emit_checkpoint(4, "text-empty", &file);

    free(file.data);
    zorn_domain_destroy(d);
}

/* ---- reflect (RAW encoding of fuzz_reflect.c) --------------------------------- */

static void put_small32(buf_t *b, uint32_t v)
{
    if (v < 0xfe) {
        put_u8(b, v);
    } else if (v == UINT32_MAX) {
        put_u8(b, 0xff);
    } else {
        put_u8(b, 0xfe);
        for (unsigned i = 0; i < 4; i++) put_u8(b, (v >> (8 * i)) & 0xffu);
    }
}

static void put_name(buf_t *b, const char *name)
{
    if (!name) {
        put_u8(b, 0xff);
        return;
    }
    size_t len = strlen(name);
    if (len > 16) die("name longer than 16 bytes");
    put_u8(b, (unsigned)len);
    put(b, name, len);
}

/* byte 0 even (RAW), n - 1, descriptors, root. */
static void put_table(buf_t *b, const zorn_type_desc_t *types, uint32_t n, uint32_t root)
{
    if (n < 1 || n > 32) die("table size");
    put_u8(b, 0);
    put_u8(b, n - 1);
    for (uint32_t i = 0; i < n; i++) {
        const zorn_type_desc_t *t = &types[i];
        put_small32(b, t->kind);
        put_small32(b, t->size);
        put_small32(b, t->align);
        put_small32(b, t->is_copy);
        put_small32(b, t->elem);
        put_small32(b, t->count);
        put_small32(b, t->payload_offset);
        if ((t->fields || t->variants) && t->count > 16) die("list longer than 16 entries");
        put_u8(b, (t->fields ? 1u : 0u) | (t->variants ? 2u : 0u));
        for (uint32_t k = 0; t->fields && k < t->count; k++) {
            put_name(b, t->fields[k].name);
            put_small32(b, t->fields[k].type);
            put_small32(b, t->fields[k].offset);
        }
        for (uint32_t k = 0; t->variants && k < t->count; k++) put_name(b, t->variants[k]);
    }
    put_small32(b, root);
}

/* The table alone (an all-zero value), then with value bytes of 0x01 and of a
 * fixed sequence. */
static void emit_table(const char *label, const zorn_type_desc_t *types, uint32_t n, uint32_t root,
                       bool accepted)
{
    uint32_t index;
    if ((zorn_reflect_types_problem(types, n, &index) == NULL) != accepted) die(label);
    buf_t b = {0};
    put_table(&b, types, n, root);
    char name[128];
    snprintf(name, sizeof(name), "raw-%s", label);
    emit("reflect", name, &b);
    if (accepted) {
        size_t table = b.len;
        for (int i = 0; i < 192; i++) put_u8(&b, 1);
        snprintf(name, sizeof(name), "raw-%s-ones", label);
        emit("reflect", name, &b);
        b.len = table;
        put_lcg(&b, (uint32_t)table * 2654435761u, 192);
        snprintf(name, sizeof(name), "raw-%s-mixed", label);
        emit("reflect", name, &b);
    }
    free(b.data);
}

/* tests/test_reflect.c's state, with the alignments its table leaves implicit. */
typedef struct { uint8_t tag; zorn_handle_t value; } fz_option_handle;
typedef struct { uint32_t mode; uint8_t visible; } fz_point;
typedef struct { zorn_arena_t arenas[2]; fz_option_handle focus; fz_point grid[2][2]; } fz_state;
enum { V_U32, V_BOOL, V_MODE, V_POINT, V_HANDLE, V_OPTION, V_ARENA, V_ARENAS, V_ROW, V_GRID, V_STATE, V_N };
static const zorn_field_desc_t fz_point_fields[] = {
    FUZZ_FIELD(fz_point, mode, V_MODE), FUZZ_FIELD(fz_point, visible, V_BOOL),
};
static const zorn_field_desc_t fz_state_fields[] = {
    FUZZ_FIELD(fz_state, arenas, V_ARENAS), FUZZ_FIELD(fz_state, focus, V_OPTION),
    FUZZ_FIELD(fz_state, grid, V_GRID),
};
static const char *const fz_modes[] = {"idle", "busy"};
static const zorn_type_desc_t fz_view_types[V_N] = {
    [V_U32] = FUZZ_SCALAR(ZORN_K_U32, uint32_t),
    [V_BOOL] = FUZZ_SCALAR(ZORN_K_BOOL, bool),
    [V_MODE] = {.kind = ZORN_K_ENUM, .size = 4, .align = 4, .count = 2, .variants = fz_modes, .is_copy = 1},
    [V_POINT] = FUZZ_STRUCT(fz_point, fz_point_fields, 1),
    [V_HANDLE] = {.kind = ZORN_K_HANDLE, .size = 8, .align = 4, .elem = V_POINT, .is_copy = 1},
    [V_OPTION] = {.kind = ZORN_K_OPTION, .size = sizeof(fz_option_handle), .align = 4, .elem = V_HANDLE,
                  .is_copy = 1, .payload_offset = offsetof(fz_option_handle, value)},
    [V_ARENA] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = V_POINT},
    [V_ARENAS] = {.kind = ZORN_K_ARRAY, .size = sizeof(zorn_arena_t[2]), .align = 8, .elem = V_ARENA, .count = 2},
    [V_ROW] = {.kind = ZORN_K_ARRAY, .size = sizeof(fz_point[2]), .align = 4, .elem = V_POINT, .count = 2,
               .is_copy = 1},
    [V_GRID] = {.kind = ZORN_K_ARRAY, .size = sizeof(fz_point[2][2]), .align = 4, .elem = V_ROW, .count = 2,
                .is_copy = 1},
    [V_STATE] = FUZZ_STRUCT(fz_state, fz_state_fields, 0),
};

static void gen_reflect(void)
{
    make_dir("reflect");
    for (size_t i = 0; i < FUZZ_TABLES; i++)
        emit_table(fuzz_tables[i].name, fuzz_tables[i].types, fuzz_tables[i].count, fuzz_tables[i].root, true);
    emit_table("view", fz_view_types, V_N, V_STATE, true);
    /* Every root of the rich table, so that each kind is a root once. */
    for (uint32_t r = 0; r < R_ROOT; r += 6) {
        char label[32];
        snprintf(label, sizeof(label), "rich-root%u", (unsigned)r);
        emit_table(label, fz_rich_types, R_N, r, true);
    }

    /* Rejected tables (zorn_reflect_types_problem names a type). */
    zorn_type_desc_t bad[E_N];
    zorn_field_desc_t variants[2];
    memcpy(bad, fz_pe_types, sizeof(bad));
    memcpy(variants, fz_pe_jobs_variants, sizeof(variants));
    bad[E_JOBS].fields = variants;
    variants[1].offset = 4;
    emit_table("bad-variant-offset", bad, E_N, E_ROOT, false);
    memcpy(bad, fz_pe_types, sizeof(bad));
    bad[E_JOBS].is_copy = 1;
    emit_table("bad-copy-flag", bad, E_N, E_ROOT, false);
    memcpy(bad, fz_pe_types, sizeof(bad));
    bad[E_FLAG].size = 12;
    emit_table("bad-enum-size", bad, E_N, E_ROOT, false);
    zorn_type_desc_t seq[Q_N];
    memcpy(seq, fz_seq_types, sizeof(seq));
    seq[Q_ITEMS].elem = Q_ROWS; /* a sequence of itself through the row */
    seq[Q_ROW].size = 32;
    emit_table("bad-seq-cycle", seq, Q_N, Q_ROWS, false);
    zorn_type_desc_t text[T_N];
    memcpy(text, fz_text_types, sizeof(text));
    text[T_STRING].is_copy = 1;
    emit_table("bad-string-copy", text, T_N, T_ROOT, false);
    zorn_type_desc_t cyc[V_N];
    memcpy(cyc, fz_view_types, sizeof(cyc));
    cyc[V_ROW].elem = V_GRID;
    emit_table("bad-array-cycle", cyc, V_N, V_STATE, false);
    memcpy(cyc, fz_view_types, sizeof(cyc));
    cyc[V_ARENA].elem = V_ARENAS;
    emit_table("bad-arena-owned", cyc, V_N, V_STATE, false);
    memcpy(cyc, fz_view_types, sizeof(cyc));
    cyc[V_BOOL].kind = 0;
    emit_table("bad-kind", cyc, V_N, V_STATE, false);

    /* BUILT mode: byte 0 odd, then fixed sequences. */
    for (uint32_t i = 0; i < 12; i++) {
        buf_t b = {0};
        put_u8(&b, 1);
        put_lcg(&b, 0x9e3779b9u * (i + 1), 64 + 32 * i);
        char name[32];
        snprintf(name, sizeof(name), "built-%02u", (unsigned)i);
        emit("reflect", name, &b);
        free(b.data);
    }
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "usage: %s OUTPUT_DIR\n", argv[0]);
        return 2;
    }
    out_dir = argv[1];
    gen_zornstate();
    gen_reflect();
    return 0;
}
