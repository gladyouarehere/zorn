#ifndef ZORN_FUZZ_TABLES_H
#define ZORN_FUZZ_TABLES_H

/* Trusted type tables and the checkpoint anchor shared by fuzz_zornstate.c and
 * gen_corpus.c. The first four are the tables of tests/test_zornstate.c (golden,
 * rich, payload enums, sequences); the fifth adds Bytes, String and Seq<String>.
 * Every translation unit that includes this header uses fuzz_tables. */

#include "zorn_rt.h"

#include <stddef.h>
#include <stdint.h>

#define FUZZ_FIELD(T, member, index) {#member, index, (uint32_t)offsetof(T, member)}
#define FUZZ_SCALAR(K, T) {.kind = K, .size = sizeof(T), .align = _Alignof(T), .is_copy = 1}
#define FUZZ_STRUCT(T, F, copy) {.kind = ZORN_K_STRUCT, .size = sizeof(T), .align = _Alignof(T), \
    .is_copy = copy, .count = sizeof(F) / sizeof(F[0]), .fields = F}

/* ---- golden (test_zornstate.c §3) ---- */
typedef struct { uint8_t tag; uint32_t value; } fz_opt_u32;
typedef struct {
    float z;
    uint16_t matrix[2][2];
    fz_opt_u32 maybe;
    zorn_arena_t empty;
    zorn_arena_t slots;
} fz_golden_t;
enum { G_F32, G_U16, G_ROW, G_MATRIX, G_U32, G_OPT, G_U8, G_EMPTY, G_SLOTS, G_ROOT, G_N };
static const zorn_field_desc_t fz_golden_fields[] = {
    FUZZ_FIELD(fz_golden_t, z, G_F32), FUZZ_FIELD(fz_golden_t, matrix, G_MATRIX),
    FUZZ_FIELD(fz_golden_t, maybe, G_OPT), FUZZ_FIELD(fz_golden_t, empty, G_EMPTY),
    FUZZ_FIELD(fz_golden_t, slots, G_SLOTS),
};
static const zorn_type_desc_t fz_golden_types[G_N] = {
    [G_F32] = FUZZ_SCALAR(ZORN_K_F32, float),
    [G_U16] = FUZZ_SCALAR(ZORN_K_U16, uint16_t),
    [G_ROW] = {.kind = ZORN_K_ARRAY, .size = 4, .align = 2, .is_copy = 1, .elem = G_U16, .count = 2},
    [G_MATRIX] = {.kind = ZORN_K_ARRAY, .size = 8, .align = 2, .is_copy = 1, .elem = G_ROW, .count = 2},
    [G_U32] = FUZZ_SCALAR(ZORN_K_U32, uint32_t),
    [G_OPT] = {.kind = ZORN_K_OPTION, .size = sizeof(fz_opt_u32), .align = _Alignof(fz_opt_u32),
               .is_copy = 1, .elem = G_U32, .payload_offset = offsetof(fz_opt_u32, value)},
    [G_U8] = FUZZ_SCALAR(ZORN_K_U8, uint8_t),
    [G_EMPTY] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = G_U8},
    [G_SLOTS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = G_U16},
    [G_ROOT] = FUZZ_STRUCT(fz_golden_t, fz_golden_fields, 0),
};

