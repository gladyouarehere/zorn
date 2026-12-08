#include "zorn_json.h"

#include <assert.h>
#include <float.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

static const zorn_json_value_t *parse(zorn_json_doc_t *doc, const char *s) {
    assert(zorn_json_parse(doc, s, strlen(s), NULL));
    return zorn_json_root(doc);
}

static void writer_and_reader(void) {
    const char text[] = "\0\b\f\n\r\t\x01\x1f\"\\/\xc3\xa9\xf0\x9f\x98\x80"
                        "\xe2\x82" "X\xff\xc0\xaf";
    const char repaired[] = "\0\b\f\n\r\t\x01\x1f\"\\/\xc3\xa9\xf0\x9f\x98\x80"
                            "\xef\xbf\xbd" "X\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd";
    const char expected[] =
        "{\"a\\u0000b\":\"\\u0000\\b\\f\\n\\r\\t\\u0001\\u001f\\\"\\\\/"
        "\xc3\xa9\xf0\x9f\x98\x80\xef\xbf\xbd" "X\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\","
        "\"values\":[true,false,null,-9223372036854775808,18446744073709551615,"
        "{\"raw\":[]},{},\"NaN\",\"Infinity\",\"-Infinity\"]}";
    zorn_json_t w = {0};
    assert(!zorn_json_data(&w));
    assert(zorn_json_object_begin(&w));
    assert(zorn_json_key_n(&w, "a\0b", 3));
    assert(zorn_json_string_n(&w, text, sizeof(text) - 1));
    assert(zorn_json_key(&w, "values"));
    assert(zorn_json_array_begin(&w));
    assert(zorn_json_bool(&w, true));
    assert(zorn_json_bool(&w, false));
    assert(zorn_json_null(&w));
    assert(zorn_json_i64(&w, INT64_MIN));
    assert(zorn_json_u64(&w, UINT64_MAX));
    const char raw[] = "{\"raw\":[]}";
    assert(zorn_json_raw(&w, raw, sizeof(raw) - 1));
    assert(zorn_json_object_begin(&w));
    assert(zorn_json_object_end(&w));
    assert(zorn_json_f64(&w, NAN));
    assert(zorn_json_f64(&w, INFINITY));
    assert(zorn_json_f32(&w, -INFINITY));
    assert(zorn_json_array_end(&w));
    assert(!zorn_json_data(&w));
    assert(zorn_json_object_end(&w));
    assert(zorn_json_size(&w) == sizeof(expected) - 1);
    assert(memcmp(zorn_json_data(&w), expected, sizeof(expected)) == 0);

    zorn_json_doc_t doc = {0};
    assert(zorn_json_parse(&doc, zorn_json_data(&w), zorn_json_size(&w), NULL));
    zorn_json_destroy(&w);
    const zorn_json_value_t *root = zorn_json_root(&doc);
    assert(zorn_json_kind(root) == ZORN_JSON_OBJECT);
    assert(!zorn_json_get(&doc, root, "a"));
    const zorn_json_value_t *s = zorn_json_get_n(&doc, root, "a\0b", 3);
    size_t len;
    const char *key = zorn_json_get_key(&doc, s, &len);
    assert(key && len == 3 && memcmp(key, "a\0b", 4) == 0);
    const char *decoded = zorn_json_get_string(&doc, s, &len);
    assert(decoded && len == sizeof(repaired) - 1 && memcmp(decoded, repaired, sizeof(repaired)) == 0);

    const zorn_json_value_t *array = zorn_json_get(&doc, root, "values");
    assert(zorn_json_kind(array) == ZORN_JSON_ARRAY);
    const zorn_json_value_t *item = zorn_json_first(array);
    bool boolean;
    assert(zorn_json_get_bool(item, &boolean) && boolean);
    item = zorn_json_next(array, item);
    assert(zorn_json_get_bool(item, &boolean) && !boolean);
    item = zorn_json_next(array, item);
    assert(zorn_json_kind(item) == ZORN_JSON_NULL);
    item = zorn_json_next(array, item);
    int64_t i64;
    assert(zorn_json_get_i64(item, &i64) && i64 == INT64_MIN);
    item = zorn_json_next(array, item);
    uint64_t u64;
    assert(zorn_json_get_u64(item, &u64) && u64 == UINT64_MAX);
    item = zorn_json_next(array, item);
    const zorn_json_value_t *raw_array = zorn_json_get(&doc, item, "raw");
    assert(zorn_json_kind(raw_array) == ZORN_JSON_ARRAY && !zorn_json_first(raw_array));
    item = zorn_json_next(array, item);
    assert(zorn_json_kind(item) == ZORN_JSON_OBJECT && !zorn_json_first(item));
    const char *const specials[] = {"NaN", "Infinity", "-Infinity"};
    for (size_t i = 0; i < sizeof(specials) / sizeof(specials[0]); ++i) {
        item = zorn_json_next(array, item);
        assert(zorn_json_kind(item) == ZORN_JSON_STRING);
        assert(strcmp(zorn_json_get_string(&doc, item, NULL), specials[i]) == 0);
    }
    assert(!zorn_json_next(array, item));
    zorn_json_doc_destroy(&doc);
}

