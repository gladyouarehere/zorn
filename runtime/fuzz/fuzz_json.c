#define _XOPEN_SOURCE 700
/* libFuzzer target: the JSON parser and writer (include/zorn_json.h).
 *
 * Asserts only what the API promises:
 *   - zorn_json_parse and zorn_json_parse_artifact agree on inputs within
 *     ZORN_JSON_MAX_INPUT; a failure leaves the document unchanged and reports
 *     an offset no larger than the input length;
 *   - a parsed document can be walked completely through the accessors, and
 *     zorn_json_get_n returns the first member with a given name;
 *   - writing the document back through zorn_json_t yields JSON that parses to a
 *     structurally equal document: same kinds, strings and keys byte for byte,
 *     integers exactly, and binary64 values bit for bit (the writer prints the
 *     shortest round-tripping form, which may read back as an integer);
 *   - the writer turns any byte string into a JSON string (repairing
 *     ill-formed UTF-8) and any binary64 into a value that reads back exactly. */
#include "zorn_json.h"
#include "zorn_rt.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size);

#define REQUIRE(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: fuzz_json invariant failed: %s\n", __FILE__, __LINE__, #cond); \
        abort(); \
    } \
} while (0)

/* Visits every value and every accessor; returns the number of values. */
static size_t walk(const zorn_json_doc_t *doc, const zorn_json_value_t *v, unsigned depth)
{
    REQUIRE(depth <= ZORN_JSON_MAX_DEPTH);
    size_t count = 1, len = 0;
    bool b;
    int64_t i;
    uint64_t u;
    double f;
    zorn_json_kind_t kind = zorn_json_kind(v);
    REQUIRE(kind > ZORN_JSON_INVALID && kind <= ZORN_JSON_OBJECT);
    REQUIRE(zorn_json_get_bool(v, &b) == (kind == ZORN_JSON_BOOL));
    REQUIRE(zorn_json_get_i64(v, &i) == (kind == ZORN_JSON_I64));
    if (zorn_json_get_u64(v, &u)) REQUIRE(kind == ZORN_JSON_U64 || (kind == ZORN_JSON_I64 && i >= 0));
    REQUIRE(zorn_json_get_f64(v, &f) == (kind == ZORN_JSON_I64 || kind == ZORN_JSON_U64 || kind == ZORN_JSON_F64));
    if (kind == ZORN_JSON_F64) REQUIRE(isfinite(f));
    const char *s = zorn_json_get_string(doc, v, &len);
    REQUIRE((s != NULL) == (kind == ZORN_JSON_STRING));
    if (s) REQUIRE(s[len] == '\0' && zorn_utf8_valid_prefix(NULL, (const uint8_t *)s, len, 0) == len);
    if (kind != ZORN_JSON_ARRAY && kind != ZORN_JSON_OBJECT) {
        REQUIRE(zorn_json_first(v) == NULL);
        return count;
    }
    for (const zorn_json_value_t *c = zorn_json_first(v); c; c = zorn_json_next(v, c)) {
        size_t klen = 0;
        const char *key = zorn_json_get_key(doc, c, &klen);
        if (kind == ZORN_JSON_OBJECT) {
            REQUIRE(key != NULL && key[klen] == '\0');
            REQUIRE(zorn_utf8_valid_prefix(NULL, (const uint8_t *)key, klen, 0) == klen);
            /* The first member with this name. */
            const zorn_json_value_t *first = zorn_json_get_n(doc, v, key, klen);
            REQUIRE(first != NULL);
            for (const zorn_json_value_t *e = zorn_json_first(v); e != first; e = zorn_json_next(v, e)) {
                size_t elen = 0;
                const char *ekey = zorn_json_get_key(doc, e, &elen);
                REQUIRE(!(elen == klen && memcmp(ekey, key, klen) == 0));
            }
            if (!memchr(key, '\0', klen)) REQUIRE(zorn_json_get(doc, v, key) == first);
        } else {
            REQUIRE(zorn_json_get_n(doc, v, "", 0) == NULL);
        }
        count += walk(doc, c, depth + 1);
    }
    return count;
}

