#define _XOPEN_SOURCE 700
/* Byte buffers (DESIGN.md §10.6.2, A62): growth, quota failure, clone, reflection and the
 * ZRSTATE1 encoding. */
#include "zorn_reflect.h"
#include "zorn_store.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures;
#define CHECK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #cond); \
        ++failures; \
    } \
} while (0)

static void push(zorn_domain_t *d, zorn_bytes_t *b, uint8_t v)
{
    CHECK(zorn_bytes_grow_in(d, b));
    CHECK(b->len < b->cap);
    b->data[b->len++] = v;
}

/* Capacity schedule 0, 16, 32, 64; zero bytes are values like any other. */
static void test_growth(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    zorn_bytes_t b = {0};
    uint32_t caps[100];
    for (uint32_t i = 0; i < 100; i++) {
        push(d, &b, (uint8_t)(i % 3 == 0 ? 0 : i));
        caps[i] = b.cap;
    }
    CHECK(caps[0] == 16 && caps[15] == 16 && caps[16] == 32 && caps[31] == 32 && caps[32] == 64);
    CHECK(caps[99] == 128 && b.len == 100);
    for (uint32_t i = 0; i < 100; i++) CHECK(b.data[i] == (uint8_t)(i % 3 == 0 ? 0 : i));
    CHECK(zorn_domain_bytes(d) == 128 && zorn_domain_count(d) == 1);
    zorn_bytes_destroy_in(d, &b);
    CHECK(b.data == NULL && b.len == 0 && b.cap == 0);
    CHECK(zorn_domain_bytes(d) == 0 && zorn_domain_count(d) == 0);
    zorn_domain_destroy(d);
}

/* A growth the quota does not admit fails and leaves the buffer and its bytes unchanged. */
static void test_quota(void)
{
    zorn_domain_t *d = zorn_domain_create(40);
    zorn_bytes_t b = {0};
    for (uint32_t i = 0; i < 32; i++) push(d, &b, (uint8_t)(0xa0 + i));
    uint8_t *data = b.data;
    CHECK(b.len == 32 && b.cap == 32);
    CHECK(!zorn_bytes_grow_in(d, &b));
    CHECK(b.data == data && b.len == 32 && b.cap == 32);
    for (uint32_t i = 0; i < 32; i++) CHECK(b.data[i] == (uint8_t)(0xa0 + i));
    CHECK(zorn_domain_bytes(d) == 32);
    /* With room left the same buffer grows again. */
    CHECK(zorn_domain_set_quota(d, 0));
    CHECK(zorn_bytes_grow_in(d, &b) && b.cap == 64);
    zorn_bytes_destroy_in(d, &b);
    zorn_domain_destroy(d);
}

/* At the u32 length limit growth fails without allocating; the schedule saturates. */
static void test_limit(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    zorn_bytes_t full = {.data = (uint8_t *)&full, .len = ZORN_BYTES_MAX, .cap = ZORN_BYTES_MAX};
    CHECK(!zorn_bytes_grow_in(d, &full));
    CHECK(full.len == ZORN_BYTES_MAX && full.cap == ZORN_BYTES_MAX && zorn_domain_count(d) == 0);
    /* Room left below cap: no allocation either. */
    zorn_bytes_t roomy = {.data = (uint8_t *)&roomy, .len = 3, .cap = 4};
    CHECK(zorn_bytes_grow_in(d, &roomy) && roomy.cap == 4 && zorn_domain_count(d) == 0);
    zorn_domain_destroy(d);
}