static void floating_point(void) {
    static const struct { double value; const char *text; } doubles[] = {
        {1.23456789012345, "1.23456789012345"},
        {1.234567890123456, "1.234567890123456"},
        {0x1.fffffffffffffp-1, "0.9999999999999999"},
        {0x1.0000000000001p0, "1.0000000000000002"},
        {0.0, "0"}, {-0.0, "-0"},
        {DBL_TRUE_MIN, "5e-324"}, {0x0.0000000000002p-1022, "1e-323"},
        {0x0.fffffffffffffp-1022, "2.225073858507201e-308"},
        {DBL_MIN, "2.2250738585072014e-308"},
        {DBL_MAX, "1.7976931348623157e+308"},
        {0x1p-1017, "7.120236347223045e-307"},
    };
    static const struct { float value; const char *text; } floats[] = {
        {1.23456f, "1.23456"},
        {1.234567f, "1.234567"},
        {1.2345678f, "1.2345678"},
        {0x1.400016p+3f, "10.0000105"},
        {0x1.fffffep-1f, "0.99999994"}, {0x1.000002p0f, "1.0000001"},
        {0.0f, "0"}, {-0.0f, "-0"},
        {FLT_TRUE_MIN, "1e-45"}, {0x1p-148f, "3e-45"},
        {0x1.fffffcp-127f, "1.1754942e-38"},
        {FLT_MIN, "1.1754944e-38"},
        {FLT_MAX, "3.4028235e+38"},
        {-0x1p-96f, "-1.2621775e-29"},
    };
    zorn_json_t w = {0};
    zorn_json_doc_t doc = {0};
    for (size_t i = 0; i < sizeof(doubles) / sizeof(doubles[0]); ++i) {
        assert(zorn_json_f64(&w, doubles[i].value));
        assert(strcmp(zorn_json_data(&w), doubles[i].text) == 0);
        double actual;
        assert(zorn_json_get_f64(parse(&doc, zorn_json_data(&w)), &actual));
        assert(memcmp(&actual, &doubles[i].value, sizeof(actual)) == 0);
        zorn_json_destroy(&w);
    }
    for (size_t i = 0; i < sizeof(floats) / sizeof(floats[0]); ++i) {
        assert(zorn_json_f32(&w, floats[i].value));
        assert(strcmp(zorn_json_data(&w), floats[i].text) == 0);
        float actual = strtof(zorn_json_data(&w), NULL);
        assert(memcmp(&actual, &floats[i].value, sizeof(actual)) == 0);
        double number;
        assert(zorn_json_get_f64(parse(&doc, zorn_json_data(&w)), &number));
        actual = (float)number;
        assert(memcmp(&actual, &floats[i].value, sizeof(actual)) == 0);
        zorn_json_destroy(&w);
    }
    zorn_json_doc_destroy(&doc);
}