/* ---- rich (test_zornstate.c §6) ---- */
typedef struct { int8_t a; int16_t b; int32_t c; int64_t d; } fz_ints_t;
typedef struct { uint8_t a; uint16_t b; uint32_t c; uint64_t d; size_t e; } fz_uints_t;
typedef struct { float f; double g; } fz_floats_t;
typedef struct { bool flag; uint32_t color; zorn_handle_t h; } fz_item_t;
typedef struct { uint8_t tag; fz_item_t value; } fz_opt_item_t;
typedef struct { uint8_t tag; double value; } fz_opt_f64_t;
typedef struct { fz_ints_t i; fz_uints_t u; fz_floats_t fl; } fz_inner_t;
typedef struct {
    bool on;
    fz_inner_t inner;
    fz_item_t items[3];
    fz_opt_item_t some, none;
    fz_opt_f64_t real;
    zorn_arena_t numbers;
    uint32_t color;
    zorn_arena_t things;
} fz_rich_t;
enum {
    R_BOOL, R_I8, R_I16, R_I32, R_I64, R_U8, R_U16, R_U32, R_U64, R_USIZE, R_F32, R_F64,
    R_COLOR, R_HANDLE, R_INTS, R_UINTS, R_FLOATS, R_INNER, R_ITEM, R_ITEMS, R_OPT_ITEM,
    R_OPT_F64, R_NUMBERS, R_THINGS, R_ROOT, R_N
};
static const char *const fz_colors[] = {"red", "green", "blue"};
static const zorn_field_desc_t fz_ints_fields[] = {
    FUZZ_FIELD(fz_ints_t, a, R_I8), FUZZ_FIELD(fz_ints_t, b, R_I16),
    FUZZ_FIELD(fz_ints_t, c, R_I32), FUZZ_FIELD(fz_ints_t, d, R_I64),
};
static const zorn_field_desc_t fz_uints_fields[] = {
    FUZZ_FIELD(fz_uints_t, a, R_U8), FUZZ_FIELD(fz_uints_t, b, R_U16), FUZZ_FIELD(fz_uints_t, c, R_U32),
    FUZZ_FIELD(fz_uints_t, d, R_U64), FUZZ_FIELD(fz_uints_t, e, R_USIZE),
};
static const zorn_field_desc_t fz_floats_fields[] = {
    FUZZ_FIELD(fz_floats_t, f, R_F32), FUZZ_FIELD(fz_floats_t, g, R_F64),
};
static const zorn_field_desc_t fz_inner_fields[] = {
    FUZZ_FIELD(fz_inner_t, i, R_INTS), FUZZ_FIELD(fz_inner_t, u, R_UINTS),
    FUZZ_FIELD(fz_inner_t, fl, R_FLOATS),
};
static const zorn_field_desc_t fz_item_fields[] = {
    FUZZ_FIELD(fz_item_t, flag, R_BOOL), FUZZ_FIELD(fz_item_t, color, R_COLOR),
    FUZZ_FIELD(fz_item_t, h, R_HANDLE),
};
static const zorn_field_desc_t fz_rich_fields[] = {
    FUZZ_FIELD(fz_rich_t, on, R_BOOL), FUZZ_FIELD(fz_rich_t, inner, R_INNER),
    FUZZ_FIELD(fz_rich_t, items, R_ITEMS), FUZZ_FIELD(fz_rich_t, some, R_OPT_ITEM),
    FUZZ_FIELD(fz_rich_t, none, R_OPT_ITEM), FUZZ_FIELD(fz_rich_t, real, R_OPT_F64),
    FUZZ_FIELD(fz_rich_t, numbers, R_NUMBERS), FUZZ_FIELD(fz_rich_t, color, R_COLOR),
    FUZZ_FIELD(fz_rich_t, things, R_THINGS),
};
static const zorn_type_desc_t fz_rich_types[R_N] = {
    [R_BOOL] = FUZZ_SCALAR(ZORN_K_BOOL, bool), [R_I8] = FUZZ_SCALAR(ZORN_K_I8, int8_t),
    [R_I16] = FUZZ_SCALAR(ZORN_K_I16, int16_t), [R_I32] = FUZZ_SCALAR(ZORN_K_I32, int32_t),
    [R_I64] = FUZZ_SCALAR(ZORN_K_I64, int64_t), [R_U8] = FUZZ_SCALAR(ZORN_K_U8, uint8_t),
    [R_U16] = FUZZ_SCALAR(ZORN_K_U16, uint16_t), [R_U32] = FUZZ_SCALAR(ZORN_K_U32, uint32_t),
    [R_U64] = FUZZ_SCALAR(ZORN_K_U64, uint64_t), [R_USIZE] = FUZZ_SCALAR(ZORN_K_USIZE, size_t),
    [R_F32] = FUZZ_SCALAR(ZORN_K_F32, float), [R_F64] = FUZZ_SCALAR(ZORN_K_F64, double),
    [R_COLOR] = {.kind = ZORN_K_ENUM, .size = 4, .align = 4, .is_copy = 1, .count = 3,
                 .variants = fz_colors},
    [R_HANDLE] = {.kind = ZORN_K_HANDLE, .size = 8, .align = 4, .is_copy = 1, .elem = R_ITEM},
    [R_INTS] = FUZZ_STRUCT(fz_ints_t, fz_ints_fields, 1),
    [R_UINTS] = FUZZ_STRUCT(fz_uints_t, fz_uints_fields, 1),
    [R_FLOATS] = FUZZ_STRUCT(fz_floats_t, fz_floats_fields, 1),
    [R_INNER] = FUZZ_STRUCT(fz_inner_t, fz_inner_fields, 1),
    [R_ITEM] = FUZZ_STRUCT(fz_item_t, fz_item_fields, 1),
    [R_ITEMS] = {.kind = ZORN_K_ARRAY, .size = sizeof(fz_item_t[3]), .align = _Alignof(fz_item_t),
                 .is_copy = 1, .elem = R_ITEM, .count = 3},
    [R_OPT_ITEM] = {.kind = ZORN_K_OPTION, .size = sizeof(fz_opt_item_t), .align = _Alignof(fz_opt_item_t),
                    .is_copy = 1, .elem = R_ITEM, .payload_offset = offsetof(fz_opt_item_t, value)},
    [R_OPT_F64] = {.kind = ZORN_K_OPTION, .size = sizeof(fz_opt_f64_t), .align = _Alignof(fz_opt_f64_t),
                   .is_copy = 1, .elem = R_F64, .payload_offset = offsetof(fz_opt_f64_t, value)},
    [R_NUMBERS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = R_U64},
    [R_THINGS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = R_ITEM},
    [R_ROOT] = FUZZ_STRUCT(fz_rich_t, fz_rich_fields, 0),
};