static void test_clone(void)
{
    zorn_domain_t *a = zorn_domain_create(0), *b = zorn_domain_create(0), *tight = zorn_domain_create(4);
    zorn_bytes_t src = {0}, dst = {.data = (uint8_t *)1, .len = 9, .cap = 9}, empty = {0};
    for (uint32_t i = 0; i < 20; i++) push(a, &src, (uint8_t)i);
    CHECK(zorn_bytes_clone_in(b, &src, &dst));
    CHECK(dst.len == 20 && dst.cap == 20 && dst.data != src.data && !memcmp(dst.data, src.data, 20));
    CHECK(zorn_domain_bytes(b) == 20);
    zorn_bytes_t keep = {.data = (uint8_t *)1, .len = 9, .cap = 9};
    CHECK(!zorn_bytes_clone_in(tight, &src, &keep));
    CHECK(keep.data == (uint8_t *)1 && keep.len == 9 && keep.cap == 9 && zorn_domain_count(tight) == 0);
    zorn_bytes_t none = {.data = (uint8_t *)1, .len = 9, .cap = 9};
    CHECK(zorn_bytes_clone_in(tight, &empty, &none) && none.data == NULL && none.len == 0 && none.cap == 0);
    zorn_bytes_destroy_in(a, &src);
    zorn_bytes_destroy_in(b, &dst);
    zorn_domain_destroy(a);
    zorn_domain_destroy(b);
    zorn_domain_destroy(tight);
}

/* ---- Reflection ------------------------------------------------------------------ */

typedef struct { zorn_bytes_t data; uint8_t tail; zorn_bytes_t pair[2]; } blob_t;
enum { T_U8, T_BYTES, T_PAIR, T_BLOB, T_N };
#define FIELD(T, member, index) {#member, index, (uint32_t)offsetof(T, member)}
static const zorn_field_desc_t blob_fields[] = {
    FIELD(blob_t, data, T_BYTES), FIELD(blob_t, tail, T_U8), FIELD(blob_t, pair, T_PAIR),
};
static const zorn_type_desc_t blob_types[T_N] = {
    [T_U8] = {.kind = ZORN_K_U8, .size = 1, .align = 1, .is_copy = 1, .name = "u8", .type_hash = "u"},
    [T_BYTES] = {.kind = ZORN_K_BYTES, .size = sizeof(zorn_bytes_t), .align = 8, .name = "Bytes", .type_hash = "b"},
    [T_PAIR] = {.kind = ZORN_K_ARRAY, .size = sizeof(zorn_bytes_t[2]), .align = 8, .elem = T_BYTES, .count = 2,
                .name = "[Bytes; 2]", .type_hash = "p"},
    [T_BLOB] = {.kind = ZORN_K_STRUCT, .size = sizeof(blob_t), .align = 8, .count = 3, .fields = blob_fields,
                .name = "Blob", .type_hash = "s"},
};

static void fill(zorn_domain_t *d, zorn_bytes_t *b, const char *bytes, size_t n)
{
    for (size_t i = 0; i < n; i++) push(d, b, (uint8_t)bytes[i]);
}

static void build_blob(zorn_domain_t *d, blob_t *s)
{
    memset(s, 0, sizeof *s);
    fill(d, &s->data, "\x00\x01\xfe\xff\x00", 5);
    s->tail = 7;
    fill(d, &s->pair[1], "\x10", 1);
}

static void expect_json(const blob_t *s, const zorn_reflect_options_t *opts, const char *expected,
                        bool truncated, size_t total)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    CHECK(zorn_reflect_write(blob_types, T_BLOB, s, opts, &j, &page));
    const char *got = zorn_json_data(&j);
    CHECK(got && !strcmp(got, expected));
    if (got && strcmp(got, expected)) fprintf(stderr, "got      %s\nexpected %s\n", got, expected);
    CHECK(page.truncated == truncated && page.has_total && page.total == total);
    zorn_json_destroy(&j);
}

static bool keep_bytes(const zorn_bytes_t *b, void *user)
{
    zorn_domain_keep_block(user, b->data, true);
    return true;
}

