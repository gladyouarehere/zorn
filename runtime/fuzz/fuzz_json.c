#define _XOPEN_SOURCE 700
/* libFuzzer target: the JSON parser and writer (include/agentlang_json.h).
 *
 * Asserts only what the API promises:
 *   - al_json_parse and al_json_parse_artifact agree on inputs within
 *     AL_JSON_MAX_INPUT; a failure leaves the document unchanged and reports
 *     an offset no larger than the input length;
 *   - a parsed document can be walked completely through the accessors, and
 *     al_json_get_n returns the first member with a given name;
 *   - writing the document back through al_json_t yields JSON that parses to a
 *     structurally equal document: same kinds, strings and keys byte for byte,
 *     integers exactly, and binary64 values bit for bit (the writer prints the
 *     shortest round-tripping form, which may read back as an integer);
 *   - the writer turns any byte string into a JSON string (repairing
 *     ill-formed UTF-8) and any binary64 into a value that reads back exactly. */
#include "agentlang_json.h"
#include "agentlang_rt.h"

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
static size_t walk(const al_json_doc_t *doc, const al_json_value_t *v, unsigned depth)
{
    REQUIRE(depth <= AL_JSON_MAX_DEPTH);
    size_t count = 1, len = 0;
    bool b;
    int64_t i;
    uint64_t u;
    double f;
    al_json_kind_t kind = al_json_kind(v);
    REQUIRE(kind > AL_JSON_INVALID && kind <= AL_JSON_OBJECT);
    REQUIRE(al_json_get_bool(v, &b) == (kind == AL_JSON_BOOL));
    REQUIRE(al_json_get_i64(v, &i) == (kind == AL_JSON_I64));
    if (al_json_get_u64(v, &u)) REQUIRE(kind == AL_JSON_U64 || (kind == AL_JSON_I64 && i >= 0));
    REQUIRE(al_json_get_f64(v, &f) == (kind == AL_JSON_I64 || kind == AL_JSON_U64 || kind == AL_JSON_F64));
    if (kind == AL_JSON_F64) REQUIRE(isfinite(f));
    const char *s = al_json_get_string(doc, v, &len);
    REQUIRE((s != NULL) == (kind == AL_JSON_STRING));
    if (s) REQUIRE(s[len] == '\0' && al_utf8_valid_prefix(NULL, (const uint8_t *)s, len, 0) == len);
    if (kind != AL_JSON_ARRAY && kind != AL_JSON_OBJECT) {
        REQUIRE(al_json_first(v) == NULL);
        return count;
    }
    for (const al_json_value_t *c = al_json_first(v); c; c = al_json_next(v, c)) {
        size_t klen = 0;
        const char *key = al_json_get_key(doc, c, &klen);
        if (kind == AL_JSON_OBJECT) {
            REQUIRE(key != NULL && key[klen] == '\0');
            REQUIRE(al_utf8_valid_prefix(NULL, (const uint8_t *)key, klen, 0) == klen);
            /* The first member with this name. */
            const al_json_value_t *first = al_json_get_n(doc, v, key, klen);
            REQUIRE(first != NULL);
            for (const al_json_value_t *e = al_json_first(v); e != first; e = al_json_next(v, e)) {
                size_t elen = 0;
                const char *ekey = al_json_get_key(doc, e, &elen);
                REQUIRE(!(elen == klen && memcmp(ekey, key, klen) == 0));
            }
            if (!memchr(key, '\0', klen)) REQUIRE(al_json_get(doc, v, key) == first);
        } else {
            REQUIRE(al_json_get_n(doc, v, "", 0) == NULL);
        }
        count += walk(doc, c, depth + 1);
    }
    return count;
}