/* ---- payload enums (test_zornstate.c §10) ---- */
typedef struct { uint32_t tag; union { int64_t v0; uint64_t v1; } payload; } fz_pe_parse_t;
typedef struct { uint32_t tag; union { zorn_arena_t v1; } payload; } fz_pe_jobs_t;
typedef struct { uint32_t tag; union { uint8_t v1; } payload; } fz_pe_flag_t;
typedef struct { fz_pe_parse_t r; fz_pe_jobs_t q; fz_pe_flag_t f; fz_pe_parse_t e; } fz_pe_root_t;
enum { E_I64, E_USIZE, E_U32, E_BOOL, E_ARENA, E_PARSE, E_JOBS, E_FLAG, E_ROOT, E_N };
static const char *const fz_pe_parse_names[] = {"Ok", "Err"};
static const char *const fz_pe_jobs_names[] = {"Empty", "Queue"};
static const char *const fz_pe_flag_names[] = {"Clear", "Set"};
static const zorn_field_desc_t fz_pe_parse_variants[] = {{"Ok", E_I64, 8}, {"Err", E_USIZE, 8}};
static const zorn_field_desc_t fz_pe_jobs_variants[] = {{"Empty", UINT32_MAX, 8}, {"Queue", E_ARENA, 8}};
static const zorn_field_desc_t fz_pe_flag_variants[] = {{"Clear", UINT32_MAX, 4}, {"Set", E_BOOL, 4}};
static const zorn_field_desc_t fz_pe_root_fields[] = {
    FUZZ_FIELD(fz_pe_root_t, r, E_PARSE), FUZZ_FIELD(fz_pe_root_t, q, E_JOBS),
    FUZZ_FIELD(fz_pe_root_t, f, E_FLAG), FUZZ_FIELD(fz_pe_root_t, e, E_PARSE),
};
static const zorn_type_desc_t fz_pe_types[E_N] = {
    [E_I64] = FUZZ_SCALAR(ZORN_K_I64, int64_t), [E_USIZE] = FUZZ_SCALAR(ZORN_K_USIZE, size_t),
    [E_U32] = FUZZ_SCALAR(ZORN_K_U32, uint32_t), [E_BOOL] = FUZZ_SCALAR(ZORN_K_BOOL, bool),
    [E_ARENA] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = E_U32},
    [E_PARSE] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 16, .align = 8, .is_copy = 1, .count = 2,
                 .payload_offset = 8, .fields = fz_pe_parse_variants, .variants = fz_pe_parse_names},
    [E_JOBS] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 48, .align = 8, .count = 2,
                .payload_offset = 8, .fields = fz_pe_jobs_variants, .variants = fz_pe_jobs_names},
    [E_FLAG] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 8, .align = 4, .is_copy = 1, .count = 2,
                .payload_offset = 4, .fields = fz_pe_flag_variants, .variants = fz_pe_flag_names},
    [E_ROOT] = FUZZ_STRUCT(fz_pe_root_t, fz_pe_root_fields, 0),
};