static void test_reflect(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    blob_t s;
    build_blob(d, &s);
    expect_json(&s, NULL,
        "{\"data\":{\"len\":5,\"hex\":\"0001feff00\"},\"tail\":7,"
        "\"pair\":[{\"len\":0,\"hex\":\"\"},{\"len\":1,\"hex\":\"10\"}]}", false, 5);
    /* The first container takes offset and limit, counted in bytes. */
    zorn_reflect_options_t page = ZORN_REFLECT_DEFAULTS;
    page.offset = 1;
    page.limit = 3;
    expect_json(&s, &page,
        "{\"data\":{\"len\":5,\"hex\":\"01feff\"},\"tail\":7,"
        "\"pair\":[{\"len\":0,\"hex\":\"\"},{\"len\":1,\"hex\":\"10\"}]}", true, 5);
    page.offset = 9;
    expect_json(&s, &page,
        "{\"data\":{\"len\":5,\"hex\":\"\"},\"tail\":7,"
        "\"pair\":[{\"len\":0,\"hex\":\"\"},{\"len\":1,\"hex\":\"10\"}]}", true, 5);
    zorn_reflect_options_t shallow = ZORN_REFLECT_DEFAULTS;
    shallow.depth = 1;
    expect_json(&s, &shallow, "{\"data\":null,\"tail\":7,\"pair\":null}", true, 5);

    /* Clone: exact bytes in a fresh domain with capacity len; the source is unchanged. */
    zorn_domain_t *c = zorn_domain_create(0);
    blob_t copy;
    CHECK(zorn_reflect_clone(blob_types, T_BLOB, &s, &copy, c));
    CHECK(copy.data.data != s.data.data && copy.data.len == 5 && copy.data.cap == 5);
    CHECK(!memcmp(copy.data.data, "\x00\x01\xfe\xff\x00", 5) && copy.tail == 7);
    CHECK(copy.pair[0].data == NULL && copy.pair[1].len == 1 && copy.pair[1].data[0] == 0x10);
    CHECK(zorn_domain_bytes(c) == 6 && zorn_domain_count(c) == 2);
    const char *why = NULL;
    CHECK(zorn_reflect_validate(blob_types, T_BLOB, &copy, &why));
    zorn_domain_destroy(c);
    /* A clone that does not fit its domain fails; the caller discards the candidate. */
    zorn_domain_t *tight = zorn_domain_create(5);
    CHECK(!zorn_reflect_clone(blob_types, T_BLOB, &s, &copy, tight));
    zorn_domain_destroy(tight);

    /* Validation of the buffer invariants. */
    blob_t bad = s;
    bad.data.len = bad.data.cap + 1;
    CHECK(!zorn_reflect_validate(blob_types, T_BLOB, &bad, &why) && !strcmp(why, "byte length exceeds capacity"));
    bad = s;
    bad.pair[0].cap = 4;
    CHECK(!zorn_reflect_validate(blob_types, T_BLOB, &bad, &why) && !strcmp(why, "invalid byte buffer"));
    CHECK(zorn_reflect_validate(blob_types, T_BLOB, &s, &why));

    /* Reclamation keeps exactly the referenced buffers. */
    zorn_bytes_t orphan = {0};
    fill(d, &orphan, "zz", 2);
    CHECK(zorn_domain_count(d) == 3);
    CHECK(zorn_reflect_walk_owned(blob_types, T_BLOB, &s, NULL, keep_bytes, d));
    CHECK(zorn_domain_release_unkept(d) == 1);
    CHECK(zorn_domain_count(d) == 2);
    zorn_domain_destroy(d);
}

static int visits;
static bool count_bytes(const zorn_bytes_t *b, void *user)
{
    (void)b;
    (void)user;
    ++visits;
    return true;
}

static void test_walk(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    blob_t s;
    build_blob(d, &s);
    visits = 0;
    CHECK(zorn_reflect_walk_owned(blob_types, T_BLOB, &s, NULL, count_bytes, NULL) && visits == 3);
    visits = 0;
    CHECK(zorn_reflect_walk_arenas(blob_types, T_BLOB, &s, NULL, NULL));
    CHECK(visits == 0);
    zorn_domain_destroy(d);
}

/* ---- ZRSTATE1 ---------------------------------------------------------------------- */

typedef struct { unsigned char *data; size_t len, cap; } buf_t;

static bool buf_sink(void *user, const void *bytes, size_t len)
{
    buf_t *b = user;
    if (b->len + len > b->cap) {
        size_t cap = (b->len + len) * 2;
        unsigned char *p = realloc(b->data, cap);
        if (!p) return false;
        b->data = p;
        b->cap = cap;
    }
    memcpy(b->data + b->len, bytes, len);
    b->len += len;
    return true;
}

typedef struct { const unsigned char *data; size_t len; } mem_t;

static bool mem_read_at(void *user, uint64_t offset, void *out, size_t len)
{
    mem_t *m = user;
    if (offset > m->len || len > m->len - offset) return false;
    memcpy(out, m->data + offset, len);
    return true;
}

