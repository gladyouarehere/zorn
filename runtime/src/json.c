#include "zorn_json.h"

#include <fenv.h>
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void *grow(void *ptr, size_t *cap, size_t need, size_t width) {
    if (need <= *cap) return ptr;
    if (need > SIZE_MAX / width) return NULL;
    size_t next = *cap ? *cap : 16;
    while (next < need) {
        if (next > SIZE_MAX / width / 2) { next = need; break; }
        next *= 2;
    }
    void *new_ptr = realloc(ptr, next * width);
    if (new_ptr) *cap = next;
    return new_ptr;
}

/* Negative width is the maximal ill-formed subpart to replace. */
static int utf8_width(const unsigned char *s, size_t len) {
    unsigned char low = 0x80, high = 0xbf;
    int width;
    if (s[0] >= 0xc2 && s[0] <= 0xdf) width = 2;
    else if (s[0] >= 0xe0 && s[0] <= 0xef) {
        width = 3;
        if (s[0] == 0xe0) low = 0xa0;
        if (s[0] == 0xed) high = 0x9f;
    } else if (s[0] >= 0xf0 && s[0] <= 0xf4) {
        width = 4;
        if (s[0] == 0xf0) low = 0x90;
        if (s[0] == 0xf4) high = 0x8f;
    } else return -1;
    for (int i = 1; i < width; ++i) {
        if ((size_t)i == len || s[i] < low || s[i] > high) return -i;
        low = 0x80;
        high = 0xbf;
    }
    return width;
}

enum { ARRAY_EMPTY, ARRAY_ITEMS, OBJECT_EMPTY, OBJECT_MEMBERS, OBJECT_VALUE };

void zorn_json_destroy(zorn_json_t *w) {
    free(w->buffer);
    free(w->stack);
    *w = (zorn_json_t){0};
}

const char *zorn_json_data(const zorn_json_t *w) {
    return w->started && !w->depth && !w->failed ? w->buffer : NULL;
}

size_t zorn_json_size(const zorn_json_t *w) {
    return zorn_json_data(w) ? w->len : 0;
}

static bool writer_fail(zorn_json_t *w) {
    w->failed = true;
    return false;
}

static bool append(zorn_json_t *w, const char *s, size_t len) {
    if (!len) return true;
    if (len > SIZE_MAX - w->len - 1) return writer_fail(w);
    if (w->max_bytes && (w->len > w->max_bytes || len > w->max_bytes - w->len))
        return writer_fail(w);
    char *new_buffer = grow(w->buffer, &w->cap, w->len + len + 1, 1);
    if (!new_buffer) return writer_fail(w);
    w->buffer = new_buffer;
    memcpy(w->buffer + w->len, s, len);
    w->len += len;
    w->buffer[w->len] = '\0';
    return true;
}

static bool value_start(zorn_json_t *w) {
    if (w->failed) return false;
    if (!w->depth) {
        if (w->started) return writer_fail(w);
        w->started = true;
        return true;
    }
    unsigned char *frame = &w->stack[w->depth - 1];
    switch (*frame) {
    case ARRAY_EMPTY: *frame = ARRAY_ITEMS; return true;
    case ARRAY_ITEMS: return append(w, ",", 1);
    case OBJECT_VALUE: *frame = OBJECT_MEMBERS; return true;
    default: return writer_fail(w);
    }
}

static bool write_value(zorn_json_t *w, const char *s, size_t len) {
    return value_start(w) && append(w, s, len);
}

static bool begin(zorn_json_t *w, const char *opening, unsigned char frame) {
    if (!write_value(w, opening, 1)) return false;
    unsigned char *new_stack = grow(w->stack, &w->stack_cap, w->depth + 1, 1);
    if (!new_stack) return writer_fail(w);
    w->stack = new_stack;
    w->stack[w->depth++] = frame;
    return true;
}

static bool end(zorn_json_t *w, const char *closing, unsigned char empty, unsigned char filled) {
    if (w->failed || !w->depth) return writer_fail(w);
    unsigned char frame = w->stack[w->depth - 1];
    if (frame != empty && frame != filled) return writer_fail(w);
    --w->depth;
    return append(w, closing, 1);
}

