#ifndef ZORN_JSON_H
#define ZORN_JSON_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Start with {0}. A failed operation poisons the writer until destroy.
 * Float formatting assumes the host has not changed the C numeric locale
 * or the default IEEE-754 rounding mode (nearest, ties to even). */
typedef struct {
    char *buffer;
    size_t len, cap;
    unsigned char *stack;
    size_t depth, stack_cap;
    size_t max_bytes; /* Maximum encoded bytes, excluding NUL; 0 means unlimited. */
    bool started, failed;
} zorn_json_t;

void zorn_json_destroy(zorn_json_t *w);
/* NULL/0 until a complete document exists. Data is owned by the writer. */
const char *zorn_json_data(const zorn_json_t *w);
size_t zorn_json_size(const zorn_json_t *w);
bool zorn_json_object_begin(zorn_json_t *w);
bool zorn_json_object_end(zorn_json_t *w);
bool zorn_json_array_begin(zorn_json_t *w);
bool zorn_json_array_end(zorn_json_t *w);
bool zorn_json_key(zorn_json_t *w, const char *key);
bool zorn_json_key_n(zorn_json_t *w, const char *key, size_t len);
bool zorn_json_string(zorn_json_t *w, const char *value);
bool zorn_json_string_n(zorn_json_t *w, const char *value, size_t len);
bool zorn_json_i64(zorn_json_t *w, int64_t value);
bool zorn_json_u64(zorn_json_t *w, uint64_t value);
bool zorn_json_f32(zorn_json_t *w, float value);
bool zorn_json_f64(zorn_json_t *w, double value);
bool zorn_json_bool(zorn_json_t *w, bool value);
bool zorn_json_null(zorn_json_t *w);
/* Insert a trusted fragment containing exactly one encoded JSON value. */
bool zorn_json_raw(zorn_json_t *w, const char *fragment, size_t len);

/* ZORN_JSON_MAX_INPUT bounds untrusted input such as a request line or a journal
 * record. ZORN_JSON_MAX_ARTIFACT bounds a document embedded in a loaded artifact
 * (its manifest), which the request limit does not apply to. */
enum { ZORN_JSON_MAX_DEPTH = 32, ZORN_JSON_MAX_INPUT = 1024 * 1024, ZORN_JSON_MAX_ARTIFACT = 64 * 1024 * 1024 };

typedef enum {
    ZORN_JSON_INVALID, ZORN_JSON_NULL, ZORN_JSON_BOOL, ZORN_JSON_I64, ZORN_JSON_U64,
    ZORN_JSON_F64, ZORN_JSON_STRING, ZORN_JSON_ARRAY, ZORN_JSON_OBJECT
} zorn_json_kind_t;

typedef struct zorn_json_value zorn_json_value_t;
typedef struct {
    zorn_json_value_t *values;
    char *strings;
} zorn_json_doc_t;

typedef struct {
    size_t offset; /* zero-based byte offset; len denotes end of input */
    const char *message;
} zorn_json_error_t;

/* Initialize doc with {0}. Parsing replaces it only on success; it does not
 * retain the input. On failure, err (if non-NULL) describes the error. */
bool zorn_json_parse(zorn_json_doc_t *doc, const char *bytes, size_t len,
                   zorn_json_error_t *err);
/* zorn_json_parse with ZORN_JSON_MAX_ARTIFACT instead of ZORN_JSON_MAX_INPUT. */
bool zorn_json_parse_artifact(zorn_json_doc_t *doc, const char *bytes, size_t len,
                            zorn_json_error_t *err);
void zorn_json_doc_destroy(zorn_json_doc_t *doc);
const zorn_json_value_t *zorn_json_root(const zorn_json_doc_t *doc);
zorn_json_kind_t zorn_json_kind(const zorn_json_value_t *value);
const zorn_json_value_t *zorn_json_first(const zorn_json_value_t *container);
/* Advance a child of container, or return NULL after its last child. */
const zorn_json_value_t *zorn_json_next(const zorn_json_value_t *container,
                                    const zorn_json_value_t *child);
/* Look up the first matching member; iteration preserves duplicate names. */
const zorn_json_value_t *zorn_json_get(const zorn_json_doc_t *doc,
                                   const zorn_json_value_t *object, const char *key);
const zorn_json_value_t *zorn_json_get_n(const zorn_json_doc_t *doc,
                                     const zorn_json_value_t *object,
                                     const char *key, size_t len);
/* Strings/keys are NUL-terminated but may contain embedded NULs. len is optional. */
const char *zorn_json_get_string(const zorn_json_doc_t *doc,
                               const zorn_json_value_t *value, size_t *len);
const char *zorn_json_get_key(const zorn_json_doc_t *doc,
                            const zorn_json_value_t *value, size_t *len);
bool zorn_json_get_bool(const zorn_json_value_t *value, bool *out);
bool zorn_json_get_i64(const zorn_json_value_t *value, int64_t *out);
bool zorn_json_get_u64(const zorn_json_value_t *value, uint64_t *out);
/* True only for a JSON number written without a fraction or exponent. */
bool zorn_json_is_integer_literal(const zorn_json_value_t *value);
/* Numbers outside either integer range are rounded to finite binary64 or
 * rejected on overflow. Negative zero is a float; this getter also promotes
 * integers, which may round. Use the integer getters for exact integers. */
bool zorn_json_get_f64(const zorn_json_value_t *value, double *out);

#endif