static bool write_value(zorn_json_t *w, const zorn_json_doc_t *doc, const zorn_json_value_t *v)
{
    size_t len = 0;
    const char *s;
    bool b;
    int64_t i;
    uint64_t u;
    double f;
    switch (zorn_json_kind(v)) {
    case ZORN_JSON_NULL: return zorn_json_null(w);
    case ZORN_JSON_BOOL: return zorn_json_get_bool(v, &b) && zorn_json_bool(w, b);
    case ZORN_JSON_I64: return zorn_json_get_i64(v, &i) && zorn_json_i64(w, i);
    case ZORN_JSON_U64: return zorn_json_get_u64(v, &u) && zorn_json_u64(w, u);
    case ZORN_JSON_F64: return zorn_json_get_f64(v, &f) && zorn_json_f64(w, f);
    case ZORN_JSON_STRING:
        s = zorn_json_get_string(doc, v, &len);
        return zorn_json_string_n(w, s, len);
    case ZORN_JSON_ARRAY:
        if (!zorn_json_array_begin(w)) return false;
        for (const zorn_json_value_t *c = zorn_json_first(v); c; c = zorn_json_next(v, c))
            if (!write_value(w, doc, c)) return false;
        return zorn_json_array_end(w);
    case ZORN_JSON_OBJECT:
        if (!zorn_json_object_begin(w)) return false;
        for (const zorn_json_value_t *c = zorn_json_first(v); c; c = zorn_json_next(v, c)) {
            s = zorn_json_get_key(doc, c, &len);
            if (!zorn_json_key_n(w, s, len) || !write_value(w, doc, c)) return false;
        }
        return zorn_json_object_end(w);
    default: return false;
    }
}

static bool is_number(zorn_json_kind_t k) { return k == ZORN_JSON_I64 || k == ZORN_JSON_U64 || k == ZORN_JSON_F64; }

static void require_equal(const zorn_json_doc_t *da, const zorn_json_value_t *a,
                          const zorn_json_doc_t *db, const zorn_json_value_t *b)
{
    zorn_json_kind_t ka = zorn_json_kind(a), kb = zorn_json_kind(b);
    if (ka == ZORN_JSON_F64) {
        /* The shortest round-tripping text may read back as an integer of the same value. */
        double x, y;
        REQUIRE(is_number(kb) && zorn_json_get_f64(a, &x) && zorn_json_get_f64(b, &y));
        REQUIRE(memcmp(&x, &y, sizeof(x)) == 0);
        return;
    }
    REQUIRE(ka == kb);
    size_t la = 0, lb = 0;
    const char *sa, *sb;
    bool ba, bb;
    int64_t ia, ib;
    uint64_t ua, ub;
    switch (ka) {
    case ZORN_JSON_BOOL:
        REQUIRE(zorn_json_get_bool(a, &ba) && zorn_json_get_bool(b, &bb) && ba == bb);
        break;
    case ZORN_JSON_I64:
        REQUIRE(zorn_json_get_i64(a, &ia) && zorn_json_get_i64(b, &ib) && ia == ib);
        break;
    case ZORN_JSON_U64:
        REQUIRE(zorn_json_get_u64(a, &ua) && zorn_json_get_u64(b, &ub) && ua == ub);
        break;
    case ZORN_JSON_STRING:
        sa = zorn_json_get_string(da, a, &la);
        sb = zorn_json_get_string(db, b, &lb);
        REQUIRE(la == lb && memcmp(sa, sb, la) == 0);
        break;
    case ZORN_JSON_ARRAY:
    case ZORN_JSON_OBJECT: {
        const zorn_json_value_t *ca = zorn_json_first(a), *cb = zorn_json_first(b);
        for (; ca && cb; ca = zorn_json_next(a, ca), cb = zorn_json_next(b, cb)) {
            if (ka == ZORN_JSON_OBJECT) {
                sa = zorn_json_get_key(da, ca, &la);
                sb = zorn_json_get_key(db, cb, &lb);
                REQUIRE(la == lb && memcmp(sa, sb, la) == 0);
            }
            require_equal(da, ca, db, cb);
        }
        REQUIRE(!ca && !cb);
        break;
    }
    default:
        break;
    }
}

/* Parse, walk, write back, parse again and compare. */
static void round_trip(const zorn_json_doc_t *doc)
{
    const zorn_json_value_t *root = zorn_json_root(doc);
    REQUIRE(root != NULL);
    (void)walk(doc, root, 0);
    zorn_json_t w = {0};
    REQUIRE(write_value(&w, doc, root));
    const char *text = zorn_json_data(&w);
    REQUIRE(text != NULL && strlen(text) == zorn_json_size(&w));
    zorn_json_doc_t again = {0};
    zorn_json_error_t err;
    /* Integer spellings of exponents may make the text longer than the input. */
    REQUIRE(zorn_json_parse_artifact(&again, text, zorn_json_size(&w), &err));
    require_equal(doc, root, &again, zorn_json_root(&again));
    zorn_json_doc_destroy(&again);
    zorn_json_destroy(&w);
}

