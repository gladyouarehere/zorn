#define _XOPEN_SOURCE 700
#include "zorn_reflect.h"

#include <assert.h>
#include <float.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

typedef struct { uint8_t tag; zorn_handle_t value; } option_handle;
typedef struct { uint32_t mode; uint8_t visible; } point;
typedef struct { zorn_arena_t arenas[2]; option_handle focus; point grid[2][2]; } state;
enum { U32, BOOL, MODE, POINT, HANDLE, OPTION, ARENA, ARENAS, ROW, GRID, STATE, N_TYPES };
#define FIELD(T, member, index) {#member, index, offsetof(T, member)}
static const zorn_field_desc_t pf[] = {FIELD(point, mode, MODE), FIELD(point, visible, BOOL)};
static const zorn_field_desc_t sf[] = {FIELD(state, arenas, ARENAS), FIELD(state, focus, OPTION),
                                     FIELD(state, grid, GRID)};
static const char *const modes[] = {"idle", "busy"};
static const zorn_type_desc_t types[] = {
    [U32] = {.kind=ZORN_K_U32, .size=4, .align=4, .is_copy=1},
    [BOOL] = {.kind=ZORN_K_BOOL, .size=1, .align=1, .is_copy=1},
    [MODE] = {.kind=ZORN_K_ENUM, .size=4, .align=4, .count=2, .variants=modes, .is_copy=1},
    [POINT] = {.kind=ZORN_K_STRUCT, .size=sizeof(point), .align=_Alignof(point), .count=2, .fields=pf, .is_copy=1},
    [HANDLE] = {.kind=ZORN_K_HANDLE, .size=sizeof(zorn_handle_t), .elem=POINT, .is_copy=1},
    [OPTION] = {.kind=ZORN_K_OPTION, .size=sizeof(option_handle), .elem=HANDLE, .is_copy=1,
                .payload_offset=offsetof(option_handle, value)},
    [ARENA] = {.kind=ZORN_K_ARENA, .size=sizeof(zorn_arena_t), .elem=POINT},
    [ARENAS] = {.kind=ZORN_K_ARRAY, .size=sizeof(zorn_arena_t[2]), .elem=ARENA, .count=2},
    [ROW] = {.kind=ZORN_K_ARRAY, .size=sizeof(point[2]), .elem=POINT, .count=2, .is_copy=1},
    [GRID] = {.kind=ZORN_K_ARRAY, .size=sizeof(point[2][2]), .elem=ROW, .count=2, .is_copy=1},
    [STATE] = {.kind=ZORN_K_STRUCT, .size=sizeof(state), .count=3, .fields=sf},
};

static zorn_reflect_page_t dump(const zorn_type_desc_t *table, uint32_t type, const void *value,
                              const zorn_reflect_options_t *opts, const char *expected)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    assert(zorn_reflect_write(table, type, value, opts, &j, &page));
    assert(!strcmp(zorn_json_data(&j), expected));
    zorn_json_doc_t doc = {0};
    zorn_json_error_t error;
    assert(zorn_json_parse(&doc, zorn_json_data(&j), strlen(expected), &error));
    zorn_json_doc_destroy(&doc);
    zorn_json_destroy(&j);
    return page;
}

static void primitives(void)
{
#define SCALAR(K, T, V, text) dump(&(zorn_type_desc_t){.kind=K}, 0, &(T){V}, NULL, text)
    SCALAR(ZORN_K_BOOL, uint8_t, 0, "false");
    SCALAR(ZORN_K_I8, int8_t, -128, "-128");
    SCALAR(ZORN_K_I16, int16_t, -32768, "-32768");
    SCALAR(ZORN_K_I32, int32_t, INT32_MIN, "-2147483648");
    SCALAR(ZORN_K_I64, int64_t, INT64_MIN, "-9223372036854775808");
    SCALAR(ZORN_K_U8, uint8_t, UINT8_MAX, "255");
    SCALAR(ZORN_K_U16, uint16_t, UINT16_MAX, "65535");
    SCALAR(ZORN_K_U32, uint32_t, UINT32_MAX, "4294967295");
    SCALAR(ZORN_K_U64, uint64_t, UINT64_MAX, "18446744073709551615");
    SCALAR(ZORN_K_USIZE, size_t, SIZE_MAX, "18446744073709551615");
    SCALAR(ZORN_K_F32, float, INFINITY, "\"Infinity\"");
    SCALAR(ZORN_K_F64, double, NAN, "\"NaN\"");
#undef SCALAR
}

static zorn_path_error_t lookup(const state *s, const char *path, uint32_t wanted, const void *addr)
{
    uint32_t type;
    const void *p;
    zorn_path_error_t e;
    assert(zorn_reflect_resolve(types, N_TYPES, STATE, s, path, &type, &p, &e) == (addr != NULL));
    if (addr) assert(p == addr && type == wanted);
    else assert(e.reason && e.segment);
    return e;
}

static void paths(state *s)
{
    const point *last = zorn_arena_slot(&s->arenas[0], 3);
    lookup(s, "", STATE, s);
    lookup(s, "grid[1][0].mode", MODE, &s->grid[1][0].mode);
    lookup(s, "arenas[0][3].visible", BOOL, &last->visible);
    lookup(s, "focus", OPTION, &s->focus);
    lookup(s, "focus.gen", U32, &s->focus.value.gen);
    lookup(s, "focus.index", U32, &s->focus.value.index);
    s->focus.tag = 0;
    assert(!strcmp(lookup(s, "focus.gen", 0, NULL).code, "E_PATH_NONE"));
    s->focus.tag = 1;
    zorn_path_error_t e = lookup(s, "grid[0][0].typo", 0, NULL);
    assert(!strcmp(e.code, "E_PATH_INVALID") && !strcmp(e.reason, "unknown field"));
    assert(e.segment_len == 4 && !strncmp(e.segment, "typo", 4) && e.fields == pf && e.field_count == 2);
    assert(lookup(s, "arenas[0][4]", 0, NULL).bound == 4);
    assert(lookup(s, "grid[2]", 0, NULL).bound == 2);
    assert(!strcmp(lookup(s, "arenas[0][1]", 0, NULL).reason, "slot is not occupied"));
    const char *bad[] = {".grid", "grid.", "grid[", "grid[]", "grid[-1]", "grid[0", "grid[0]x",
                         "grid[18446744073709551616]", "focus.nope", "focus.gen[0]", "focus.gen.x"};
    for (size_t i = 0; i < sizeof(bad)/sizeof(*bad); ++i)
        assert(!strcmp(lookup(s, bad[i], 0, NULL).code, "E_PATH_INVALID"));
}

static void validate_state(state *s, bool expected)
{
    const char *reason;
    assert(zorn_reflect_validate(types, STATE, s, &reason) == expected);
    assert((reason == NULL) == expected);
}