bool zorn_json_object_begin(zorn_json_t *w) { return begin(w, "{", OBJECT_EMPTY); }
bool zorn_json_object_end(zorn_json_t *w) { return end(w, "}", OBJECT_EMPTY, OBJECT_MEMBERS); }
bool zorn_json_array_begin(zorn_json_t *w) { return begin(w, "[", ARRAY_EMPTY); }
bool zorn_json_array_end(zorn_json_t *w) { return end(w, "]", ARRAY_EMPTY, ARRAY_ITEMS); }

static bool quoted(zorn_json_t *w, const char *s, size_t len) {
    if (!append(w, "\"", 1)) return false;
    size_t start = 0;
    for (size_t i = 0; i < len;) {
        static const char hex[] = "0123456789abcdef";
        unsigned char c = (unsigned char)s[i];
        char escape[] = "\\u0000";
        const char *text = escape;
        size_t used = 1, size = 2;
        if (c >= 0x80) {
            int width = utf8_width((const unsigned char *)s + i, len - i);
            if (width > 0) { i += (size_t)width; continue; }
            used = (size_t)-width;
            text = "\xef\xbf\xbd";
            size = 3;
        } else {
            switch (c) {
            case '"': case '\\': escape[1] = (char)c; break;
            case '\b': escape[1] = 'b'; break;
            case '\f': escape[1] = 'f'; break;
            case '\n': escape[1] = 'n'; break;
            case '\r': escape[1] = 'r'; break;
            case '\t': escape[1] = 't'; break;
            default:
                if (c >= 0x20) { ++i; continue; }
                escape[4] = hex[c >> 4];
                escape[5] = hex[c & 15];
                size = 6;
            }
        }
        if (!append(w, s + start, i - start) || !append(w, text, size)) return false;
        i += used;
        start = i;
    }
    return append(w, s + start, len - start) && append(w, "\"", 1);
}

bool zorn_json_string_n(zorn_json_t *w, const char *value, size_t len) {
    if (!value) return writer_fail(w);
    return value_start(w) && quoted(w, value, len);
}

bool zorn_json_string(zorn_json_t *w, const char *value) {
    return value ? zorn_json_string_n(w, value, strlen(value)) : writer_fail(w);
}

bool zorn_json_key_n(zorn_json_t *w, const char *key, size_t len) {
    if (w->failed || !w->depth || !key) return writer_fail(w);
    unsigned char *frame = &w->stack[w->depth - 1];
    if (*frame != OBJECT_EMPTY && *frame != OBJECT_MEMBERS) return writer_fail(w);
    if (*frame == OBJECT_MEMBERS && !append(w, ",", 1)) return false;
    *frame = OBJECT_VALUE;
    return quoted(w, key, len) && append(w, ":", 1);
}

bool zorn_json_key(zorn_json_t *w, const char *key) {
    return key ? zorn_json_key_n(w, key, strlen(key)) : writer_fail(w);
}

bool zorn_json_i64(zorn_json_t *w, int64_t value) {
    char text[32];
    int n = snprintf(text, sizeof(text), "%" PRId64, value);
    return write_value(w, text, (size_t)n);
}

bool zorn_json_u64(zorn_json_t *w, uint64_t value) {
    char text[32];
    int n = snprintf(text, sizeof(text), "%" PRIu64, value);
    return write_value(w, text, (size_t)n);
}

static bool float_roundtrips(const char *text, double value, bool single) {
    double roundtrip = single ? strtof(text, NULL) : strtod(text, NULL);
    return memcmp(&roundtrip, &value, sizeof(value)) == 0;
}

static bool write_float(zorn_json_t *w, double value, bool single) {
    if (isnan(value)) return zorn_json_string(w, "NaN");
    if (isinf(value)) return zorn_json_string(w, value < 0 ? "-Infinity" : "Infinity");
    if (value == 0) return signbit(value) ? write_value(w, "-0", 2) : write_value(w, "0", 1);
    bool power_of_two = frexp(fabs(value), &(int){0}) == 0.5;
    char text[2][32];
    int lo = 1, hi = single ? 9 : 17, best = 0;
    unsigned slot = 0;
    while (lo <= hi) {
        int digits = (lo + hi) / 2;
        int n = snprintf(text[slot], sizeof(text[slot]), "%.*g", digits, value);
        if (n < 0 || (size_t)n >= sizeof(text[slot])) return writer_fail(w);
        bool matches = float_roundtrips(text[slot], value, single);
        // A power of two can round back from farther away on the side away from zero.
        if (!matches && power_of_two) {
            int mode = fegetround();
            if (mode < 0 || fesetround(value < 0 ? FE_DOWNWARD : FE_UPWARD)) return writer_fail(w);
            n = snprintf(text[slot], sizeof(text[slot]), "%.*g", digits, value);
            if (fesetround(mode) || n < 0 || (size_t)n >= sizeof(text[slot])) return writer_fail(w);
            matches = float_roundtrips(text[slot], value, single);
        }
        if (matches) {
            best = n;
            slot ^= 1;
            hi = digits - 1;
        } else {
            lo = digits + 1;
        }
    }
    return best ? write_value(w, text[slot ^ 1], (size_t)best) : writer_fail(w);
}