/* The writer quotes any bytes; well-formed UTF-8 survives exactly. */
static void write_bytes(const uint8_t *data, size_t size)
{
    zorn_json_t w = {0};
    REQUIRE(zorn_json_array_begin(&w) && zorn_json_string_n(&w, (const char *)data, size) &&
            zorn_json_object_begin(&w) && zorn_json_key_n(&w, (const char *)data, size) &&
            zorn_json_null(&w) && zorn_json_object_end(&w) && zorn_json_array_end(&w));
    zorn_json_doc_t doc = {0};
    REQUIRE(zorn_json_parse_artifact(&doc, zorn_json_data(&w), zorn_json_size(&w), NULL));
    const zorn_json_value_t *root = zorn_json_root(&doc), *s = zorn_json_first(root);
    const zorn_json_value_t *o = zorn_json_next(root, s);
    size_t len = 0, klen = 0;
    const char *text = zorn_json_get_string(&doc, s, &len);
    const char *key = zorn_json_get_key(&doc, zorn_json_first(o), &klen);
    REQUIRE(text && key && len == klen && memcmp(text, key, len) == 0);
    if (zorn_utf8_valid_prefix(NULL, data, size, 0) == size) REQUIRE(len == size && memcmp(text, data, size) == 0);
    zorn_json_doc_destroy(&doc);
    zorn_json_destroy(&w);
}

static void write_floats(const uint8_t *data, size_t size)
{
    double d;
    float f;
    if (size < sizeof(d)) return;
    memcpy(&d, data, sizeof(d));
    memcpy(&f, data, sizeof(f));
    zorn_json_t w = {0};
    REQUIRE(zorn_json_array_begin(&w) && zorn_json_f64(&w, d) && zorn_json_f32(&w, f) && zorn_json_array_end(&w));
    zorn_json_doc_t doc = {0};
    REQUIRE(zorn_json_parse(&doc, zorn_json_data(&w), zorn_json_size(&w), NULL));
    const zorn_json_value_t *root = zorn_json_root(&doc), *first = zorn_json_first(root);
    if (isfinite(d)) {
        double back;
        REQUIRE(zorn_json_get_f64(first, &back) && memcmp(&back, &d, sizeof(d)) == 0);
    } else {
        size_t len = 0;
        const char *s = zorn_json_get_string(&doc, first, &len);
        REQUIRE(s && !strcmp(s, isnan(d) ? "NaN" : d < 0 ? "-Infinity" : "Infinity"));
    }
    /* binary32 text round-trips through strtof, not through the binary64 parser:
     * only require a number. */
    if (isfinite(f)) {
        double back;
        REQUIRE(zorn_json_get_f64(zorn_json_next(root, first), &back));
    }
    zorn_json_doc_destroy(&doc);
    zorn_json_destroy(&w);
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    const char *bytes = (const char *)data;
    zorn_json_doc_t doc = {0}, art = {0};
    zorn_json_error_t err = {0}, art_err = {0};
    bool ok = zorn_json_parse(&doc, bytes, size, &err);
    bool art_ok = zorn_json_parse_artifact(&art, bytes, size, &art_err);
    if (size <= ZORN_JSON_MAX_INPUT) REQUIRE(ok == art_ok);
    if (ok) {
        round_trip(&doc);
        /* A failed parse into a held document leaves it unchanged. */
        const zorn_json_value_t *before = zorn_json_root(&doc);
        if (size && !zorn_json_parse(&doc, bytes, size - 1, &err)) {
            REQUIRE(zorn_json_root(&doc) == before);
            REQUIRE(err.message && err.offset <= size - 1);
        }
        /* A successful parse replaces it (the old one is released). */
        REQUIRE(zorn_json_parse(&doc, bytes, size, NULL));
    } else {
        REQUIRE(err.message != NULL && err.offset <= size);
        REQUIRE(doc.values == NULL && doc.strings == NULL);
    }
    if (art_ok) {
        if (!ok) round_trip(&art);
    } else {
        REQUIRE(art_err.message != NULL && art_err.offset <= size);
        if (size <= ZORN_JSON_MAX_INPUT) REQUIRE(art_err.offset == err.offset && !strcmp(art_err.message, err.message));
    }
    zorn_json_doc_destroy(&doc);
    zorn_json_doc_destroy(&art);
    write_bytes(data, size);
    write_floats(data, size);
    return 0;
}