static void corruptions(state *s)
{
    zorn_arena_t *a = &s->arenas[0];
    point *pt = zorn_arena_slot(a, 0);
#define CORRUPT(field, bad) do { uint32_t saved = (field); (field) = (bad); \
    validate_state(s, false); (field) = saved; } while (0)
    CORRUPT(s->grid[1][1].mode, 2);
    CORRUPT(pt->visible, 2);
    CORRUPT(s->focus.tag, 2);
    CORRUPT(a->len, a->high + 1);
    CORRUPT(a->len, 0);
    CORRUPT(a->high, a->cap + 1);
    CORRUPT(a->stride, 1);
    CORRUPT(a->gens[2], 0);
    CORRUPT(a->gens[a->high], 1);
    CORRUPT(a->free_head, ZORN_ARENA_NIL);
    CORRUPT(a->free_head, a->high);
    CORRUPT(a->free_head, 0);
    CORRUPT(a->gens[a->free_head], UINT32_MAX - 1);
#undef CORRUPT
    void *slot = zorn_arena_slot(a, a->free_head);
    uint32_t next;
    memcpy(&next, slot, sizeof(next));
    memcpy(slot, &a->free_head, sizeof(next));
    validate_state(s, false);
    memcpy(slot, &next, sizeof(next));
    validate_state(s, true);
}

static void page_checks(const state *s)
{
    const zorn_arena_t *a = &s->arenas[0];
    zorn_reflect_options_t opt = ZORN_REFLECT_DEFAULTS;
    opt.limit = 0;
    const char *empty = "{\"len\":3,\"slots\":4,\"items\":[]}";
    zorn_reflect_page_t page = dump(types, ARENA, a, &opt, empty);
    assert(page.has_total && page.total == 3 && page.truncated);
    opt.offset = 2; opt.limit = SIZE_MAX;
    page = dump(types, ARENA, a, &opt, "{\"len\":3,\"slots\":4,\"items\":[{\"handle\":{\"index\":3,\"gen\":1},\"value\":{\"mode\":\"busy\",\"visible\":true}}]}");
    assert(page.total == 3 && page.truncated);
    opt.offset = SIZE_MAX;
    page = dump(types, ARENA, a, &opt, empty);
    assert(page.total == 3 && page.truncated);
    opt = ZORN_REFLECT_DEFAULTS; opt.depth = 1;
    page = dump(types, STATE, s, &opt, "{\"arenas\":null,\"focus\":null,\"grid\":null}");
    assert(page.truncated);
    page = dump(types, OPTION, &s->focus, NULL, "{\"some\":{\"index\":3,\"gen\":1}}");
    assert(!page.truncated && !page.has_total);
    dump(types, OPTION, &(option_handle){0}, NULL, "null");
    dump(types, GRID, s->grid, NULL, "[[{\"mode\":\"idle\",\"visible\":false},{\"mode\":\"idle\",\"visible\":false}],[{\"mode\":\"idle\",\"visible\":false},{\"mode\":\"idle\",\"visible\":false}]]");
}

static void nested_options(void)
{
    typedef struct { uint8_t tag; option_handle v[2]; } optional_row;
    enum { O_ROW = N_TYPES, HANDLES, WRAPPER, TABLE_SIZE };
    zorn_type_desc_t table[TABLE_SIZE];
    memcpy(table, types, sizeof(types));
    table[O_ROW] = (zorn_type_desc_t){.kind=ZORN_K_OPTION, .elem=HANDLES, .size=sizeof(optional_row),
                                    .payload_offset=offsetof(optional_row, v), .is_copy=1};
    table[HANDLES] = (zorn_type_desc_t){.kind=ZORN_K_ARRAY, .elem=OPTION, .count=2,
                                      .size=sizeof(option_handle[2]), .is_copy=1};
    zorn_field_desc_t field = {"row", O_ROW, 0};
    table[WRAPPER] = (zorn_type_desc_t){.kind=ZORN_K_STRUCT, .fields=&field, .count=1,
                                      .size=sizeof(optional_row), .is_copy=1};
    optional_row row = {1, {{0, {0, 0}}, {1, {23, 9}}}}, copy;
    const void *p;
    uint32_t type;
    zorn_path_error_t e;
    const char *why;
    assert(zorn_reflect_resolve(table, TABLE_SIZE, WRAPPER, &row, "row[1].index", &type, &p, &e));
    assert(type == U32 && p == &row.v[1].value.index);
    assert(!zorn_reflect_resolve(table, TABLE_SIZE, WRAPPER, &row, "row[0].gen", &type, &p, &e));
    assert(!strcmp(e.code, "E_PATH_NONE"));
    assert(zorn_reflect_clone(table, WRAPPER, &row, &copy, NULL)); /* all Copy */
    copy.v[1].tag = 2;
    assert(!zorn_reflect_validate(table, WRAPPER, &copy, &why));
    assert(zorn_reflect_validate(table, WRAPPER, &row, &why));
    dump(table, WRAPPER, &row, NULL, "{\"row\":{\"some\":[null,{\"some\":{\"index\":23,\"gen\":9}}]}}");
}

/* §8.7: all three nonfinite strings, for f32 and f64, at the root and nested. */
static void nonfinite_floats(void)
{
#define SCALAR(K, T, V, text) dump(&(zorn_type_desc_t){.kind=K}, 0, &(T){V}, NULL, text)
    SCALAR(ZORN_K_F64, double, -INFINITY, "\"-Infinity\"");
    SCALAR(ZORN_K_F32, float, -INFINITY, "\"-Infinity\"");
    SCALAR(ZORN_K_F64, double, INFINITY, "\"Infinity\"");
    SCALAR(ZORN_K_F32, float, NAN, "\"NaN\"");
    SCALAR(ZORN_K_F64, double, -NAN, "\"NaN\"");
    SCALAR(ZORN_K_F32, float, -NAN, "\"NaN\"");
    SCALAR(ZORN_K_F64, double, -DBL_MAX, "-1.7976931348623157e+308");
#undef SCALAR
    typedef struct { double neg, pos, nan, zero; float fneg; } floats;
    enum { F64, F32, FLOATS, ROW3, OPT, T_N };
    typedef struct { uint8_t tag; double v; } opt_f64;
    static const zorn_field_desc_t ff[] = {FIELD(floats, neg, F64), FIELD(floats, pos, F64),
                                         FIELD(floats, nan, F64), FIELD(floats, zero, F64),
                                         FIELD(floats, fneg, F32)};
    const zorn_type_desc_t table[T_N] = {
        [F64] = {.kind=ZORN_K_F64, .size=8, .align=8, .is_copy=1},
        [F32] = {.kind=ZORN_K_F32, .size=4, .align=4, .is_copy=1},
        [FLOATS] = {.kind=ZORN_K_STRUCT, .size=sizeof(floats), .align=_Alignof(floats), .count=5,
                    .fields=ff, .is_copy=1},
        [ROW3] = {.kind=ZORN_K_ARRAY, .size=sizeof(double[3]), .elem=F64, .count=3, .is_copy=1},
        [OPT] = {.kind=ZORN_K_OPTION, .size=sizeof(opt_f64), .elem=F64, .is_copy=1,
                 .payload_offset=offsetof(opt_f64, v)},
    };
    floats f = {-INFINITY, INFINITY, NAN, -0.0, -INFINITY};
    zorn_reflect_page_t page = dump(table, FLOATS, &f, NULL,
        "{\"neg\":\"-Infinity\",\"pos\":\"Infinity\",\"nan\":\"NaN\",\"zero\":-0,\"fneg\":\"-Infinity\"}");
    assert(!page.truncated && !page.has_total);
    dump(table, ROW3, (double[3]){-INFINITY, 0.5, INFINITY}, NULL, "[\"-Infinity\",0.5,\"Infinity\"]");
    dump(table, OPT, &(opt_f64){1, -INFINITY}, NULL, "{\"some\":\"-Infinity\"}");
}