bool zorn_json_f32(zorn_json_t *w, float value) { return write_float(w, value, true); }
bool zorn_json_f64(zorn_json_t *w, double value) { return write_float(w, value, false); }
bool zorn_json_bool(zorn_json_t *w, bool value) { return write_value(w, value ? "true" : "false", value ? 4 : 5); }
bool zorn_json_null(zorn_json_t *w) { return write_value(w, "null", 4); }

bool zorn_json_raw(zorn_json_t *w, const char *fragment, size_t len) {
    if (!fragment || !len) return writer_fail(w);
    return write_value(w, fragment, len);
}

struct zorn_json_value {
    uint32_t span, key, key_len;
    zorn_json_kind_t kind;
    bool integer_literal;
    union {
        struct { uint32_t offset, len; } string;
        bool boolean;
        int64_t i64;
        uint64_t u64;
        double f64;
    } as;
};

typedef struct {
    const unsigned char *input;
    size_t len, pos;
    size_t count, values_cap, strings_len, strings_cap;
    zorn_json_doc_t doc;
    zorn_json_error_t *err;
} parser_t;

static int peek(const parser_t *p) {
    return p->pos < p->len ? p->input[p->pos] : -1;
}

static bool take(parser_t *p, int c) {
    if (peek(p) != c) return false;
    ++p->pos;
    return true;
}

static void whitespace(parser_t *p) {
    for (;;) {
        int c = peek(p);
        if (c != ' ' && c != '\t' && c != '\n' && c != '\r') return;
        ++p->pos;
    }
}

static bool parse_fail(parser_t *p, const char *message) {
    if (p->err) *p->err = (zorn_json_error_t){p->pos, message};
    return false;
}

static bool append_string(parser_t *p, const void *s, size_t len) {
    if (!len) return true;
    char *strings = grow(p->doc.strings, &p->strings_cap, p->strings_len + len, 1);
    if (!strings) return parse_fail(p, "out of memory");
    p->doc.strings = strings;
    memcpy(strings + p->strings_len, s, len);
    p->strings_len += len;
    return true;
}

static bool digit(int c) { return c >= '0' && c <= '9'; }

static bool hex4(parser_t *p, uint32_t *value) {
    uint32_t n = 0;
    for (int i = 0; i < 4; ++i) {
        int c = peek(p);
        if (digit(c)) c -= '0';
        else if (c >= 'a' && c <= 'f') c -= 'a' - 10;
        else if (c >= 'A' && c <= 'F') c -= 'A' - 10;
        else return parse_fail(p, "expected hexadecimal digit");
        n = n * 16 + (uint32_t)c;
        ++p->pos;
    }
    *value = n;
    return true;
}

static bool read_unicode(parser_t *p) {
    uint32_t cp;
    size_t unit = p->pos;
    if (!hex4(p, &cp)) return false;
    if (cp >= 0xd800 && cp <= 0xdbff) {
        if (!take(p, '\\') || !take(p, 'u')) return parse_fail(p, "expected low surrogate");
        uint32_t low;
        unit = p->pos;
        if (!hex4(p, &low)) return false;
        if (low < 0xdc00 || low > 0xdfff) {
            p->pos = unit;
            return parse_fail(p, "expected low surrogate");
        }
        cp = 0x10000 + ((cp - 0xd800) << 10) + (low - 0xdc00);
    } else if (cp >= 0xdc00 && cp <= 0xdfff) {
        p->pos = unit;
        return parse_fail(p, "unexpected low surrogate");
    }

    unsigned char bytes[4];
    size_t len;
    if (cp < 0x80) { len = 1; bytes[0] = (unsigned char)cp; }
    else if (cp < 0x800) { len = 2; bytes[0] = (unsigned char)(0xc0 | (cp >> 6)); }
    else if (cp < 0x10000) { len = 3; bytes[0] = (unsigned char)(0xe0 | (cp >> 12)); }
    else { len = 4; bytes[0] = (unsigned char)(0xf0 | (cp >> 18)); }
    for (size_t i = len - 1; i > 0; --i) {
        bytes[i] = (unsigned char)(0x80 | (cp & 0x3f));
        cp >>= 6;
    }
    return append_string(p, bytes, len);
}