/* ---- sequences (test_zornstate.c §11) ---- */
typedef struct { uint64_t id; bool valid; zorn_seq_t items; } fz_seq_row_t;
enum { Q_U64, Q_BOOL, Q_ITEMS, Q_ROW, Q_ROWS, Q_N };
static const zorn_field_desc_t fz_seq_row_fields[] = {
    FUZZ_FIELD(fz_seq_row_t, id, Q_U64), FUZZ_FIELD(fz_seq_row_t, valid, Q_BOOL),
    FUZZ_FIELD(fz_seq_row_t, items, Q_ITEMS),
};
static const zorn_type_desc_t fz_seq_types[Q_N] = {
    [Q_U64] = FUZZ_SCALAR(ZORN_K_U64, uint64_t), [Q_BOOL] = FUZZ_SCALAR(ZORN_K_BOOL, bool),
    [Q_ITEMS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = Q_U64},
    [Q_ROW] = FUZZ_STRUCT(fz_seq_row_t, fz_seq_row_fields, 0),
    [Q_ROWS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = Q_ROW},
};

/* ---- text: Bytes, String, Seq<String>, Option<u16> ---- */
typedef struct { uint8_t tag; uint16_t value; } fz_opt_u16_t;
typedef struct { zorn_bytes_t raw; zorn_bytes_t name; zorn_seq_t tags; fz_opt_u16_t port; } fz_text_t;
enum { T_U16, T_BYTES, T_STRING, T_TAGS, T_OPT, T_ROOT, T_N };
static const zorn_field_desc_t fz_text_fields[] = {
    FUZZ_FIELD(fz_text_t, raw, T_BYTES), FUZZ_FIELD(fz_text_t, name, T_STRING),
    FUZZ_FIELD(fz_text_t, tags, T_TAGS), FUZZ_FIELD(fz_text_t, port, T_OPT),
};
static const zorn_type_desc_t fz_text_types[T_N] = {
    [T_U16] = FUZZ_SCALAR(ZORN_K_U16, uint16_t),
    [T_BYTES] = {.kind = ZORN_K_BYTES, .size = sizeof(zorn_bytes_t), .align = 8},
    [T_STRING] = {.kind = ZORN_K_STRING, .size = sizeof(zorn_bytes_t), .align = 8},
    [T_TAGS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = T_STRING},
    [T_OPT] = {.kind = ZORN_K_OPTION, .size = sizeof(fz_opt_u16_t), .align = _Alignof(fz_opt_u16_t),
               .is_copy = 1, .elem = T_U16, .payload_offset = offsetof(fz_opt_u16_t, value)},
    [T_ROOT] = FUZZ_STRUCT(fz_text_t, fz_text_fields, 0),
};

typedef struct {
    const char *name;
    const zorn_type_desc_t *types;
    uint32_t count, root;
    bool has_handles; /* the decoder clears resource-token handles */
} fuzz_table_t;

static const fuzz_table_t fuzz_tables[] = {
    {"golden", fz_golden_types, G_N, G_ROOT, false},
    {"rich", fz_rich_types, R_N, R_ROOT, true},
    {"payload-enum", fz_pe_types, E_N, E_ROOT, false},
    {"seq", fz_seq_types, Q_N, Q_ROWS, false},
    {"text", fz_text_types, T_N, T_ROOT, false},
};
enum { FUZZ_TABLES = sizeof(fuzz_tables) / sizeof(fuzz_tables[0]) };

/* The anchor every framed input is checked against (that of the golden fixture). */
#define FUZZ_TARGET "x86_64-unknown-linux-gnu"
#define FUZZ_COMMIT 1u
#define FUZZ_GEN 1u
#define FUZZ_TICK 7u
#define FUZZ_HASH1 "1111111111111111111111111111111111111111111111111111111111111111"
#define FUZZ_HASH2 "2222222222222222222222222222222222222222222222222222222222222222"
#define FUZZ_HASH3 "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

/* Input of fuzz_zornstate: byte 0 selects the table (bits 0-2, modulo the table
 * count) and the mode (bits 3-4); byte 1 the decode options; the rest is the
 * file (FUZZ_RAW) or the payload framed by the harness. */
enum { FUZZ_RAW, FUZZ_FRAMED, FUZZ_OTHER_ANCHOR, FUZZ_BAD_CRC };

#endif