/* Appends n arena items {"handle":{"index":i,"gen":1},"value":i} for i in [first, first+n). */
static size_t append_items(char *out, size_t at, size_t cap, uint32_t first, uint32_t n)
{
    for (uint32_t i = first; i < first + n; i++) {
        int k = snprintf(out + at, cap - at, "%s{\"handle\":{\"index\":%u,\"gen\":1},\"value\":%u}",
                         i == first ? "" : ",", (unsigned)i, (unsigned)i);
        assert(k > 0 && (size_t)k < cap - at);
        at += (size_t)k;
    }
    return at;
}

/* §8.7 paging: the reflect.window oracle fixture, default bound 64 and the
 * requested window applied to the first container only. */
static void window_checks(void)
{
    enum { WU32 = N_TYPES, WARENA, WPAIR, WROW5, WOUTER, WT_N };
    typedef struct { zorn_arena_t a[2]; } pair;
    typedef struct { uint32_t row[5]; zorn_arena_t inner; } outer;
    zorn_type_desc_t table[WT_N];
    memcpy(table, types, sizeof(types));
    static const zorn_field_desc_t of[] = {FIELD(outer, row, WROW5), FIELD(outer, inner, WARENA)};
    table[WU32] = (zorn_type_desc_t){.kind=ZORN_K_U32, .size=4, .align=4, .is_copy=1};
    table[WARENA] = (zorn_type_desc_t){.kind=ZORN_K_ARENA, .size=sizeof(zorn_arena_t), .elem=WU32};
    table[WPAIR] = (zorn_type_desc_t){.kind=ZORN_K_ARRAY, .size=sizeof(pair), .elem=WARENA, .count=2};
    table[WROW5] = (zorn_type_desc_t){.kind=ZORN_K_ARRAY, .size=sizeof(uint32_t[5]), .elem=WU32,
                                    .count=5, .is_copy=1};
    table[WOUTER] = (zorn_type_desc_t){.kind=ZORN_K_STRUCT, .size=sizeof(outer), .count=2, .fields=of};
    zorn_domain_t *d = zorn_domain_create(0);
    assert(d);

    /* Oracle fixture: occupied 0/2/7, high 9, cap 16. */
    zorn_arena_t sparse;
    zorn_arena_init_in(&sparse, 4, 4);
    for (uint32_t i = 0; i < 9; i++) {
        zorn_handle_t h;
        uint32_t v = 10 * i;
        assert(zorn_arena_alloc_in(d, &sparse, &v, sizeof(v), &h));
        assert(h.index == i && h.gen == 1);
    }
    static const uint32_t freed[] = {1, 3, 4, 5, 6, 8};
    for (size_t i = 0; i < sizeof(freed)/sizeof(*freed); i++)
        assert(zorn_arena_free_in(&sparse, (zorn_handle_t){freed[i], 1}));
    assert(sparse.len == 3 && sparse.high == 9 && sparse.cap == 16);
    zorn_reflect_options_t opt = ZORN_REFLECT_DEFAULTS;
    opt.offset = 1; opt.limit = 1;
    zorn_reflect_page_t page = dump(table, WARENA, &sparse, &opt,
        "{\"len\":3,\"slots\":9,\"items\":[{\"handle\":{\"index\":2,\"gen\":1},\"value\":20}]}");
    assert(page.has_total && page.total == 3 && page.truncated);
    opt.offset = 2;
    page = dump(table, WARENA, &sparse, &opt,
        "{\"len\":3,\"slots\":9,\"items\":[{\"handle\":{\"index\":7,\"gen\":1},\"value\":70}]}");
    assert(page.has_total && page.total == 3 && page.truncated);
    opt.offset = 0; opt.limit = 0;
    page = dump(table, WARENA, &sparse, &opt, "{\"len\":3,\"slots\":9,\"items\":[]}");
    assert(page.total == 3 && page.truncated);
    opt.offset = 3; opt.limit = 1;
    page = dump(table, WARENA, &sparse, &opt, "{\"len\":3,\"slots\":9,\"items\":[]}");
    assert(page.total == 3 && page.truncated);
    const char *all = "{\"len\":3,\"slots\":9,\"items\":[{\"handle\":{\"index\":0,\"gen\":1},\"value\":0},"
                      "{\"handle\":{\"index\":2,\"gen\":1},\"value\":20},"
                      "{\"handle\":{\"index\":7,\"gen\":1},\"value\":70}]}";
    page = dump(table, WARENA, &sparse, NULL, all);
    assert(page.has_total && page.total == 3 && !page.truncated);

    /* Array neighbors of the same window. */
    uint32_t row[5] = {5, 6, 7, 8, 9};
    opt.offset = 1; opt.limit = 2;
    page = dump(table, WROW5, row, &opt, "[6,7]");
    assert(page.has_total && page.total == 5 && page.truncated);
    opt.offset = 4; opt.limit = 1;
    page = dump(table, WROW5, row, &opt, "[9]");
    assert(page.total == 5 && page.truncated);

    /* Default bound: exactly 64 items fit, the 65th is cut. */
    enum { BIG = 70, TEXT = 8192 };
    zorn_arena_t big;
    zorn_arena_init_in(&big, 4, 4);
    for (uint32_t i = 0; i < BIG; i++) {
        zorn_handle_t h;
        assert(zorn_arena_alloc_in(d, &big, &i, sizeof(i), &h));
    }
    static char expected[TEXT];
    size_t at = (size_t)snprintf(expected, TEXT, "{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, 64);
    snprintf(expected + at, TEXT - at, "]}");
    page = dump(table, WARENA, &big, NULL, expected);
    assert(page.has_total && page.total == BIG && page.truncated);
    opt = ZORN_REFLECT_DEFAULTS;
    page = dump(table, WARENA, &big, &opt, expected);
    assert(page.total == BIG && page.truncated);
    /* The requested limit replaces the default for the first container. */
    opt.limit = 66;
    at = (size_t)snprintf(expected, TEXT, "{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, 66);
    snprintf(expected + at, TEXT - at, "]}");
    page = dump(table, WARENA, &big, &opt, expected);
    assert(page.total == BIG && page.truncated);
    opt.offset = 6; opt.limit = 64;
    at = (size_t)snprintf(expected, TEXT, "{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 6, 64);
    snprintf(expected + at, TEXT - at, "]}");
    page = dump(table, WARENA, &big, &opt, expected);
    assert(page.total == BIG && page.truncated);

    /* First container only: the window selects arenas[1]; arenas[1] itself gets
     * offset 0 and the default bound 64, and total describes the outer array. */
    pair p = {{sparse, big}};
    opt.offset = 1; opt.limit = 1;
    at = (size_t)snprintf(expected, TEXT, "[{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, 64);
    snprintf(expected + at, TEXT - at, "]}]");
    page = dump(table, WPAIR, &p, &opt, expected);
    assert(page.has_total && page.total == 2 && page.truncated);
    /* The sparse arena nested second is not offset by the first container's window. */
    opt.offset = 0; opt.limit = 1;
    p.a[0] = big; p.a[1] = sparse;
    at = (size_t)snprintf(expected, TEXT, "[{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, 64);
    snprintf(expected + at, TEXT - at, "]}]");
    page = dump(table, WPAIR, &p, &opt, expected);
    assert(page.total == 2 && page.truncated);
    opt.offset = 1; opt.limit = 5;
    at = (size_t)snprintf(expected, TEXT, "[%s]", all);
    page = dump(table, WPAIR, &p, &opt, expected);
    assert(page.total == 2 && page.truncated);
    /* Under a struct, the first container in declaration order takes the window
     * (row), the later arena gets the default window and is not cut. */
    outer o;
    memcpy(o.row, row, sizeof(row));
    o.inner = sparse;
    opt.offset = 2; opt.limit = 1;
    at = (size_t)snprintf(expected, TEXT, "{\"row\":[7],\"inner\":%s}", all);
    page = dump(table, WOUTER, &o, &opt, expected);
    assert(page.has_total && page.total == 5 && page.truncated);
    /* A later container beyond the default bound still truncates the page. */
    o.inner = big;
    opt.offset = 0; opt.limit = 5;
    at = (size_t)snprintf(expected, TEXT, "{\"row\":[5,6,7,8,9],\"inner\":{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, 64);
    snprintf(expected + at, TEXT - at, "]}}");
    page = dump(table, WOUTER, &o, &opt, expected);
    assert(page.total == 5 && page.truncated);
    /* Unpaged output lifts the bound for every container. */
    opt = ZORN_REFLECT_UNPAGED;
    at = (size_t)snprintf(expected, TEXT, "{\"row\":[5,6,7,8,9],\"inner\":{\"len\":%d,\"slots\":%d,\"items\":[", BIG, BIG);
    at = append_items(expected, at, TEXT, 0, BIG);
    snprintf(expected + at, TEXT - at, "]}}");
    page = dump(table, WOUTER, &o, &opt, expected);
    assert(page.total == 5 && !page.truncated);

    zorn_arena_destroy_in(d, &sparse);
    zorn_arena_destroy_in(d, &big);
    assert(zorn_domain_bytes(d) == 0 && zorn_domain_count(d) == 0);
    zorn_domain_destroy(d);
}

static void maximum_state_limit(void)
{
    typedef struct { uint8_t a[65], b[65]; } rows;
    const zorn_field_desc_t fields[] = {FIELD(rows, a, 1), FIELD(rows, b, 1)};
    const zorn_type_desc_t table[] = {
        {.kind=ZORN_K_U8, .size=1},
        {.kind=ZORN_K_ARRAY, .elem=0, .count=65, .size=65},
        {.kind=ZORN_K_STRUCT, .fields=fields, .count=2, .size=sizeof(rows)},
    };
    zorn_reflect_options_t opts = ZORN_REFLECT_DEFAULTS;
    opts.limit = SIZE_MAX;
    zorn_reflect_page_t page;
    zorn_json_t j = {0};
    assert(zorn_reflect_write(table, 2, &(rows){0}, &opts, &j, &page));
    assert(page.has_total && page.total == 65 && page.truncated);
    zorn_json_doc_t doc = {0};
    assert(zorn_json_parse(&doc, zorn_json_data(&j), zorn_json_size(&j), NULL));
    for (size_t i = 0; i < 2; i++) {
        const zorn_json_value_t *row = zorn_json_get(&doc, zorn_json_root(&doc), fields[i].name);
        assert(zorn_json_kind(row) == ZORN_JSON_ARRAY);
        size_t n = 0;
        for (const zorn_json_value_t *v = zorn_json_first(row); v; v = zorn_json_next(row, v)) n++;
        assert(n == (i == 0 ? 65u : 64u));
    }
    zorn_json_doc_destroy(&doc);
    zorn_json_destroy(&j);
}

typedef struct {
    const zorn_arena_t *seen[8];
    uint32_t elems[8];
    size_t n, stop_after;
} visit_log;

static bool record_arena(const zorn_arena_t *arena, uint32_t elem, void *user)
{
    visit_log *log = user;
    assert(log->n < 8);
    log->seen[log->n] = arena;
    log->elems[log->n] = elem;
    return ++log->n != log->stop_after;
}

/* §7.7: the visitor reports every arena exactly once, in declaration and index
 * order, with its element type, and never descends into Copy values. */
static void visitor_order(const state *s)
{
    visit_log log = {.n = 0};
    assert(zorn_reflect_walk_arenas(types, STATE, s, record_arena, &log));
    assert(log.n == 2);
    assert(log.seen[0] == &s->arenas[0] && log.seen[1] == &s->arenas[1]);
    assert(log.elems[0] == POINT && log.elems[1] == POINT);

    typedef struct { uint32_t tag; zorn_arena_t pts; } inner;
    typedef struct { zorn_arena_t first; inner in[2]; point grid[2][2]; zorn_arena_t last; } nested;
    enum { VU32 = N_TYPES, VARENA_U32, VINNER, VINNERS, VNESTED, VT_N };
    static const zorn_field_desc_t inf[] = {FIELD(inner, tag, VU32), FIELD(inner, pts, ARENA)};
    static const zorn_field_desc_t nf[] = {FIELD(nested, first, VARENA_U32), FIELD(nested, in, VINNERS),
                                         FIELD(nested, grid, GRID), FIELD(nested, last, VARENA_U32)};
    zorn_type_desc_t table[VT_N];
    memcpy(table, types, sizeof(types));
    table[VU32] = (zorn_type_desc_t){.kind=ZORN_K_U32, .size=4, .align=4, .is_copy=1};
    table[VARENA_U32] = (zorn_type_desc_t){.kind=ZORN_K_ARENA, .size=sizeof(zorn_arena_t), .elem=VU32};
    table[VINNER] = (zorn_type_desc_t){.kind=ZORN_K_STRUCT, .size=sizeof(inner), .count=2, .fields=inf};
    table[VINNERS] = (zorn_type_desc_t){.kind=ZORN_K_ARRAY, .size=sizeof(inner[2]), .elem=VINNER, .count=2};
    table[VNESTED] = (zorn_type_desc_t){.kind=ZORN_K_STRUCT, .size=sizeof(nested), .count=4, .fields=nf};
    nested v;
    memset(&v, 0, sizeof(v));
    zorn_arena_init_in(&v.first, 4, 4);
    zorn_arena_init_in(&v.in[0].pts, sizeof(point), _Alignof(point));
    zorn_arena_init_in(&v.in[1].pts, sizeof(point), _Alignof(point));
    zorn_arena_init_in(&v.last, 4, 4);
    const zorn_arena_t *order[] = {&v.first, &v.in[0].pts, &v.in[1].pts, &v.last};
    const uint32_t elems[] = {VU32, POINT, POINT, VU32};
    for (int pass = 0; pass < 2; pass++) {
        log = (visit_log){.n = 0};
        assert(zorn_reflect_walk_arenas(table, VNESTED, &v, record_arena, &log));
        assert(log.n == 4);
        for (size_t i = 0; i < 4; i++)
            assert(log.seen[i] == order[i] && log.elems[i] == elems[i]);
    }
    /* A visitor that refuses stops the walk at once. */
    log = (visit_log){.n = 0, .stop_after = 2};
    assert(!zorn_reflect_walk_arenas(table, VNESTED, &v, record_arena, &log));
    assert(log.n == 2 && log.seen[1] == order[1]);
    /* Copy-only values report nothing. */
    log = (visit_log){.n = 0};
    assert(zorn_reflect_walk_arenas(table, GRID, s->grid, record_arena, &log) && log.n == 0);
}

static bool keep_buffers(const zorn_arena_t *arena, uint32_t elem, void *user)
{
    (void)elem;
    zorn_domain_keep_block(user, arena->slots, false);
    zorn_domain_keep_block(user, arena->gens, false);
    return true;
}

/* §7.7: a clone is charged to its own domain; reclaiming with the visitor keeps
 * exactly its buffers, and releasing the domain leaves the source intact. */
static void clone_domain_release(const state *s, const zorn_domain_t *source_domain)
{
    size_t source_bytes = zorn_domain_bytes(source_domain);
    size_t source_count = zorn_domain_count(source_domain);
    zorn_domain_t *d = zorn_domain_create(0);
    assert(d);
    state copy;
    assert(zorn_reflect_clone(types, STATE, s, &copy, d));
    size_t clone_bytes = 0;
    for (size_t i = 0; i < 2; i++)
        clone_bytes += (size_t)s->arenas[i].cap * (s->arenas[i].stride + sizeof(uint32_t));
    assert(zorn_domain_count(d) == 4 && zorn_domain_bytes(d) == clone_bytes);
    validate_state(&copy, true);

    /* An abandoned allocation is reclaimed; the clone's referenced buffers stay. */
    void *stray = zorn_domain_alloc(d, 100, 8);
    assert(stray && zorn_domain_count(d) == 5);
    assert(zorn_reflect_walk_arenas(types, STATE, &copy, keep_buffers, d));
    assert(zorn_domain_release_unkept(d) == 1);
    assert(zorn_domain_count(d) == 4 && zorn_domain_bytes(d) == clone_bytes);
    validate_state(&copy, true);

    /* Releasing everything brings the tally to zero without touching the source. */
    assert(zorn_domain_release_unkept(d) == 4);
    assert(zorn_domain_count(d) == 0 && zorn_domain_bytes(d) == 0);
    zorn_domain_destroy(d);
    assert(zorn_domain_bytes(source_domain) == source_bytes);
    assert(zorn_domain_count(source_domain) == source_count);
    validate_state((state *)s, true);

    /* Destroying a populated clone domain directly also frees it (ASan-checked). */
    d = zorn_domain_create(0);
    assert(d && zorn_reflect_clone(types, STATE, s, &copy, d));
    assert(zorn_domain_count(d) == 4);
    zorn_domain_destroy(d);

    /* A clone that fails part-way leaves a domain that is still destroyable. */
    d = zorn_domain_create(clone_bytes - 1);
    assert(d && !zorn_reflect_clone(types, STATE, s, &copy, d));
    assert(zorn_domain_bytes(d) < clone_bytes);
    zorn_domain_destroy(d);
    validate_state((state *)s, true);
}

/* ---- Payload enums (DESIGN.md §10.6.3) ---------------------------------------- */

/* enum ParseResult { Ok(i64), Err(usize) }, enum Jobs { Empty, Queue(Arena<u32>) },
 * enum Flag { Clear, Set(bool) }, as generated C declares them. */
typedef struct { uint32_t tag; union { int64_t v0; uint64_t v1; } payload; } parse_result;
typedef struct { uint32_t tag; union { zorn_arena_t v1; } payload; } jobs;
typedef struct { uint32_t tag; union { uint8_t v1; } payload; } flag;
typedef struct { parse_result r; jobs q; flag f; } pe_root;
_Static_assert(sizeof(parse_result) == 16 && offsetof(parse_result, payload) == 8, "ParseResult");
_Static_assert(sizeof(jobs) == 48 && offsetof(jobs, payload) == 8, "Jobs");
_Static_assert(sizeof(flag) == 8 && offsetof(flag, payload) == 4, "Flag");
enum { PE_I64, PE_USIZE, PE_U32, PE_BOOL, PE_ARENA, PE_PARSE, PE_JOBS, PE_FLAG, PE_ROOT,
       PE_JOBS2, PE_N };
static const char *const parse_names[] = {"Ok", "Err"};
static const char *const jobs_names[] = {"Empty", "Queue"};
static const char *const flag_names[] = {"Clear", "Set"};
static const zorn_field_desc_t parse_variants[] = {{"Ok", PE_I64, 8}, {"Err", PE_USIZE, 8}};
static const zorn_field_desc_t jobs_variants[] = {{"Empty", UINT32_MAX, 8}, {"Queue", PE_ARENA, 8}};
static const zorn_field_desc_t flag_variants[] = {{"Clear", UINT32_MAX, 4}, {"Set", PE_BOOL, 4}};
static const zorn_field_desc_t pe_root_fields[] = {FIELD(pe_root, r, PE_PARSE), FIELD(pe_root, q, PE_JOBS),
                                                 FIELD(pe_root, f, PE_FLAG)};
static const zorn_type_desc_t pe_types[PE_N] = {
    [PE_I64] = {.kind=ZORN_K_I64, .size=8, .align=8, .is_copy=1},
    [PE_USIZE] = {.kind=ZORN_K_USIZE, .size=8, .align=8, .is_copy=1},
    [PE_U32] = {.kind=ZORN_K_U32, .size=4, .align=4, .is_copy=1},
    [PE_BOOL] = {.kind=ZORN_K_BOOL, .size=1, .align=1, .is_copy=1},
    [PE_ARENA] = {.kind=ZORN_K_ARENA, .size=sizeof(zorn_arena_t), .align=8, .elem=PE_U32},
    [PE_PARSE] = {.kind=ZORN_K_PAYLOAD_ENUM, .size=16, .align=8, .is_copy=1, .count=2,
                  .payload_offset=8, .fields=parse_variants, .variants=parse_names},
    [PE_JOBS] = {.kind=ZORN_K_PAYLOAD_ENUM, .size=48, .align=8, .count=2,
                 .payload_offset=8, .fields=jobs_variants, .variants=jobs_names},
    [PE_FLAG] = {.kind=ZORN_K_PAYLOAD_ENUM, .size=8, .align=4, .is_copy=1, .count=2,
                 .payload_offset=4, .fields=flag_variants, .variants=flag_names},
    [PE_ROOT] = {.kind=ZORN_K_STRUCT, .size=sizeof(pe_root), .align=8, .count=3, .fields=pe_root_fields},
    [PE_JOBS2] = {.kind=ZORN_K_ARRAY, .size=sizeof(jobs[2]), .align=8, .elem=PE_JOBS, .count=2},
};

static const char *pe_reason(const void *value, uint32_t type)
{
    const char *why = NULL;
    (void)zorn_reflect_validate(pe_types, type, value, &why);
    return why;
}

static zorn_path_error_t pe_lookup(const pe_root *s, const char *path, uint32_t wanted, const void *addr)
{
    uint32_t type;
    const void *p;
    zorn_path_error_t e;
    assert(zorn_reflect_resolve(pe_types, PE_N, PE_ROOT, s, path, &type, &p, &e) == (addr != NULL));
    if (addr) assert(p == addr && type == wanted);
    else assert(e.reason && e.segment && !strcmp(e.code, "E_PATH_INVALID"));
    return e;
}

/* Fills the root with garbage, then Ok(-5), Queue([10, freed, 30]), Set(true). */
static void pe_build(zorn_domain_t *d, pe_root *s)
{
    memset(s, 0xA5, sizeof(*s));
    s->r.tag = 0;
    s->r.payload.v0 = -5;
    s->q.tag = 1;
    zorn_arena_t *a = &s->q.payload.v1;
    zorn_arena_init_in(a, 4, 4);
    zorn_handle_t h[3];
    for (uint32_t i = 0; i < 3; i++) {
        uint32_t v = 10 * (i + 1);
        assert(zorn_arena_alloc_in(d, a, &v, sizeof(v), &h[i]));
    }
    assert(zorn_arena_free_in(a, h[1]));
    s->f.tag = 1;
    s->f.payload.v1 = 1;
}

static void payload_enums(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    assert(d);
    pe_root s;
    pe_build(d, &s);
    const char *full = "{\"r\":{\"Ok\":-5},\"q\":{\"Queue\":{\"len\":2,\"slots\":3,\"items\":["
                       "{\"handle\":{\"index\":0,\"gen\":1},\"value\":10},"
                       "{\"handle\":{\"index\":2,\"gen\":1},\"value\":30}]}},\"f\":{\"Set\":true}}";
    zorn_reflect_page_t page = dump(pe_types, PE_ROOT, &s, NULL, full);
    assert(!page.truncated);
    dump(pe_types, PE_PARSE, &(parse_result){1, {.v1 = 7}}, NULL, "{\"Err\":7}");

    /* Depth: a payload variant is cut like Some; a unit variant is a leaf. */
    zorn_reflect_options_t opt = ZORN_REFLECT_DEFAULTS;
    opt.depth = 1;
    page = dump(pe_types, PE_ROOT, &s, &opt, "{\"r\":null,\"q\":null,\"f\":null}");
    assert(page.truncated);
    opt.depth = 0;
    page = dump(pe_types, PE_PARSE, &s.r, &opt, "null");
    assert(page.truncated);
    flag clear;
    memset(&clear, 0xA5, sizeof(clear));
    clear.tag = 0;
    page = dump(pe_types, PE_FLAG, &clear, &opt, "\"Clear\"");
    assert(!page.truncated);
    opt.depth = 2;
    page = dump(pe_types, PE_ROOT, &s, &opt, "{\"r\":{\"Ok\":-5},\"q\":{\"Queue\":null},\"f\":{\"Set\":true}}");
    assert(page.truncated);

    /* Paths descend only into the active payload. */
    pe_lookup(&s, "r.Ok", PE_I64, &s.r.payload.v0);
    pe_lookup(&s, "q.Queue", PE_ARENA, &s.q.payload.v1);
    pe_lookup(&s, "q.Queue[2]", PE_U32, zorn_arena_slot(&s.q.payload.v1, 2));
    pe_lookup(&s, "f.Set", PE_BOOL, &s.f.payload.v1);
    zorn_path_error_t e = pe_lookup(&s, "r.Err", 0, NULL);
    assert(!strcmp(e.reason, "inactive variant") && e.segment_len == 3 && !strncmp(e.segment, "Err", 3));
    assert(!strcmp(pe_lookup(&s, "q.Empty", 0, NULL).reason, "inactive variant"));
    e = pe_lookup(&s, "r.Maybe", 0, NULL);
    assert(!strcmp(e.reason, "unknown variant") && e.fields == parse_variants && e.field_count == 2);
    assert(!strcmp(pe_lookup(&s, "r.Ok.x", 0, NULL).reason, "value has no fields"));
    assert(!strcmp(pe_lookup(&s, "r[0]", 0, NULL).reason, "value is not indexable"));
    pe_lookup(&s, "r", PE_PARSE, &s.r);

    /* Validation reads the tag and the active payload only. */
    assert(!pe_reason(&s, PE_ROOT));
    s.f.payload.v1 = 2;
    assert(!strcmp(pe_reason(&s, PE_ROOT), "invalid bool"));
    s.f.tag = 0; /* the same byte is now an inactive payload */
    assert(!pe_reason(&s, PE_ROOT));
    s.f.tag = 2;
    assert(!strcmp(pe_reason(&s, PE_ROOT), "invalid enum discriminant"));
    s.f.tag = 1;
    s.f.payload.v1 = 1;
    s.r.tag = UINT32_MAX;
    assert(!strcmp(pe_reason(&s, PE_ROOT), "invalid enum discriminant"));
    zorn_json_t j = {0};
    assert(!zorn_reflect_write(pe_types, PE_ROOT, &s, NULL, &j, &page));
    zorn_json_destroy(&j);
    opt.depth = 0;
    assert(!zorn_reflect_write(pe_types, PE_PARSE, &s.r, &opt, &j, &page));
    zorn_json_destroy(&j);
    uint32_t type;
    const void *p;
    assert(!zorn_reflect_resolve(pe_types, PE_N, PE_ROOT, &s, "r.Ok", &type, &p, &e));
    assert(!strcmp(e.reason, "invalid enum discriminant"));
    s.r.tag = 0;
    s.q.payload.v1.len = 7;
    assert(!strcmp(pe_reason(&s, PE_ROOT), "invalid counts"));
    s.q.payload.v1.len = 2;

    /* walk_arenas visits the active arena only. */
    visit_log log = {.n = 0};
    assert(zorn_reflect_walk_arenas(pe_types, PE_ROOT, &s, record_arena, &log));
    assert(log.n == 1 && log.seen[0] == &s.q.payload.v1 && log.elems[0] == PE_U32);
    jobs two[2];
    memset(two, 0x5A, sizeof(two)); /* garbage arena bits in the inactive payload */
    two[0].tag = 0;
    two[1] = s.q;
    log = (visit_log){.n = 0};
    assert(zorn_reflect_walk_arenas(pe_types, PE_JOBS2, two, record_arena, &log));
    assert(log.n == 1 && log.seen[0] == &two[1].payload.v1);
    /* An invalid tag fails the walk but still visits the remaining arenas. */
    two[0].tag = 2;
    log = (visit_log){.n = 0};
    assert(!zorn_reflect_walk_arenas(pe_types, PE_JOBS2, two, record_arena, &log));
    assert(log.n == 1 && log.seen[0] == &two[1].payload.v1);

    /* Clone deep-copies an owned payload and copies a Copy payload. */
    zorn_domain_t *d2 = zorn_domain_create(0);
    assert(d2);
    pe_root copy;
    assert(zorn_reflect_clone(pe_types, PE_ROOT, &s, &copy, d2));
    assert(zorn_domain_count(d2) == 2);
    const zorn_arena_t *src = &s.q.payload.v1, *dst = &copy.q.payload.v1;
    assert(dst->slots != src->slots && dst->gens != src->gens);
    assert(!pe_reason(&copy, PE_ROOT) && copy.r.payload.v0 == -5 && copy.f.payload.v1 == 1);
    dump(pe_types, PE_ROOT, &copy, NULL, full);
    *(uint32_t *)zorn_arena_slot(&copy.q.payload.v1, 0) = 99;
    assert(*(const uint32_t *)zorn_arena_slot(src, 0) == 10);
    /* A unit variant clones without touching its garbage payload bytes. */
    jobs empty, empty_copy;
    memcpy(&empty, &two[0], sizeof(empty));
    empty.tag = 0;
    assert(zorn_reflect_clone(pe_types, PE_JOBS, &empty, &empty_copy, d2));
    assert(zorn_domain_count(d2) == 2 && empty_copy.tag == 0);
    dump(pe_types, PE_JOBS, &empty_copy, NULL, "\"Empty\"");
    empty.tag = 9;
    assert(!zorn_reflect_clone(pe_types, PE_JOBS, &empty, &empty_copy, d2));
    zorn_domain_destroy(d2);

    /* Load-time type-table checks. */
    uint32_t index = 99;
    assert(!zorn_reflect_types_problem(pe_types, PE_N, &index) && index == 0);
    assert(!zorn_reflect_types_problem(NULL, 0, &index));
    assert(!strcmp(zorn_reflect_types_problem(NULL, 1, &index), "missing type table"));
    zorn_type_desc_t bad[PE_N];
    zorn_field_desc_t vf[2];
#define BAD_TYPES(edit, reason, at) do { \
        memcpy(bad, pe_types, sizeof(bad)); \
        memcpy(vf, jobs_variants, sizeof(vf)); \
        bad[PE_JOBS].fields = vf; \
        edit; \
        const char *why = zorn_reflect_types_problem(bad, PE_N, &index); \
        assert(why && !strcmp(why, reason) && index == (at)); \
    } while (0)
    BAD_TYPES(bad[PE_U32].kind = 0, "unknown type kind", PE_U32);
    BAD_TYPES(bad[PE_U32].kind = ZORN_K_STRING + 1, "unknown type kind", PE_U32);
    BAD_TYPES(vf[1].type = PE_N, "payload enum variant has an unknown payload type", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].count = 0, "payload enum has no variant table", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].variants = NULL, "payload enum has no variant table", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].fields = NULL, "payload enum has no variant table", PE_JOBS);
    BAD_TYPES(vf[1].type = UINT32_MAX, "payload enum has no payload variant", PE_JOBS);
    BAD_TYPES(vf[1].offset = 16, "payload enum variant is not at the payload offset", PE_JOBS);
    BAD_TYPES(vf[0].offset = 0, "payload enum variant is not at the payload offset", PE_JOBS);
    BAD_TYPES(vf[0].name = "Idle", "payload enum variant names disagree", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].payload_offset = 0; vf[1].offset = 0,
              "payload enum has an invalid payload offset", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].payload_offset = 4; vf[0].offset = vf[1].offset = 4,
              "payload enum variant payload does not fit", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].size = 40, "payload enum variant payload does not fit", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].align = 2, "payload enum has an invalid alignment", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].align = 12, "payload enum has an invalid alignment", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].is_copy = 1, "payload enum is marked Copy with an Owned payload", PE_JOBS);
    BAD_TYPES(bad[PE_FLAG].is_copy = 0, "payload enum Copy flag disagrees with its variants", PE_FLAG);
    BAD_TYPES(bad[PE_JOBS].align = 4, "payload enum layout disagrees with its variants", PE_JOBS);
    BAD_TYPES(bad[PE_JOBS].size += 8, "payload enum layout disagrees with its variants", PE_JOBS);
    BAD_TYPES(vf[1].type = PE_JOBS, "payload enum variant payload does not fit", PE_JOBS);