static bool read_escape(parser_t *p) {
    int c = peek(p);
    char byte;
    switch (c) {
    case 'u': ++p->pos; return read_unicode(p);
    case '"': case '\\': case '/': byte = (char)c; break;
    case 'b': byte = '\b'; break;
    case 'f': byte = '\f'; break;
    case 'n': byte = '\n'; break;
    case 'r': byte = '\r'; break;
    case 't': byte = '\t'; break;
    default: return parse_fail(p, "invalid string escape");
    }
    ++p->pos;
    return append_string(p, &byte, 1);
}

static bool read_string(parser_t *p, uint32_t *offset, uint32_t *len) {
    if (!take(p, '"')) return parse_fail(p, "expected string");
    size_t start = p->strings_len, raw = p->pos;
    while (p->pos < p->len) {
        int c = p->input[p->pos];
        if (c >= 0x80) {
            int width = utf8_width(p->input + p->pos, p->len - p->pos);
            if (width < 0) return parse_fail(p, "invalid UTF-8");
            p->pos += (size_t)width;
        } else if (c < 0x20) {
            return parse_fail(p, "unescaped control character");
        } else if (c == '\\' || c == '"') {
            if (!append_string(p, p->input + raw, p->pos - raw)) return false;
            ++p->pos;
            if (c == '"') {
                *offset = (uint32_t)start + 1;
                *len = (uint32_t)(p->strings_len - start);
                return append_string(p, "", 1);
            }
            if (!read_escape(p)) return false;
            raw = p->pos;
        } else ++p->pos;
    }
    return parse_fail(p, "unterminated string");
}

static bool integer(zorn_json_value_t *v, bool negative, const char *digits,
                    size_t last, size_t point) {
    uint64_t n = 0;
    for (size_t i = 0; i < point; ++i) {
        unsigned d = i < last ? (unsigned)(digits[i] - '0') : 0;
        if (n > (UINT64_MAX - d) / 10) return false;
        n = n * 10 + d;
    }
    if (n <= INT64_MAX) {
        v->kind = ZORN_JSON_I64;
        v->as.i64 = negative ? -(int64_t)n : (int64_t)n;
    } else if (!negative) {
        v->kind = ZORN_JSON_U64;
        v->as.u64 = n;
    } else if (n == (uint64_t)INT64_MAX + 1) {
        v->kind = ZORN_JSON_I64;
        v->as.i64 = INT64_MIN;
    } else return false;
    return true;
}