static bool write_value(al_json_t *w, const al_json_doc_t *doc, const al_json_value_t *v)
{
    size_t len = 0;
    const char *s;
    bool b;
    int64_t i;
    uint64_t u;
    double f;
    switch (al_json_kind(v)) {
    case AL_JSON_NULL: return al_json_null(w);
    case AL_JSON_BOOL: return al_json_get_bool(v, &b) && al_json_bool(w, b);
    case AL_JSON_I64: return al_json_get_i64(v, &i) && al_json_i64(w, i);
    case AL_JSON_U64: return al_json_get_u64(v, &u) && al_json_u64(w, u);
    case AL_JSON_F64: return al_json_get_f64(v, &f) && al_json_f64(w, f);
    case AL_JSON_STRING:
        s = al_json_get_string(doc, v, &len);
        return al_json_string_n(w, s, len);
    case AL_JSON_ARRAY:
        if (!al_json_array_begin(w)) return false;
        for (const al_json_value_t *c = al_json_first(v); c; c = al_json_next(v, c))
            if (!write_value(w, doc, c)) return false;
        return al_json_array_end(w);
    case AL_JSON_OBJECT:
        if (!al_json_object_begin(w)) return false;
        for (const al_json_value_t *c = al_json_first(v); c; c = al_json_next(v, c)) {
            s = al_json_get_key(doc, c, &len);
            if (!al_json_key_n(w, s, len) || !write_value(w, doc, c)) return false;
        }
        return al_json_object_end(w);
    default: return false;
    }
}

static bool is_number(al_json_kind_t k) { return k == AL_JSON_I64 || k == AL_JSON_U64 || k == AL_JSON_F64; }