#undef BAD_TYPES

    zorn_arena_destroy_in(d, &s.q.payload.v1);
    assert(zorn_domain_count(d) == 0);
    zorn_domain_destroy(d);
}

typedef struct { zorn_seq_t items; } seq_root;
enum { SQ_BYTES, SQ_ITEMS, SQ_ROOT, SQ_N };
static const zorn_field_desc_t seq_fields[] = { FIELD(seq_root, items, SQ_ITEMS) };
static const zorn_type_desc_t seq_types[SQ_N] = {
    [SQ_BYTES] = {.kind=ZORN_K_BYTES, .size=sizeof(zorn_bytes_t), .align=_Alignof(zorn_bytes_t)},
    [SQ_ITEMS] = {.kind=ZORN_K_SEQ, .size=sizeof(zorn_seq_t), .align=_Alignof(zorn_seq_t), .elem=SQ_BYTES},
    [SQ_ROOT] = {.kind=ZORN_K_STRUCT, .size=sizeof(seq_root), .align=_Alignof(seq_root),
                .count=1, .fields=seq_fields},
};

static bool keep_seq_storage(const zorn_bytes_t *buffer, void *domain)
{
    zorn_domain_keep_block(domain, buffer->data, true);
    return true;
}

static void sequences(void)
{
    uint32_t type;
    assert(!zorn_reflect_types_problem(seq_types, SQ_N, &type));
    zorn_type_desc_t bad[SQ_N];
    memcpy(bad, seq_types, sizeof(bad));
    bad[SQ_BYTES].is_copy = 1;
    assert(zorn_reflect_types_problem(bad, SQ_N, &type) && type == SQ_BYTES);
    bad[SQ_BYTES] = seq_types[SQ_BYTES];
    bad[SQ_ITEMS].elem = SQ_N;
    assert(zorn_reflect_types_problem(bad, SQ_N, &type) && type == SQ_ITEMS);
    bad[SQ_ITEMS].elem = SQ_ROOT;
    const char *why = zorn_reflect_types_problem(bad, SQ_N, &type);
    assert(why && !strcmp(why, "cyclic type layout"));
    bad[SQ_ITEMS].elem = SQ_BYTES;
    bad[SQ_BYTES] = (zorn_type_desc_t){.kind=ZORN_K_HANDLE, .size=sizeof(zorn_handle_t),
                                     .align=_Alignof(zorn_handle_t), .is_copy=1, .elem=SQ_ROOT};
    assert(!zorn_reflect_types_problem(bad, SQ_N, &type)); /* Referent is not a layout edge. */
    bad[SQ_ITEMS].is_copy = 1;
    assert(zorn_reflect_types_problem(bad, SQ_N, &type) && type == SQ_ITEMS);

    zorn_domain_t *d = zorn_domain_create(0), *c = zorn_domain_create(0);
    assert(d && c);
    seq_root src = {0}, copy;
    for (uint8_t v = 1; v <= 3; v++) {
        zorn_bytes_t *slot = zorn_seq_append_in(d, &src.items, sizeof(*slot));
        assert(slot && zorn_bytes_reserve_exact_in(d, slot, 1));
        slot->len = 1;
        slot->data[0] = v;
    }
    const zorn_reflect_options_t page_opts = {.offset=1, .limit=1, .depth=SIZE_MAX};
    zorn_reflect_page_t page = dump(seq_types, SQ_ROOT, &src, &page_opts,
                                 "{\"items\":[{\"len\":1,\"hex\":\"02\"}]}");
    assert(page.truncated && page.has_total && page.total == 3);
    const void *value;
    zorn_path_error_t e;
    assert(zorn_reflect_resolve(seq_types, SQ_N, SQ_ROOT, &src, "items[2]", &type, &value, &e));
    assert(type == SQ_BYTES && ((const zorn_bytes_t *)value)->data[0] == 3);
    assert(!zorn_reflect_resolve(seq_types, SQ_N, SQ_ROOT, &src, "items[3]", &type, &value, &e));
    assert(e.bound == 3 && !strcmp(e.reason, "sequence index out of range"));
    seq_root corrupt = src;
    corrupt.items.len = corrupt.items.cap + 1;
    assert(!zorn_reflect_validate(seq_types, SQ_ROOT, &corrupt, &why));
    corrupt = src;
    ++corrupt.items.data;
    assert(!zorn_reflect_validate(seq_types, SQ_ROOT, &corrupt, &why));

    assert(zorn_reflect_clone(seq_types, SQ_ROOT, &src, &copy, c));
    assert(copy.items.data != src.items.data && copy.items.cap == 3);
    ((zorn_bytes_t *)copy.items.data)[0].data[0] = 9;
    zorn_domain_destroy(c);
    zorn_bytes_t removed;
    assert(zorn_seq_remove_in(&src.items, 1, sizeof(removed), &removed) && removed.data[0] == 2);
    assert(zorn_reflect_walk_owned(seq_types, SQ_ROOT, &src, NULL, keep_seq_storage, d));
    assert(zorn_domain_release_unkept(d) == 1 && zorn_domain_count(d) == 3);
    dump(seq_types, SQ_ROOT, &src, NULL, "{\"items\":[{\"len\":1,\"hex\":\"01\"},{\"len\":1,\"hex\":\"03\"}]}");
    zorn_domain_destroy(d);
}