static const char *const target = "x86_64-unknown-linux-gnu";
static char hash1[65], hash2[65];

static uint32_t crc32_of(const unsigned char *p, size_t n)
{
    uint32_t crc = 0xffffffffu;
    for (size_t i = 0; i < n; i++) {
        crc ^= p[i];
        for (int k = 0; k < 8; k++) crc = (crc >> 1) ^ (0xedb88320u & (0u - (crc & 1u)));
    }
    return ~crc;
}

static void fix_crc(unsigned char *file, size_t len)
{
    uint32_t crc = crc32_of(file, len - 4);
    for (int i = 0; i < 4; i++) file[len - 4 + (size_t)i] = (unsigned char)(crc >> (8 * i));
}

static bool decode(const unsigned char *file, size_t len, const zorn_zornstate_decode_opts_t *opts,
                   blob_t **out, zorn_domain_t **domain, zorn_zornstate_error_t *err)
{
    mem_t m = {file, len};
    zorn_zornstate_reader_t r = {mem_read_at, &m, len};
    zorn_zornstate_anchor_t expect = {target, 1, 1, 7, hash1, hash2};
    void *state = NULL;
    bool ok = zorn_zornstate_decode(&r, &expect, blob_types, T_BLOB, opts, &state, domain, err);
    *out = state;
    return ok;
}

enum { HEADER = 8 + 2 + 24 + 24 + 128 + 8 };
/* data: len 5 + bytes; tail; pair[0]: len 0; pair[1]: len 1 + byte. */
static const unsigned char payload[] = {
    0x05, 0x00, 0x00, 0x00, 0x00, 0x01, 0xfe, 0xff, 0x00,
    0x07,
    0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x10,
};

static void test_zornstate(void)
{
    memset(hash1, '1', 64);
    memset(hash2, '2', 64);
    zorn_domain_t *d = zorn_domain_create(0);
    blob_t s;
    build_blob(d, &s);
    zorn_zornstate_anchor_t anchor = {target, 1, 1, 7, hash1, hash2};
    buf_t file = {0};
    zorn_zornstate_error_t err = {0};
    uint64_t bytes = 0;
    CHECK(zorn_zornstate_encode(blob_types, T_BLOB, &s, &anchor, buf_sink, &file, &bytes, &err));
    CHECK(bytes == file.len && file.len == HEADER + sizeof payload + 4);
    CHECK(file.len > HEADER && !memcmp(file.data + HEADER, payload, sizeof payload));
    CHECK(file.data[HEADER - 8] == sizeof payload);

    /* Capacity and spare bytes are not part of the value. */
    blob_t poisoned = s;
    zorn_bytes_t roomy = {0};
    CHECK(zorn_bytes_reserve_exact_in(d, &roomy, 64));
    memset(roomy.data, 0xee, 64);
    memcpy(roomy.data, s.data.data, 5);
    roomy.len = 5;
    poisoned.data = roomy;
    buf_t again = {0};
    CHECK(zorn_zornstate_encode(blob_types, T_BLOB, &poisoned, &anchor, buf_sink, &again, NULL, &err));
    CHECK(again.len == file.len && !memcmp(again.data, file.data, file.len));
    free(again.data);

    /* Round trip: exact bytes, capacity len, no allocation for the empty buffer. */
    blob_t *r = NULL;
    zorn_domain_t *rd = NULL;
    CHECK(decode(file.data, file.len, NULL, &r, &rd, &err));
    if (r) {
        CHECK(r->data.len == 5 && r->data.cap == 5 && !memcmp(r->data.data, "\x00\x01\xfe\xff\x00", 5));
        CHECK(r->tail == 7 && r->pair[0].data == NULL && r->pair[0].cap == 0);
        CHECK(r->pair[1].len == 1 && r->pair[1].cap == 1 && r->pair[1].data[0] == 0x10);
        CHECK(zorn_domain_count(rd) == 3 && zorn_domain_bytes(rd) == sizeof(blob_t) + 6);
        const char *why = NULL;
        CHECK(zorn_reflect_validate(blob_types, T_BLOB, r, &why));
        zorn_domain_destroy(rd);
    }

    /* Quota: the root fits, the first buffer does not. */
    zorn_zornstate_decode_opts_t tight = {.mem_limit = sizeof(blob_t) + 4};
    CHECK(!decode(file.data, file.len, &tight, &r, &rd, &err) && !strcmp(err.code, "E_OOM"));
    CHECK(r == NULL && rd == NULL);

    /* A length beyond the remaining payload, with a valid CRC, is rejected before allocating. */
    unsigned char *bad = malloc(file.len);
    memcpy(bad, file.data, file.len);
    bad[HEADER] = 0xff;
    bad[HEADER + 1] = 0xff;
    fix_crc(bad, file.len);
    CHECK(!decode(bad, file.len, NULL, &r, &rd, &err) && !strcmp(err.code, "E_CHECKPOINT_INVALID"));
    CHECK(!strcmp(err.reason, "byte buffer length exceeds the payload"));
    /* A length that swallows the following fields runs out of payload. */
    memcpy(bad, file.data, file.len);
    bad[HEADER] = 0x0a;
    fix_crc(bad, file.len);
    CHECK(!decode(bad, file.len, NULL, &r, &rd, &err) && !strcmp(err.code, "E_CHECKPOINT_INVALID"));
    free(bad);

    /* An invalid buffer is refused by the encoder. */
    blob_t invalid = s;
    invalid.pair[0].len = 1;
    buf_t none = {0};
    CHECK(!zorn_zornstate_encode(blob_types, T_BLOB, &invalid, &anchor, buf_sink, &none, NULL, &err));
    CHECK(!strcmp(err.code, "E_STATE_INVALID"));
    free(none.data);
    free(file.data);
    zorn_domain_destroy(d);
}