static bool read_number(parser_t *p, zorn_json_value_t *v) {
    bool negative = take(p, '-');
    size_t start = p->pos;
    if (!take(p, '0')) {
        if (!digit(peek(p))) return parse_fail(p, "expected digit");
        do { ++p->pos; } while (digit(peek(p)));
    }
    size_t whole = p->pos - start;
    if (take(p, '.')) {
        if (!digit(peek(p))) return parse_fail(p, "expected fraction digit");
        do { ++p->pos; } while (digit(peek(p)));
    }
    size_t end_digits = p->pos;
    int exponent = 0;
    if (take(p, 'e') || take(p, 'E')) {
        bool minus = take(p, '-');
        if (!minus) take(p, '+');
        if (!digit(peek(p))) return parse_fail(p, "expected exponent digit");
        do {
            /* Saturate beyond any representable value: the significand of the
             * largest accepted input shifts the point by less than half of it. */
            if (exponent < ZORN_JSON_MAX_ARTIFACT * 2) exponent = exponent * 10 + peek(p) - '0';
            ++p->pos;
        } while (digit(peek(p)));
        if (minus) exponent = -exponent;
    }
    v->integer_literal = p->pos == start + whole;

    /* A binary64 rounding midpoint terminates within 800 significant decimal
     * digits. One sticky digit preserves which side of it a longer input is on. */
    enum { PRECISION = 800 };
    char text[1 + PRECISION + 1 + 16];
    char *digits = text + negative;
    if (negative) text[0] = '-';
    size_t leading = 0, significant = 0, last = 0;
    for (size_t i = start; i < end_digits; ++i) {
        int c = p->input[i];
        if (c == '.') continue;
        if (!significant && c == '0') { ++leading; continue; }
        if (significant < PRECISION) digits[significant] = (char)c;
        ++significant;
        if (c != '0') last = significant;
    }
    if (!last) {
        if (negative) { v->kind = ZORN_JSON_F64; v->as.f64 = -0.0; }
        else { v->kind = ZORN_JSON_I64; v->as.i64 = 0; }
        return true;
    }

    int point = (int)whole - (int)leading + exponent;
    if (point > 0 && point <= 20 && last <= (size_t)point &&
        integer(v, negative, digits, last, (size_t)point)) return true;

    size_t kept = last;
    if (kept > PRECISION) { digits[PRECISION] = '1'; kept = PRECISION + 1; }
    (void)snprintf(digits + kept, 16, "e%d", point - (int)kept);
    double n = strtod(text, NULL);
    if (!isfinite(n)) return parse_fail(p, "number outside binary64 range");
    v->kind = ZORN_JSON_F64;
    v->as.f64 = n;
    return true;
}

static bool literal(parser_t *p, const char *word) {
    for (; *word; ++word) if (!take(p, *word)) return parse_fail(p, "invalid literal");
    return true;
}

static bool read_value(parser_t *p, unsigned depth);

static bool read_container(parser_t *p, unsigned depth, bool object) {
    if (depth == ZORN_JSON_MAX_DEPTH) return parse_fail(p, "nesting limit exceeded");
    ++p->pos;
    int closing = object ? '}' : ']';
    whitespace(p);
    if (take(p, closing)) return true;
    for (;;) {
        uint32_t key = 0, key_len = 0;
        if (object) {
            if (!read_string(p, &key, &key_len)) return false;
            whitespace(p);
            if (!take(p, ':')) return parse_fail(p, "expected colon");
        }
        size_t child = p->count;
        if (!read_value(p, depth + 1)) return false;
        p->doc.values[child].key = key;
        p->doc.values[child].key_len = key_len;
        whitespace(p);
        if (take(p, closing)) return true;
        if (!take(p, ',')) return parse_fail(p, "expected comma or closing delimiter");
        whitespace(p);
    }
}

static bool read_value(parser_t *p, unsigned depth) {
    whitespace(p);
    size_t index = p->count++;
    zorn_json_value_t *values = grow(p->doc.values, &p->values_cap, p->count, sizeof(*values));
    if (!values) return parse_fail(p, "out of memory");
    p->doc.values = values;
    zorn_json_value_t value = {0};
    int c = peek(p);
    switch (c) {
    case '{': case '[':
        value.kind = c == '{' ? ZORN_JSON_OBJECT : ZORN_JSON_ARRAY;
        if (!read_container(p, depth, c == '{')) return false;
        break;
    case '"':
        value.kind = ZORN_JSON_STRING;
        if (!read_string(p, &value.as.string.offset, &value.as.string.len)) return false;
        break;
    case 'n':
        value.kind = ZORN_JSON_NULL;
        if (!literal(p, "null")) return false;
        break;
    case 't': case 'f':
        value.kind = ZORN_JSON_BOOL;
        value.as.boolean = c == 't';
        if (!literal(p, c == 't' ? "true" : "false")) return false;
        break;
    default:
        if (c != '-' && !digit(c)) return parse_fail(p, "expected JSON value");
        if (!read_number(p, &value)) return false;
    }
    value.span = (uint32_t)(p->count - index);
    p->doc.values[index] = value;
    return true;
}

static bool parse_bounded(zorn_json_doc_t *doc, const char *bytes, size_t len, size_t max,
                          zorn_json_error_t *err) {
    if (err) *err = (zorn_json_error_t){0};
    parser_t p = {.input = (const unsigned char *)bytes, .len = len, .err = err};
    if (len > max) {
        p.pos = max;
        return parse_fail(&p, "input limit exceeded");
    }
    if (!bytes && len) return parse_fail(&p, "missing input");
    if (read_value(&p, 0)) {
        whitespace(&p);
        if (p.pos == len) {
            zorn_json_doc_destroy(doc);
            *doc = p.doc;
            return true;
        }
        parse_fail(&p, "trailing bytes");
    }
    zorn_json_doc_destroy(&p.doc);
    return false;
}