static void type_graph_validation(void)
{
    /* Cycle and Copy-contains-Owned checks must run even without PayloadEnum or Seq. */
    uint32_t idx = 0;
    static const zorn_field_desc_t cycle_fields[] = {{"self", 0, 0}};
    static const zorn_type_desc_t cyclic_struct[] = {
        [0] = {.kind = ZORN_K_STRUCT, .size = 8, .align = 8, .is_copy = 0, .count = 1, .fields = cycle_fields},
    };
    const char *why = zorn_reflect_types_problem(cyclic_struct, 1, &idx);
    assert(why && !strcmp(why, "cyclic type layout") && idx == 0);

    static const zorn_field_desc_t owned_in_copy_fields[] = {{"buf", 0, 0}};
    static const zorn_type_desc_t owned_in_copy[] = {
        [0] = {.kind = ZORN_K_BYTES, .size = sizeof(zorn_bytes_t), .align = _Alignof(zorn_bytes_t), .is_copy = 0},
        [1] = {.kind = ZORN_K_STRUCT, .size = sizeof(zorn_bytes_t), .align = _Alignof(zorn_bytes_t),
               .is_copy = 1, .count = 1, .fields = owned_in_copy_fields},
    };
    why = zorn_reflect_types_problem(owned_in_copy, 2, &idx);
    assert(why && !strcmp(why, "Copy-only layout contains an Owned element") && idx == 1);
}