static void exact_numbers(void) {
    zorn_json_doc_t doc = {0};
    int64_t i64;
    uint64_t u64;
    double f64;
    assert(zorn_json_get_i64(parse(&doc, "9007199254740993e0"), &i64) && i64 == INT64_C(9007199254740993));
    assert(zorn_json_get_i64(parse(&doc, "-92233720368547758080e-1"), &i64) && i64 == INT64_MIN);
    assert(zorn_json_get_u64(parse(&doc, "18446744073709551615.000"), &u64) && u64 == UINT64_MAX);
    assert(zorn_json_get_u64(parse(&doc, "9.223372036854775808e18"), &u64) && u64 == (UINT64_C(1) << 63));
    assert(zorn_json_kind(parse(&doc, "18446744073709551616")) == ZORN_JSON_F64);
    assert(zorn_json_get_f64(zorn_json_root(&doc), &f64) && f64 == 0x1p64);
    assert(zorn_json_kind(parse(&doc, "-9223372036854775809")) == ZORN_JSON_F64);
    assert(zorn_json_get_f64(zorn_json_root(&doc), &f64) && f64 == -0x1p63);
    assert(zorn_json_get_f64(parse(&doc, "-1e-99999999999999999999"), &f64) && f64 == 0 && signbit(f64));
    assert(zorn_json_get_f64(parse(&doc, "-0.000e99999999999999999999"), &f64) && f64 == 0 && signbit(f64));

    const char midpoint[] = "1.00000000000000011102230246251565404236316680908203125";
    assert(zorn_json_get_f64(parse(&doc, midpoint), &f64) && f64 == 1);
    char above[1024];
    memcpy(above, midpoint, sizeof(midpoint) - 1);
    memset(above + sizeof(midpoint) - 1, '0', sizeof(above) - sizeof(midpoint));
    above[sizeof(above) - 2] = '1';
    above[sizeof(above) - 1] = '\0';
    assert(zorn_json_get_f64(parse(&doc, above), &f64) && f64 == 0x1.0000000000001p0);
    zorn_json_doc_destroy(&doc);
}

static void escapes_and_lookup(void) {
    zorn_json_doc_t doc = {0};
    const zorn_json_value_t *root = parse(&doc,
        "{\"name\":[0,{\"x\":[]}],\"\\u006eame\":false,"
        "\"\\u00e9\":\"\\\"\\\\\\/\\b\\f\\n\\r\\t\\u0000\\u20ac\\uD800\\uDC00\\uDBFF\\uDFFF\"}");
    const zorn_json_value_t *name = zorn_json_get(&doc, root, "name");
    assert(zorn_json_kind(name) == ZORN_JSON_ARRAY);
    const zorn_json_value_t *duplicate = zorn_json_next(root, name);
    bool boolean;
    assert(zorn_json_get_bool(duplicate, &boolean) && !boolean);
    const zorn_json_value_t *s = zorn_json_get(&doc, root, "\xc3\xa9");
    size_t len;
    const char *text = zorn_json_get_string(&doc, s, &len);
    const char expected[] = "\"\\/\b\f\n\r\t\0\xe2\x82\xac\xf0\x90\x80\x80\xf4\x8f\xbf\xbf";
    assert(text && len == sizeof(expected) - 1 && memcmp(text, expected, sizeof(expected)) == 0);
    zorn_json_doc_destroy(&doc);
}

static void malformed_inputs(void) {
    static const struct { const char *text; size_t offset; } cases[] = {
        {"", 0}, {"[", 1}, {"{\"x\":", 5}, {"[] \n x", 5}, {"truefalse", 4}, {"truX", 3},
        {"[1,]", 3}, {"{\"a\":0,}", 7}, {"{\"a\" 1}", 5}, {"[00]", 2}, {"-.", 1}, {"+1", 0},
        {"1.", 2}, {"1e+", 3}, {"1e309", 5}, {"\"\\q\"", 2}, {"\"\\u00x0\"", 5},
        {"\"\\ud800\"", 7}, {"\"\\ud800\\u0000\"", 9}, {"\"\\udc00\"", 3}, {"\"\n\"", 1},
        {"\"\xc0\xaf\"", 1}, {"\"\xe0\x80\x80\"", 1}, {"\"\xed\xa0\x80\"", 1},
        {"\"\xf4\x90\x80\x80\"", 1}, {"\"\xe2\x82", 1}, {"\"\x80\"", 1}, {"\vnull", 0},
    };
    zorn_json_doc_t doc = {0};
    parse(&doc, "42");
    zorn_json_error_t err;
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        assert(!zorn_json_parse(&doc, cases[i].text, strlen(cases[i].text), &err));
        assert(err.message && err.offset == cases[i].offset);
    }
    assert(!zorn_json_parse(&doc, "\"\0\"", 3, &err) && err.offset == 1);
    assert(!zorn_json_parse(&doc, "true\0null", 9, &err) && err.offset == 4);
    int64_t i64;
    assert(zorn_json_get_i64(zorn_json_root(&doc), &i64) && i64 == 42);
    zorn_json_doc_destroy(&doc);
}