static void test_seq_growth(void)
{
    typedef struct { _Alignas(64) uint64_t id; } item;
    zorn_domain_t *d = zorn_domain_create(16 * sizeof(item));
    CHECK(d != NULL);
    if (!d) return;
    zorn_seq_t s = {0};
    for (size_t i = 0; i < 16; i++) {
        item *slot = zorn_seq_append_in(d, &s, sizeof(item));
        CHECK(slot && (uintptr_t)slot % _Alignof(item) == 0);
        if (!slot) goto done;
        slot->id = i;
    }
    uint8_t *data = s.data;
    CHECK(!zorn_seq_append_in(d, &s, sizeof(item)));
    CHECK(s.data == data && s.len == 16 && s.cap == 16);
    CHECK(zorn_domain_bytes(d) == 16 * sizeof(item) && zorn_domain_count(d) == 1);
    for (size_t i = 0; i < 16; i++) CHECK(((item *)s.data)[i].id == i);

    CHECK(zorn_domain_set_quota(d, 64 * sizeof(item)));
    /* Cross a page boundary so growth has to allocate a new block. */
    for (size_t i = 16; i < 33; i++) {
        item *slot = zorn_seq_append_in(d, &s, sizeof(item));
        CHECK(slot && (uintptr_t)slot % _Alignof(item) == 0);
        if (!slot) goto done;
        slot->id = i;
    }
    CHECK(zorn_domain_bytes(d) == 64 * sizeof(item) && zorn_domain_count(d) == 1);
    item removed = {.id = UINT64_MAX};
    CHECK(!zorn_seq_remove_in(&s, SIZE_MAX, sizeof(item), &removed) && removed.id == UINT64_MAX);
    CHECK(zorn_seq_remove_in(&s, 2, sizeof(item), &removed) && removed.id == 2 && s.len == 32);
    for (size_t i = 0; i < 32; i++) CHECK(((item *)s.data)[i].id == i + (i >= 2));
    zorn_bytes_destroy_in(d, &s);
    CHECK(zorn_domain_count(d) == 0 && zorn_domain_bytes(d) == 0 && s.data == NULL);
done:
    zorn_domain_destroy(d);
}

int main(void)
{
    test_growth();
    test_quota();
    test_limit();
    test_clone();
    test_reflect();
    test_walk();
    test_zornstate();
    test_seq_growth();
    if (failures) fprintf(stderr, "test_bytes: %d failures\n", failures);
    return failures != 0;
}