static void require_equal(const al_json_doc_t *da, const al_json_value_t *a,
                          const al_json_doc_t *db, const al_json_value_t *b)
{
    al_json_kind_t ka = al_json_kind(a), kb = al_json_kind(b);
    if (ka == AL_JSON_F64) {
        /* The shortest round-tripping text may read back as an integer of the same value. */
        double x, y;
        REQUIRE(is_number(kb) && al_json_get_f64(a, &x) && al_json_get_f64(b, &y));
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
    case AL_JSON_BOOL:
        REQUIRE(al_json_get_bool(a, &ba) && al_json_get_bool(b, &bb) && ba == bb);
        break;
    case AL_JSON_I64:
        REQUIRE(al_json_get_i64(a, &ia) && al_json_get_i64(b, &ib) && ia == ib);
        break;
    case AL_JSON_U64:
        REQUIRE(al_json_get_u64(a, &ua) && al_json_get_u64(b, &ub) && ua == ub);
        break;
    case AL_JSON_STRING:
        sa = al_json_get_string(da, a, &la);
        sb = al_json_get_string(db, b, &lb);
        REQUIRE(la == lb && memcmp(sa, sb, la) == 0);
        break;
    case AL_JSON_ARRAY:
    case AL_JSON_OBJECT: {
        const al_json_value_t *ca = al_json_first(a), *cb = al_json_first(b);
        for (; ca && cb; ca = al_json_next(a, ca), cb = al_json_next(b, cb)) {
            if (ka == AL_JSON_OBJECT) {
                sa = al_json_get_key(da, ca, &la);
                sb = al_json_get_key(db, cb, &lb);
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
static void round_trip(const al_json_doc_t *doc)
{
    const al_json_value_t *root = al_json_root(doc);
    REQUIRE(root != NULL);
    (void)walk(doc, root, 0);
    al_json_t w = {0};
    REQUIRE(write_value(&w, doc, root));
    const char *text = al_json_data(&w);
    REQUIRE(text != NULL && strlen(text) == al_json_size(&w));
    al_json_doc_t again = {0};
    al_json_error_t err;
    /* Integer spellings of exponents may make the text longer than the input. */
    REQUIRE(al_json_parse_artifact(&again, text, al_json_size(&w), &err));
    require_equal(doc, root, &again, al_json_root(&again));
    al_json_doc_destroy(&again);
    al_json_destroy(&w);
}

/* The writer quotes any bytes; well-formed UTF-8 survives exactly. */
static void write_bytes(const uint8_t *data, size_t size)
{
    al_json_t w = {0};
    REQUIRE(al_json_array_begin(&w) && al_json_string_n(&w, (const char *)data, size) &&
            al_json_object_begin(&w) && al_json_key_n(&w, (const char *)data, size) &&
            al_json_null(&w) && al_json_object_end(&w) && al_json_array_end(&w));
    al_json_doc_t doc = {0};
    REQUIRE(al_json_parse_artifact(&doc, al_json_data(&w), al_json_size(&w), NULL));
    const al_json_value_t *root = al_json_root(&doc), *s = al_json_first(root);
    const al_json_value_t *o = al_json_next(root, s);
    size_t len = 0, klen = 0;
    const char *text = al_json_get_string(&doc, s, &len);
    const char *key = al_json_get_key(&doc, al_json_first(o), &klen);
    REQUIRE(text && key && len == klen && memcmp(text, key, len) == 0);
    if (al_utf8_valid_prefix(NULL, data, size, 0) == size) REQUIRE(len == size && memcmp(text, data, size) == 0);
    al_json_doc_destroy(&doc);
    al_json_destroy(&w);
}

static void write_floats(const uint8_t *data, size_t size)
{
    double d;
    float f;
    if (size < sizeof(d)) return;
    memcpy(&d, data, sizeof(d));
    memcpy(&f, data, sizeof(f));
    al_json_t w = {0};
    REQUIRE(al_json_array_begin(&w) && al_json_f64(&w, d) && al_json_f32(&w, f) && al_json_array_end(&w));
    al_json_doc_t doc = {0};
    REQUIRE(al_json_parse(&doc, al_json_data(&w), al_json_size(&w), NULL));
    const al_json_value_t *root = al_json_root(&doc), *first = al_json_first(root);
    if (isfinite(d)) {
        double back;
        REQUIRE(al_json_get_f64(first, &back) && memcmp(&back, &d, sizeof(d)) == 0);
    } else {
        size_t len = 0;
        const char *s = al_json_get_string(&doc, first, &len);
        REQUIRE(s && !strcmp(s, isnan(d) ? "NaN" : d < 0 ? "-Infinity" : "Infinity"));
    }
    /* binary32 text round-trips through strtof, not through the binary64 parser:
     * only require a number. */
    if (isfinite(f)) {
        double back;
        REQUIRE(al_json_get_f64(al_json_next(root, first), &back));
    }
    al_json_doc_destroy(&doc);
    al_json_destroy(&w);
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    const char *bytes = (const char *)data;
    al_json_doc_t doc = {0}, art = {0};
    al_json_error_t err = {0}, art_err = {0};
    bool ok = al_json_parse(&doc, bytes, size, &err);
    bool art_ok = al_json_parse_artifact(&art, bytes, size, &art_err);
    if (size <= AL_JSON_MAX_INPUT) REQUIRE(ok == art_ok);
    if (ok) {
        round_trip(&doc);
        /* A failed parse into a held document leaves it unchanged. */
        const al_json_value_t *before = al_json_root(&doc);
        if (size && !al_json_parse(&doc, bytes, size - 1, &err)) {
            REQUIRE(al_json_root(&doc) == before);
            REQUIRE(err.message && err.offset <= size - 1);
        }
        /* A successful parse replaces it (the old one is released). */
        REQUIRE(al_json_parse(&doc, bytes, size, NULL));
    } else {
        REQUIRE(err.message != NULL && err.offset <= size);
        REQUIRE(doc.values == NULL && doc.strings == NULL);
    }
    if (art_ok) {
        if (!ok) round_trip(&art);
    } else {
        REQUIRE(art_err.message != NULL && art_err.offset <= size);
        if (size <= AL_JSON_MAX_INPUT) REQUIRE(art_err.offset == err.offset && !strcmp(art_err.message, err.message));
    }
    al_json_doc_destroy(&doc);
    al_json_doc_destroy(&art);
    write_bytes(data, size);
    write_floats(data, size);
    return 0;
}