bool zorn_json_parse(zorn_json_doc_t *doc, const char *bytes, size_t len, zorn_json_error_t *err) {
    return parse_bounded(doc, bytes, len, ZORN_JSON_MAX_INPUT, err);
}

bool zorn_json_parse_artifact(zorn_json_doc_t *doc, const char *bytes, size_t len, zorn_json_error_t *err) {
    return parse_bounded(doc, bytes, len, ZORN_JSON_MAX_ARTIFACT, err);
}

void zorn_json_doc_destroy(zorn_json_doc_t *doc) {
    free(doc->values);
    free(doc->strings);
    *doc = (zorn_json_doc_t){0};
}

const zorn_json_value_t *zorn_json_root(const zorn_json_doc_t *doc) { return doc->values; }

zorn_json_kind_t zorn_json_kind(const zorn_json_value_t *value) {
    return value ? value->kind : ZORN_JSON_INVALID;
}

const zorn_json_value_t *zorn_json_first(const zorn_json_value_t *container) {
    return container && container->span > 1 ? container + 1 : NULL;
}

const zorn_json_value_t *zorn_json_next(const zorn_json_value_t *container, const zorn_json_value_t *child) {
    const zorn_json_value_t *after = child + child->span;
    return after < container + container->span ? after : NULL;
}

const zorn_json_value_t *zorn_json_get_n(const zorn_json_doc_t *doc, const zorn_json_value_t *object,
                                     const char *key, size_t len) {
    if (zorn_json_kind(object) != ZORN_JSON_OBJECT) return NULL;
    for (const zorn_json_value_t *v = zorn_json_first(object); v; v = zorn_json_next(object, v)) {
        if (v->key_len == len && memcmp(doc->strings + (v->key - 1), key, len) == 0) return v;
    }
    return NULL;
}

const zorn_json_value_t *zorn_json_get(const zorn_json_doc_t *doc, const zorn_json_value_t *object,
                                   const char *key) {
    return zorn_json_get_n(doc, object, key, strlen(key));
}

const char *zorn_json_get_string(const zorn_json_doc_t *doc, const zorn_json_value_t *value, size_t *len) {
    if (zorn_json_kind(value) != ZORN_JSON_STRING) return NULL;
    if (len) *len = value->as.string.len;
    return doc->strings + (value->as.string.offset - 1);
}

const char *zorn_json_get_key(const zorn_json_doc_t *doc, const zorn_json_value_t *value, size_t *len) {
    if (!value || !value->key) return NULL;
    if (len) *len = value->key_len;
    return doc->strings + (value->key - 1);
}

bool zorn_json_get_bool(const zorn_json_value_t *value, bool *out) {
    if (zorn_json_kind(value) != ZORN_JSON_BOOL) return false;
    *out = value->as.boolean;
    return true;
}

bool zorn_json_get_i64(const zorn_json_value_t *value, int64_t *out) {
    if (zorn_json_kind(value) != ZORN_JSON_I64) return false;
    *out = value->as.i64;
    return true;
}
bool zorn_json_is_integer_literal(const zorn_json_value_t *value) {
    return value && value->integer_literal &&
           (value->kind == ZORN_JSON_I64 || value->kind == ZORN_JSON_U64);
}


bool zorn_json_get_u64(const zorn_json_value_t *value, uint64_t *out) {
    switch (zorn_json_kind(value)) {
    case ZORN_JSON_U64: *out = value->as.u64; return true;
    case ZORN_JSON_I64:
        if (value->as.i64 < 0) return false;
        *out = (uint64_t)value->as.i64;
        return true;
    default: return false;
    }
}

bool zorn_json_get_f64(const zorn_json_value_t *value, double *out) {
    switch (zorn_json_kind(value)) {
    case ZORN_JSON_F64: *out = value->as.f64; return true;
    case ZORN_JSON_I64: *out = (double)value->as.i64; return true;
    case ZORN_JSON_U64: *out = (double)value->as.u64; return true;
    default: return false;
    }
}