int main(void)
{
    nested_options();
    primitives();
    payload_enums();
    sequences();
    type_graph_validation();
    state s = {0}, copy;
    zorn_domain_t *d = zorn_domain_create(0), *d2 = zorn_domain_create(0);
    assert(d && d2);
    zorn_handle_t h[4];
    point pt = {1, 1};
    for (size_t i = 0; i < 2; i++) {
        zorn_arena_init_in(&s.arenas[i], sizeof(pt), _Alignof(point));
        for (size_t k = 0; k < 4; k++)
            assert(zorn_arena_alloc_in(d, &s.arenas[i], &pt, sizeof(pt), &h[k]));
        assert(zorn_arena_free_in(&s.arenas[i], h[1]));
    }
    s.focus = (option_handle){1, h[3]};
    paths(&s);
    corruptions(&s);
    page_checks(&s);
    nonfinite_floats();
    window_checks();
    maximum_state_limit();
    visitor_order(&s);
    clone_domain_release(&s, d);
    assert(zorn_reflect_clone(types, STATE, &s, &copy, d2));
    assert(zorn_domain_count(d2) == 4);
    for (size_t i = 0; i < 2; i++) {
        assert(copy.arenas[i].gens != s.arenas[i].gens && copy.arenas[i].slots != s.arenas[i].slots);
        ((point *)zorn_arena_slot(&copy.arenas[i], 0))->mode = 0;
        assert(((point *)zorn_arena_slot(&s.arenas[i], 0))->mode == 1);
        zorn_handle_t x, y;
        assert(zorn_arena_alloc_in(d2, &copy.arenas[i], &pt, sizeof(pt), &x));
        assert(!zorn_arena_live(&s.arenas[i], x));
        assert(zorn_arena_alloc_in(d, &s.arenas[i], &pt, sizeof(pt), &y));
        assert(x.index == 1 && x.gen == 3 && x.index == y.index && x.gen == y.gen);
    }
    validate_state(&copy, true);
    zorn_domain_t *small = zorn_domain_create(zorn_domain_bytes(d) - 1);
    state failed;
    assert(small && !zorn_reflect_clone(types, STATE, &s, &failed, small));
    zorn_domain_destroy(small);
    validate_state(&s, true);
    zorn_domain_destroy(d2);
    zorn_domain_destroy(d);
    return 0;
}