static void reader_limits(void) {
    zorn_json_doc_t doc = {0};
    zorn_json_error_t err;
    char nested[2 * (ZORN_JSON_MAX_DEPTH + 1)];
    memset(nested, '[', ZORN_JSON_MAX_DEPTH);
    memset(nested + ZORN_JSON_MAX_DEPTH, ']', ZORN_JSON_MAX_DEPTH);
    assert(zorn_json_parse(&doc, nested, 2 * ZORN_JSON_MAX_DEPTH, NULL));
    memset(nested, '[', ZORN_JSON_MAX_DEPTH + 1);
    memset(nested + ZORN_JSON_MAX_DEPTH + 1, ']', ZORN_JSON_MAX_DEPTH + 1);
    assert(!zorn_json_parse(&doc, nested, sizeof(nested), &err) && err.offset == ZORN_JSON_MAX_DEPTH);

    char *bytes = malloc(ZORN_JSON_MAX_INPUT + 1);
    assert(bytes);
    memset(bytes, ' ', ZORN_JSON_MAX_INPUT + 1);
    bytes[0] = '[';
    enum { ITEMS = 2048 };
    for (size_t i = 0; i < ITEMS; ++i) {
        bytes[1 + 2 * i] = '1';
        bytes[2 + 2 * i] = ',';
    }
    bytes[2 * ITEMS] = ']';
    assert(zorn_json_parse(&doc, bytes, ZORN_JSON_MAX_INPUT, &err));
    const zorn_json_value_t *array = zorn_json_root(&doc);
    size_t sum = 0;
    for (const zorn_json_value_t *v = zorn_json_first(array); v; v = zorn_json_next(array, v)) {
        uint64_t number;
        assert(zorn_json_get_u64(v, &number));
        sum += number;
    }
    assert(sum == ITEMS);
    assert(!zorn_json_parse(&doc, bytes, ZORN_JSON_MAX_INPUT + 1, &err) && err.offset == ZORN_JSON_MAX_INPUT);
    free(bytes);
    zorn_json_doc_destroy(&doc);
}

static void writer_structure(void) {
    zorn_json_t w = {0};
    assert(zorn_json_object_begin(&w));
    assert(zorn_json_key(&w, "missing value"));
    assert(!zorn_json_object_end(&w));
    assert(!zorn_json_null(&w) && !zorn_json_data(&w));
    zorn_json_destroy(&w);

    assert(zorn_json_array_begin(&w));
    assert(!zorn_json_object_end(&w));
    assert(!zorn_json_data(&w));
    zorn_json_destroy(&w);

    assert(zorn_json_string(&w, "one root"));
    assert(!zorn_json_bool(&w, false));
    assert(!zorn_json_data(&w));
    zorn_json_destroy(&w);
}

static void writer_byte_limit(void) {
    char text[32768];
    memset(text, 'a', sizeof text);
    zorn_json_t w = {.max_bytes = sizeof text};
    assert(zorn_json_string_n(&w, text, sizeof text - 2));
    assert(zorn_json_size(&w) == sizeof text);
    zorn_json_destroy(&w);
    w.max_bytes = sizeof text;
    assert(!zorn_json_string_n(&w, text, sizeof text - 1));
    assert(!zorn_json_data(&w));
    zorn_json_destroy(&w);

    memset(text, '\1', sizeof text);
    w.max_bytes = 8;
    assert(zorn_json_string_n(&w, text, 1) && zorn_json_size(&w) == 8);
    zorn_json_destroy(&w);
    w.max_bytes = 7;
    assert(!zorn_json_string_n(&w, text, 1) && !zorn_json_data(&w));
    zorn_json_destroy(&w);
    assert(zorn_json_string_n(&w, text, sizeof text));
    assert(zorn_json_size(&w) == sizeof text * 6 + 2);
    zorn_json_destroy(&w);
}

int main(void) {
    writer_and_reader();
    floating_point();
    exact_numbers();
    escapes_and_lookup();
    malformed_inputs();
    reader_limits();
    writer_structure();
    writer_byte_limit();
    return 0;
}
