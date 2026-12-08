#define _XOPEN_SOURCE 700
/* Digests and the ZRSTATE1 checkpoint codec (DESIGN.md §7.8). */
#include "zorn_store.h"
#include "zorn_reflect.h"

#include <fcntl.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int failures;
#define CHECK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #cond); \
        ++failures; \
    } \
} while (0)

#define RETIRED (ZORN_ARENA_NIL - 1u)

/* ---- Byte buffers, sinks and readers ------------------------------------------- */

typedef struct {
    unsigned char *data;
    size_t len, cap;
} buf_t;

static bool buf_sink(void *user, const void *bytes, size_t len)
{
    buf_t *b = user;
    if (b->len + len > b->cap) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap < b->len + len) cap *= 2;
        unsigned char *grown = realloc(b->data, cap);
        if (!grown) return false;
        b->data = grown;
        b->cap = cap;
    }
    memcpy(b->data + b->len, bytes, len);
    b->len += len;
    return true;
}

static bool failing_sink(void *user, const void *bytes, size_t len)
{
    (void)user; (void)bytes; (void)len;
    return false;
}

typedef struct {
    const unsigned char *data;
    size_t len;
} mem_t;

static bool mem_read_at(void *user, uint64_t offset, void *out, size_t len)
{
    const mem_t *m = user;
    if (offset > m->len || len > m->len - offset) return false;
    memcpy(out, m->data + offset, len);
    return true;
}

static void put_le(unsigned char *out, uint64_t v, unsigned n)
{
    for (unsigned i = 0; i < n; i++) out[i] = (unsigned char)(v >> (8 * i));
}

static void fix_crc(unsigned char *file, size_t len)
{
    put_le(file + len - 4, zorn_crc32_update(0, file, len - 4), 4);
}

/* ---- 1. SHA-256 ----------------------------------------------------------------- */

static void sha_hex(const void *data, size_t len, char hex[65])
{
    zorn_sha256_t s;
    unsigned char d[32];
    zorn_sha256_init(&s);
    zorn_sha256_update(&s, data, len);
    zorn_sha256_final(&s, d);
    zorn_sha256_hex(d, hex);
}

static void test_sha256(void)
{
    char hex[65];
    sha_hex("", 0, hex);
    CHECK(!strcmp(hex, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"));
    sha_hex("abc", 3, hex);
    CHECK(!strcmp(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    const char *m448 = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    sha_hex(m448, strlen(m448), hex);
    CHECK(!strcmp(hex, "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"));
    CHECK(strlen(hex) == 64);
    for (size_t i = 0; i < 64; i++)
        CHECK((hex[i] >= '0' && hex[i] <= '9') || (hex[i] >= 'a' && hex[i] <= 'f'));

    enum { MILLION = 1000000 };
    unsigned char *a = malloc(MILLION);
    CHECK(a != NULL);
    if (!a) return;
    memset(a, 'a', MILLION);
    char one[65];
    sha_hex(a, MILLION, one);
    CHECK(!strcmp(one, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"));
    static const size_t chunks[] = {1, 3, 7, 55, 56, 63, 64, 65, 127, 1000, 4093};
    for (size_t c = 0; c < sizeof(chunks) / sizeof(chunks[0]); c++) {
        zorn_sha256_t s;
        unsigned char d[32];
        zorn_sha256_init(&s);
        for (size_t at = 0; at < MILLION;) {
            size_t take = MILLION - at < chunks[c] ? MILLION - at : chunks[c];
            zorn_sha256_update(&s, a + at, take);
            at += take;
        }
        zorn_sha256_final(&s, d);
        zorn_sha256_hex(d, hex);
        CHECK(!strcmp(hex, one));
    }
    /* Every short length, one-shot against byte-at-a-time. */
    for (size_t len = 0; len < 200; len++) {
        char ref[65];
        sha_hex(a, len, ref);
        zorn_sha256_t s;
        unsigned char d[32];
        zorn_sha256_init(&s);
        for (size_t i = 0; i < len; i++) zorn_sha256_update(&s, a + i, 1);
        zorn_sha256_final(&s, d);
        zorn_sha256_hex(d, hex);
        CHECK(!strcmp(hex, ref));
    }
    free(a);
}

/* ---- 2. CRC-32 ------------------------------------------------------------------ */

static void test_crc32(void)
{
    const char *s = "123456789";
    CHECK(zorn_crc32_update(0, s, 9) == 0xcbf43926u);
    CHECK(zorn_crc32_update(0, s, 0) == 0);
    for (size_t split = 0; split <= 9; split++)
        CHECK(zorn_crc32_update(zorn_crc32_update(0, s, split), s + split, 9 - split) == 0xcbf43926u);
}

/* ---- 3. Golden fixture ---------------------------------------------------------- */

typedef struct { uint8_t tag; uint32_t value; } opt_u32;
typedef struct {
    float z;
    uint16_t matrix[2][2];
    opt_u32 maybe;
    zorn_arena_t empty;
    zorn_arena_t slots;
} golden_t;

enum { G_F32, G_U16, G_ROW, G_MATRIX, G_U32, G_OPT, G_U8, G_EMPTY, G_SLOTS, G_ROOT, G_N };
#define FIELD(T, member, index) {#member, index, (uint32_t)offsetof(T, member)}
static const zorn_field_desc_t golden_fields[] = {
    FIELD(golden_t, z, G_F32), FIELD(golden_t, matrix, G_MATRIX), FIELD(golden_t, maybe, G_OPT),
    FIELD(golden_t, empty, G_EMPTY), FIELD(golden_t, slots, G_SLOTS),
};
static const zorn_type_desc_t golden_types[G_N] = {
    [G_F32] = {.kind = ZORN_K_F32, .size = 4, .align = 4, .is_copy = 1},
    [G_U16] = {.kind = ZORN_K_U16, .size = 2, .align = 2, .is_copy = 1},
    [G_ROW] = {.kind = ZORN_K_ARRAY, .size = 4, .align = 2, .is_copy = 1, .elem = G_U16, .count = 2},
    [G_MATRIX] = {.kind = ZORN_K_ARRAY, .size = 8, .align = 2, .is_copy = 1, .elem = G_ROW, .count = 2},
    [G_U32] = {.kind = ZORN_K_U32, .size = 4, .align = 4, .is_copy = 1},
    [G_OPT] = {.kind = ZORN_K_OPTION, .size = sizeof(opt_u32), .align = _Alignof(opt_u32),
               .is_copy = 1, .elem = G_U32, .payload_offset = offsetof(opt_u32, value)},
    [G_U8] = {.kind = ZORN_K_U8, .size = 1, .align = 1, .is_copy = 1},
    [G_EMPTY] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = G_U8},
    [G_SLOTS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = G_U16},
    [G_ROOT] = {.kind = ZORN_K_STRUCT, .size = sizeof(golden_t), .align = _Alignof(golden_t),
                .count = 5, .fields = golden_fields},
};

static char hash1[65], hash2[65], hash3[65];
static const char *const target = "x86_64-unknown-linux-gnu";

static zorn_zornstate_anchor_t golden_anchor(void)
{
    return (zorn_zornstate_anchor_t){target, 1, 1, 7, hash1, hash2};
}

enum { GOLDEN_LEN = 253, PAYLOAD_LEN = 55, PAYLOAD_OFF = 8 + 2 + 24 + 24 + 128 + 8 };

static const unsigned char golden_payload[PAYLOAD_LEN] = {
    0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
    0x04, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
    0x03, 0x00, 0x00, 0x00, 0x34, 0x12,
    0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xfe, 0xff, 0xff, 0xff,
};

/* Payload offsets used by the negative fixtures. */
enum {
    P_TAG = 12, P_SLOTS_HIGH = 21, P_SLOTS_FREE_HEAD = 25, P_SLOTS_GENS = 29,
    P_SLOT0_GEN = 29, P_SLOT0_LINK = 33, P_SLOT1_GEN = 37, P_SLOT2_LINK = 47, P_SLOT3_GEN = 51
};

static void golden_expected(unsigned char out[GOLDEN_LEN])
{
    size_t at = 0;
    memcpy(out + at, "ZRSTATE1", 8); at += 8;
    put_le(out + at, 24, 2); at += 2;
    memcpy(out + at, target, 24); at += 24;
    put_le(out + at, 1, 8); at += 8;
    put_le(out + at, 1, 8); at += 8;
    put_le(out + at, 7, 8); at += 8;
    memset(out + at, '1', 64); at += 64;
    memset(out + at, '2', 64); at += 64;
    put_le(out + at, PAYLOAD_LEN, 8); at += 8;
    CHECK(at == PAYLOAD_OFF);
    memcpy(out + at, golden_payload, PAYLOAD_LEN); at += PAYLOAD_LEN;
    static const unsigned char trailer[4] = {0x61, 0x5c, 0xe2, 0x11};
    memcpy(out + at, trailer, 4); at += 4;
    CHECK(at == GOLDEN_LEN);
}

static void build_golden(zorn_domain_t *d, golden_t *g)
{
    memset(g, 0, sizeof(*g));
    g->z = -0.0f;
    g->matrix[0][0] = 1; g->matrix[0][1] = 2; g->matrix[1][0] = 3; g->matrix[1][1] = 4;
    g->maybe.tag = 0;
    zorn_arena_init_in(&g->empty, 1, 1);
    zorn_arena_init_in(&g->slots, 2, 2);
    zorn_arena_t *a = &g->slots;
    a->cap = 8;
    a->slots = zorn_domain_alloc(d, (size_t)a->cap * a->stride, a->align);
    a->gens = zorn_domain_alloc(d, (size_t)a->cap * sizeof(uint32_t), _Alignof(uint32_t));
    CHECK(a->slots && a->gens);
    a->high = 4;
    a->len = 1;
    a->free_head = 2;
    const uint32_t gens[8] = {2, 3, 4, RETIRED, 0, 0, 0, 0};
    memcpy(a->gens, gens, sizeof(gens));
    uint32_t nil = ZORN_ARENA_NIL, zero = 0;
    uint16_t value = 0x1234;
    memcpy(zorn_arena_slot(a, 0), &nil, 4);
    memcpy(zorn_arena_slot(a, 1), &value, 2);
    memcpy(zorn_arena_slot(a, 2), &zero, 4);
}

/* The same value with every unused native byte set to 0xA5 and both buffers
 * of slots at new addresses. */
static void build_poisoned(zorn_domain_t *d, const golden_t *src, golden_t *g)
{
    memset(g, 0xA5, sizeof(*g));
    g->z = src->z;
    memcpy(g->matrix, src->matrix, sizeof(g->matrix));
    g->maybe.tag = 0; /* value and padding stay poisoned */
    g->empty = src->empty;
    g->slots = src->slots;
    zorn_arena_t *a = &g->slots;
    a->slots = zorn_domain_alloc(d, (size_t)a->cap * a->stride, a->align);
    a->gens = zorn_domain_alloc(d, (size_t)a->cap * sizeof(uint32_t), _Alignof(uint32_t));
    CHECK(a->slots && a->gens);
    CHECK(a->slots != src->slots.slots && a->gens != src->slots.gens);
    memset(a->slots, 0xA5, (size_t)a->cap * a->stride);
    memcpy(a->gens, src->slots.gens, (size_t)a->cap * sizeof(uint32_t));
    memcpy(zorn_arena_slot(a, 0), zorn_arena_slot(&src->slots, 0), 4);
    memcpy(zorn_arena_slot(a, 1), zorn_arena_slot(&src->slots, 1), 2);
    memcpy(zorn_arena_slot(a, 2), zorn_arena_slot(&src->slots, 2), 4);
}

static bool encode(const zorn_type_desc_t *types, uint32_t type, const void *state,
                   const zorn_zornstate_anchor_t *anchor, buf_t *out, zorn_zornstate_error_t *err)
{
    out->len = 0;
    uint64_t bytes = 0;
    bool ok = zorn_zornstate_encode(types, type, state, anchor, buf_sink, out, &bytes, err);
    if (ok) CHECK(bytes == out->len);
    return ok;
}

typedef struct {
    uint32_t calls, deny;
    size_t sizes[16];
} hook_t;

static bool hook(void *user, uint32_t index, size_t bytes)
{
    hook_t *h = user;
    CHECK(index == h->calls);
    if (h->calls < 16) h->sizes[h->calls] = bytes;
    h->calls++;
    return index != h->deny;
}

static bool decode_mem(const unsigned char *data, size_t len, const zorn_zornstate_anchor_t *expect,
                       const zorn_type_desc_t *types, uint32_t type,
                       const zorn_zornstate_decode_opts_t *opts, void **state, zorn_domain_t **domain,
                       zorn_zornstate_error_t *err)
{
    mem_t m = {data, len};
    zorn_zornstate_reader_t r = {mem_read_at, &m, len};
    *state = (void *)1;
    *domain = (zorn_domain_t *)1;
    bool ok = zorn_zornstate_decode(&r, expect, types, type, opts, state, domain, err);
    if (!ok) CHECK(*state == NULL && *domain == NULL);
    return ok;
}

static golden_t live;
static buf_t live_check;

static void check_live_unchanged(const unsigned char *expected)
{
    zorn_zornstate_error_t err;
    zorn_zornstate_anchor_t anchor = golden_anchor();
    CHECK(encode(golden_types, G_ROOT, &live, &anchor, &live_check, &err));
    CHECK(live_check.len == GOLDEN_LEN && !memcmp(live_check.data, expected, GOLDEN_LEN));
}

/* Decoding with types[type] must fail with code after at most max_allocs native
 * allocations (UINT32_MAX: any number). label names the case in the report. */
static void expect_reject_at(int line, const char *label, const zorn_type_desc_t *types,
                             uint32_t type, const unsigned char *data, size_t len,
                             const zorn_zornstate_anchor_t *expect, const char *code,
                             uint32_t max_allocs)
{
    hook_t h = {.deny = UINT32_MAX};
    zorn_zornstate_decode_opts_t opts = {.may_alloc = hook, .user = &h};
    void *state;
    zorn_domain_t *domain;
    zorn_zornstate_error_t err = {0};
    bool ok = decode_mem(data, len, expect, types, type, &opts, &state, &domain, &err);
    if (ok || !err.code || strcmp(err.code, code) || h.calls > max_allocs) {
        fprintf(stderr, "%s:%d: [%s] expected %s (at most %u allocations), got %s (%s), "
                "%u allocations\n", __FILE__, line, label, code, max_allocs,
                ok ? "success" : err.code, err.reason ? err.reason : "", h.calls);
        ++failures;
    }
    if (ok) zorn_domain_destroy(domain);
}
#define EXPECT_REJECT(label, types, type, data, len, expect, code, max_allocs) \
    expect_reject_at(__LINE__, label, types, type, data, len, expect, code, max_allocs)

/* Decoding the golden types must fail with code; with alloc_free, before any allocation. */
#define EXPECT_FAIL(data, len, expect, code, alloc_free) \
    expect_reject_at(__LINE__, "golden", golden_types, G_ROOT, data, len, expect, code, \
                     (alloc_free) ? 0 : UINT32_MAX)

static void check_restored_allocations(golden_t *g, zorn_domain_t *d)
{
    const char *why = NULL;
    CHECK(zorn_reflect_validate(golden_types, G_ROOT, g, &why));
    CHECK(g->slots.cap == 8 && g->slots.high == 4 && g->slots.len == 1 && g->slots.free_head == 2);
    CHECK(g->empty.cap == 0 && g->empty.slots == NULL && g->empty.gens == NULL &&
          g->empty.free_head == ZORN_ARENA_NIL);
    CHECK(g->maybe.tag == 0 && g->maybe.value == 0);
    CHECK(signbit(g->z) && g->z == 0.0f);
    CHECK(g->matrix[1][0] == 3);
    static const uint32_t want[3][2] = {{2, 5}, {0, 3}, {4, 1}};
    for (size_t i = 0; i < 3; i++) {
        uint16_t v = (uint16_t)(0x100 + i);
        zorn_handle_t h;
        CHECK(zorn_arena_alloc_in(d, &g->slots, &v, sizeof(v), &h));
        CHECK(h.index == want[i][0] && h.gen == want[i][1]);
    }
    CHECK(zorn_reflect_validate(golden_types, G_ROOT, g, &why));
}

static void test_golden(void)
{
    unsigned char expected[GOLDEN_LEN];
    golden_expected(expected);
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    golden_t g, poisoned;
    build_golden(d, &g);
    const char *why = NULL;
    CHECK(zorn_reflect_validate(golden_types, G_ROOT, &g, &why));
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_zornstate_error_t err;
    uint64_t m = 0;
    CHECK(zorn_zornstate_payload_size(golden_types, G_ROOT, &g, &m, &err) && m == PAYLOAD_LEN);
    buf_t file = {0}, again = {0};
    CHECK(encode(golden_types, G_ROOT, &g, &anchor, &file, &err));
    CHECK(file.len == GOLDEN_LEN && !memcmp(file.data, expected, GOLDEN_LEN));

    build_poisoned(d, &g, &poisoned);
    CHECK(zorn_reflect_validate(golden_types, G_ROOT, &poisoned, &why));
    CHECK(encode(golden_types, G_ROOT, &poisoned, &anchor, &again, &err));
    CHECK(again.len == GOLDEN_LEN && !memcmp(again.data, expected, GOLDEN_LEN));

    /* Encoder errors. */
    zorn_zornstate_anchor_t bad = anchor;
    bad.ir_hash = "1111";
    CHECK(!encode(golden_types, G_ROOT, &g, &bad, &again, &err) &&
          !strcmp(err.code, "E_CHECKPOINT_INVALID"));
    bad = anchor;
    bad.target = NULL;
    CHECK(!encode(golden_types, G_ROOT, &g, &bad, &again, &err) &&
          !strcmp(err.code, "E_CHECKPOINT_INVALID"));
    CHECK(!zorn_zornstate_encode(golden_types, G_ROOT, &g, &anchor, failing_sink, NULL, NULL, &err) &&
          !strcmp(err.code, "E_IO"));
    golden_t broken = g;
    broken.maybe.tag = 2;
    CHECK(!encode(golden_types, G_ROOT, &broken, &anchor, &again, &err) &&
          !strcmp(err.code, "E_STATE_INVALID"));
    CHECK(!zorn_zornstate_payload_size(golden_types, G_ROOT, &broken, &m, &err) &&
          !strcmp(err.code, "E_STATE_INVALID"));

    /* In-memory decode. */
    void *state;
    zorn_domain_t *dd;
    CHECK(decode_mem(file.data, file.len, &anchor, golden_types, G_ROOT, NULL, &state, &dd, &err));
    if (state && dd) {
        CHECK(zorn_domain_count(dd) == 3);
        check_restored_allocations(state, dd);
        zorn_domain_destroy(dd);
    }

    /* File decode through the fd reader. */
    const char *tmp = getenv("TMPDIR");
    char dir[4096], path[4200];
    snprintf(dir, sizeof(dir), "%s/zornstate-XXXXXX", tmp && *tmp ? tmp : "/tmp");
    CHECK(mkdtemp(dir) != NULL);
    snprintf(path, sizeof(path), "%s/1.zornstate", dir);
    int fd = open(path, O_RDWR | O_CREAT | O_EXCL, 0600);
    CHECK(fd >= 0);
    if (fd >= 0) {
        CHECK(write(fd, file.data, file.len) == (ssize_t)file.len);
        zorn_zornstate_reader_t r;
        CHECK(zorn_zornstate_fd_reader(fd, &r) && r.size == GOLDEN_LEN);
        state = NULL;
        dd = NULL;
        CHECK(zorn_zornstate_decode(&r, &anchor, golden_types, G_ROOT, NULL, &state, &dd, &err));
        if (state && dd) {
            check_restored_allocations(state, dd);
            zorn_domain_destroy(dd);
        }
        close(fd);
    }
    int dfd = open(dir, O_RDONLY);
    zorn_zornstate_reader_t r;
    CHECK(dfd >= 0 && !zorn_zornstate_fd_reader(dfd, &r));
    if (dfd >= 0) close(dfd);
    CHECK(!zorn_zornstate_fd_reader(-1, &r));
    unlink(path);
    rmdir(dir);

    free(file.data);
    free(again.data);
    zorn_domain_destroy(d);
}

/* ---- 4. Negative fixtures ------------------------------------------------------- */

static void test_negative(void)
{
    unsigned char good[GOLDEN_LEN], f[GOLDEN_LEN + 1];
    golden_expected(good);
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    build_golden(d, &live);
    check_live_unchanged(good);

    /* Cut off the last payload byte: m unchanged, then m and CRC adjusted. */
    memcpy(f, good, GOLDEN_LEN);
    memmove(f + PAYLOAD_OFF + PAYLOAD_LEN - 1, f + PAYLOAD_OFF + PAYLOAD_LEN, 4);
    EXPECT_FAIL(f, GOLDEN_LEN - 1, &anchor, "E_CHECKPOINT_INVALID", true);
    put_le(f + PAYLOAD_OFF - 8, PAYLOAD_LEN - 1, 8);
    fix_crc(f, GOLDEN_LEN - 1);
    EXPECT_FAIL(f, GOLDEN_LEN - 1, &anchor, "E_CHECKPOINT_INVALID", false);

    /* m = UINT64_MAX, with and without a recomputed CRC. */
    memcpy(f, good, GOLDEN_LEN);
    put_le(f + PAYLOAD_OFF - 8, UINT64_MAX, 8);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", true);
    fix_crc(f, GOLDEN_LEN);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", true);

    /* One appended byte. */
    memcpy(f, good, GOLDEN_LEN);
    f[GOLDEN_LEN] = 0;
    EXPECT_FAIL(f, GOLDEN_LEN + 1, &anchor, "E_CHECKPOINT_INVALID", true);

    /* With a recomputed CRC: option tag 2, high NIL. */
    memcpy(f, good, GOLDEN_LEN);
    f[PAYLOAD_OFF + P_TAG] = 2;
    fix_crc(f, GOLDEN_LEN);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", false);
    memcpy(f, good, GOLDEN_LEN);
    put_le(f + PAYLOAD_OFF + P_SLOTS_HIGH, ZORN_ARENA_NIL, 4);
    fix_crc(f, GOLDEN_LEN);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", false);
    /* Broken free lists, one labelled case each: test_codec_reject. */

    /* Bad magic, other target (in the file or in the expectation). */
    memcpy(f, good, GOLDEN_LEN);
    f[7] = '2';
    fix_crc(f, GOLDEN_LEN);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", true);
    memcpy(f, good, GOLDEN_LEN);
    f[10] = 'y';
    fix_crc(f, GOLDEN_LEN);
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_TARGET", true);
    zorn_zornstate_anchor_t other = anchor;
    other.target = "aarch64-unknown-linux-gnu";
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_TARGET", true);
    other.target = "x86_64-unknown-linux-gnux";
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_TARGET", true);

    /* Every anchor field. */
    other = anchor; other.commit_id = 2;
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);
    other = anchor; other.gen = 2;
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);
    other = anchor; other.tick = 8;
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);
    other = anchor; other.ir_hash = hash3;
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);
    other = anchor; other.state_type_hash = hash3;
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);
    other = anchor; other.state_type_hash = "22";
    EXPECT_FAIL(good, GOLDEN_LEN, &other, "E_CHECKPOINT_INVALID", true);

    /* CRC mismatch. */
    memcpy(f, good, GOLDEN_LEN);
    f[PAYLOAD_OFF + 41] ^= 1;
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", true);
    memcpy(f, good, GOLDEN_LEN);
    f[GOLDEN_LEN - 1] ^= 0x80;
    EXPECT_FAIL(f, GOLDEN_LEN, &anchor, "E_CHECKPOINT_INVALID", true);

    /* Every truncation. */
    for (size_t len = 0; len < GOLDEN_LEN; len++)
        EXPECT_FAIL(good, len, &anchor, "E_CHECKPOINT_INVALID", true);

    /* A reader that fails is an I/O error. */
    {
        mem_t m = {good, GOLDEN_LEN - 10};
        zorn_zornstate_reader_t r = {mem_read_at, &m, GOLDEN_LEN};
        void *state;
        zorn_domain_t *dom;
        zorn_zornstate_error_t err;
        CHECK(!zorn_zornstate_decode(&r, &anchor, golden_types, G_ROOT, NULL, &state, &dom, &err) &&
              !strcmp(err.code, "E_IO") && !state && !dom);
    }

    check_live_unchanged(good);
    free(live_check.data);
    live_check = (buf_t){0};
    zorn_domain_destroy(d);
}

/* ---- 5. Quota and allocation failures ------------------------------------------- */

static void test_quota(void)
{
    unsigned char good[GOLDEN_LEN];
    golden_expected(good);
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    build_golden(d, &live);

    const size_t root = sizeof(golden_t), slots = 8 * 4, gens = 8 * 4;
    void *state;
    zorn_domain_t *dom;
    zorn_zornstate_error_t err;
    hook_t h = {.deny = UINT32_MAX};
    zorn_zornstate_decode_opts_t opts = {.mem_limit = root - 1};
    CHECK(!decode_mem(good, GOLDEN_LEN, &anchor, golden_types, G_ROOT, &opts, &state, &dom, &err) &&
          !strcmp(err.code, "E_OOM"));
    opts.mem_limit = root + slots + gens - 1;
    CHECK(!decode_mem(good, GOLDEN_LEN, &anchor, golden_types, G_ROOT, &opts, &state, &dom, &err) &&
          !strcmp(err.code, "E_OOM"));
    opts = (zorn_zornstate_decode_opts_t){.mem_limit = root + slots + gens, .may_alloc = hook,
                                      .user = &h};
    CHECK(decode_mem(good, GOLDEN_LEN, &anchor, golden_types, G_ROOT, &opts, &state, &dom, &err));
    CHECK(h.calls == 3 && h.sizes[0] == root && h.sizes[1] == slots && h.sizes[2] == gens);
    if (dom) {
        CHECK(zorn_domain_bytes(dom) == root + slots + gens);
        zorn_domain_destroy(dom);
    }
    for (uint32_t deny = 0; deny < 3; deny++) {
        h = (hook_t){.deny = deny};
        opts = (zorn_zornstate_decode_opts_t){.may_alloc = hook, .user = &h};
        CHECK(!decode_mem(good, GOLDEN_LEN, &anchor, golden_types, G_ROOT, &opts, &state, &dom,
                          &err) && !strcmp(err.code, "E_OOM") && h.calls == deny + 1);
    }
    check_live_unchanged(good);
    free(live_check.data);
    live_check = (buf_t){0};
    zorn_domain_destroy(d);
}

/* ---- 6. Round trip of a richer state -------------------------------------------- */

typedef struct { int8_t a; int16_t b; int32_t c; int64_t d; } ints_t;
typedef struct { uint8_t a; uint16_t b; uint32_t c; uint64_t d; size_t e; } uints_t;
typedef struct { float f; double g; } floats_t;
typedef struct { bool flag; uint32_t color; zorn_handle_t h; } item_t;
typedef struct { uint8_t tag; item_t value; } opt_item_t;
typedef struct { uint8_t tag; double value; } opt_f64_t;
typedef struct { ints_t i; uints_t u; floats_t fl; } inner_t;
typedef struct {
    bool on;
    inner_t inner;
    item_t items[3];
    opt_item_t some, none;
    opt_f64_t real;
    zorn_arena_t numbers;
    uint32_t color;
    zorn_arena_t things;
} rich_t;

enum {
    R_BOOL, R_I8, R_I16, R_I32, R_I64, R_U8, R_U16, R_U32, R_U64, R_USIZE, R_F32, R_F64,
    R_COLOR, R_HANDLE, R_INTS, R_UINTS, R_FLOATS, R_INNER, R_ITEM, R_ITEMS, R_OPT_ITEM,
    R_OPT_F64, R_NUMBERS, R_THINGS, R_ROOT, R_N
};
static const char *const colors[] = {"red", "green", "blue"};
static const zorn_field_desc_t ints_fields[] = {
    FIELD(ints_t, a, R_I8), FIELD(ints_t, b, R_I16), FIELD(ints_t, c, R_I32), FIELD(ints_t, d, R_I64),
};
static const zorn_field_desc_t uints_fields[] = {
    FIELD(uints_t, a, R_U8), FIELD(uints_t, b, R_U16), FIELD(uints_t, c, R_U32),
    FIELD(uints_t, d, R_U64), FIELD(uints_t, e, R_USIZE),
};
static const zorn_field_desc_t floats_fields[] = {FIELD(floats_t, f, R_F32), FIELD(floats_t, g, R_F64)};
static const zorn_field_desc_t inner_fields[] = {
    FIELD(inner_t, i, R_INTS), FIELD(inner_t, u, R_UINTS), FIELD(inner_t, fl, R_FLOATS),
};
static const zorn_field_desc_t item_fields[] = {
    FIELD(item_t, flag, R_BOOL), FIELD(item_t, color, R_COLOR), FIELD(item_t, h, R_HANDLE),
};
static const zorn_field_desc_t rich_fields[] = {
    FIELD(rich_t, on, R_BOOL), FIELD(rich_t, inner, R_INNER), FIELD(rich_t, items, R_ITEMS),
    FIELD(rich_t, some, R_OPT_ITEM), FIELD(rich_t, none, R_OPT_ITEM), FIELD(rich_t, real, R_OPT_F64),
    FIELD(rich_t, numbers, R_NUMBERS), FIELD(rich_t, color, R_COLOR), FIELD(rich_t, things, R_THINGS),
};
#define SCALAR(K, T) {.kind = K, .size = sizeof(T), .align = _Alignof(T), .is_copy = 1}
#define STRUCT(T, F, copy) {.kind = ZORN_K_STRUCT, .size = sizeof(T), .align = _Alignof(T), \
    .is_copy = copy, .count = sizeof(F) / sizeof(F[0]), .fields = F}
static const zorn_type_desc_t rich_types[R_N] = {
    [R_BOOL] = SCALAR(ZORN_K_BOOL, bool), [R_I8] = SCALAR(ZORN_K_I8, int8_t),
    [R_I16] = SCALAR(ZORN_K_I16, int16_t), [R_I32] = SCALAR(ZORN_K_I32, int32_t),
    [R_I64] = SCALAR(ZORN_K_I64, int64_t), [R_U8] = SCALAR(ZORN_K_U8, uint8_t),
    [R_U16] = SCALAR(ZORN_K_U16, uint16_t), [R_U32] = SCALAR(ZORN_K_U32, uint32_t),
    [R_U64] = SCALAR(ZORN_K_U64, uint64_t), [R_USIZE] = SCALAR(ZORN_K_USIZE, size_t),
    [R_F32] = SCALAR(ZORN_K_F32, float), [R_F64] = SCALAR(ZORN_K_F64, double),
    [R_COLOR] = {.kind = ZORN_K_ENUM, .size = 4, .align = 4, .is_copy = 1, .count = 3,
                 .variants = colors},
    [R_HANDLE] = {.kind = ZORN_K_HANDLE, .size = 8, .align = 4, .is_copy = 1, .elem = R_ITEM},
    [R_INTS] = STRUCT(ints_t, ints_fields, 1),
    [R_UINTS] = STRUCT(uints_t, uints_fields, 1),
    [R_FLOATS] = STRUCT(floats_t, floats_fields, 1),
    [R_INNER] = STRUCT(inner_t, inner_fields, 1),
    [R_ITEM] = STRUCT(item_t, item_fields, 1),
    [R_ITEMS] = {.kind = ZORN_K_ARRAY, .size = sizeof(item_t[3]), .align = _Alignof(item_t),
                 .is_copy = 1, .elem = R_ITEM, .count = 3},
    [R_OPT_ITEM] = {.kind = ZORN_K_OPTION, .size = sizeof(opt_item_t), .align = _Alignof(opt_item_t),
                    .is_copy = 1, .elem = R_ITEM, .payload_offset = offsetof(opt_item_t, value)},
    [R_OPT_F64] = {.kind = ZORN_K_OPTION, .size = sizeof(opt_f64_t), .align = _Alignof(opt_f64_t),
                   .is_copy = 1, .elem = R_F64, .payload_offset = offsetof(opt_f64_t, value)},
    [R_NUMBERS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = R_U64},
    [R_THINGS] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = R_ITEM},
    [R_ROOT] = STRUCT(rich_t, rich_fields, 0),
};

static float f32_bits(uint32_t bits) { float f; memcpy(&f, &bits, 4); return f; }
static double f64_bits(uint64_t bits) { double f; memcpy(&f, &bits, 8); return f; }

static void build_rich(zorn_domain_t *d, rich_t *s)
{
    memset(s, 0x5A, sizeof(*s)); /* padding is garbage */
    s->on = true;
    s->inner.i = (ints_t){INT8_MIN, -2, INT32_MAX, INT64_MIN};
    s->inner.u = (uints_t){UINT8_MAX, 0xbeef, 0xdeadbeefu, UINT64_MAX - 1, (size_t)1 << 40};
    s->inner.fl.f = f32_bits(0x7fc12345u);
    s->inner.fl.g = -0.0;
    for (uint32_t i = 0; i < 3; i++)
        s->items[i] = (item_t){i == 1, i, {100 + i, 2 * i + 1}};
    s->some.tag = 1;
    s->some.value = (item_t){false, 2, {7, 9}};
    s->none.tag = 0;
    s->real.tag = 1;
    s->real.value = f64_bits(0x7ff80000000abcdeull);
    s->color = 1;

    zorn_arena_init_in(&s->numbers, sizeof(uint64_t), _Alignof(uint64_t));
    zorn_handle_t h[12];
    for (uint64_t i = 0; i < 10; i++) {
        uint64_t v = i * 0x0101010101010101ull;
        CHECK(zorn_arena_alloc_in(d, &s->numbers, &v, sizeof(v), &h[i]));
    }
    CHECK(s->numbers.cap == 16);
    /* Retire slot 5, then free 1, 7, 3: free list 3 -> 7 -> 1. */
    s->numbers.gens[5] = RETIRED - 1;
    CHECK(zorn_arena_free_in(&s->numbers, (zorn_handle_t){5, RETIRED - 1}));
    CHECK(zorn_arena_free_in(&s->numbers, h[1]));
    CHECK(zorn_arena_free_in(&s->numbers, h[7]));
    CHECK(zorn_arena_free_in(&s->numbers, h[3]));
    /* Reuse 3 once more so it has a higher generation, and free it again. */
    uint64_t v = 33;
    zorn_handle_t again;
    CHECK(zorn_arena_alloc_in(d, &s->numbers, &v, sizeof(v), &again) && again.index == 3);
    CHECK(zorn_arena_free_in(&s->numbers, again));

    zorn_arena_init_in(&s->things, sizeof(item_t), _Alignof(item_t));
    for (uint32_t i = 0; i < 6; i++) {
        item_t it = {i & 1, i % 3, {i, i + 1}};
        CHECK(zorn_arena_alloc_in(d, &s->things, &it, sizeof(it), &h[i]));
    }
    CHECK(zorn_arena_free_in(&s->things, h[0]));
    CHECK(zorn_arena_free_in(&s->things, h[4]));
    s->things.gens[2] = RETIRED - 1;
    CHECK(zorn_arena_free_in(&s->things, (zorn_handle_t){2, RETIRED - 1}));
    /* Poison free-slot tails and spare slots. */
    for (uint32_t i = 0; i < s->things.cap; i++) {
        if (!(s->things.gens[i] & 1u))
            memset((unsigned char *)zorn_arena_slot(&s->things, i) + 4, 0xA5, s->things.stride - 4);
    }
}

static char *dump(const zorn_type_desc_t *types, uint32_t type, const void *state)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    zorn_reflect_options_t opts = {.limit = 1000, .depth = SIZE_MAX};
    CHECK(zorn_reflect_write(types, type, state, &opts, &j, &page));
    const char *data = zorn_json_data(&j);
    char *copy = data ? strdup(data) : NULL;
    zorn_json_destroy(&j);
    return copy;
}

static void test_round_trip(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    rich_t s;
    build_rich(d, &s);
    const char *why = NULL;
    CHECK(zorn_reflect_validate(rich_types, R_ROOT, &s, &why));
    zorn_zornstate_anchor_t anchor = {"riscv64gc-unknown-linux-gnu", 42, 9, 123456789, hash3, hash1};
    zorn_zornstate_error_t err;
    buf_t first = {0}, second = {0};
    CHECK(encode(rich_types, R_ROOT, &s, &anchor, &first, &err));
    void *state = NULL;
    zorn_domain_t *dd = NULL;
    CHECK(decode_mem(first.data, first.len, &anchor, rich_types, R_ROOT, NULL, &state, &dd, &err));
    if (!state || !dd) {
        free(first.data);
        zorn_domain_destroy(d);
        return;
    }
    rich_t *r = state;
    CHECK(zorn_reflect_validate(rich_types, R_ROOT, r, &why));
    CHECK(zorn_domain_count(dd) == 5);
    CHECK(encode(rich_types, R_ROOT, r, &anchor, &second, &err));
    CHECK(first.len == second.len && !memcmp(first.data, second.data, first.len));

    uint32_t fbits;
    uint64_t dbits;
    memcpy(&fbits, &r->inner.fl.f, 4);
    CHECK(fbits == 0x7fc12345u);
    CHECK(r->inner.fl.g == 0.0 && signbit(r->inner.fl.g));
    memcpy(&dbits, &r->real.value, 8);
    CHECK(dbits == 0x7ff80000000abcdeull);
    CHECK(r->none.tag == 0 && r->none.value.color == 0 && r->none.value.h.gen == 0);
    CHECK(r->numbers.cap == s.numbers.cap && r->numbers.high == s.numbers.high &&
          r->numbers.len == s.numbers.len && r->numbers.free_head == s.numbers.free_head);
    CHECK(r->things.cap == s.things.cap && r->things.free_head == s.things.free_head);

    char *a = dump(rich_types, R_ROOT, &s), *b = dump(rich_types, R_ROOT, r);
    CHECK(a && b && !strcmp(a, b));
    free(a);
    free(b);

    for (int i = 0; i < 3; i++) {
        uint64_t v = 1000 + (uint64_t)i;
        zorn_handle_t x, y;
        CHECK(zorn_arena_alloc_in(d, &s.numbers, &v, sizeof(v), &x));
        CHECK(zorn_arena_alloc_in(dd, &r->numbers, &v, sizeof(v), &y));
        CHECK(x.index == y.index && x.gen == y.gen);
        item_t it = {true, 2, {1, 1}};
        CHECK(zorn_arena_alloc_in(d, &s.things, &it, sizeof(it), &x));
        CHECK(zorn_arena_alloc_in(dd, &r->things, &it, sizeof(it), &y));
        CHECK(x.index == y.index && x.gen == y.gen);
    }
    CHECK(encode(rich_types, R_ROOT, &s, &anchor, &first, &err));
    CHECK(encode(rich_types, R_ROOT, r, &anchor, &second, &err));
    CHECK(first.len == second.len && !memcmp(first.data, second.data, first.len));

    free(first.data);
    free(second.data);
    zorn_domain_destroy(dd);
    zorn_domain_destroy(d);
}

/* ---- 7. Single-byte mutations of the golden payload ----------------------------- */

static void test_mutations(void)
{
    unsigned char good[GOLDEN_LEN], f[GOLDEN_LEN];
    golden_expected(good);
    zorn_zornstate_anchor_t anchor = golden_anchor();
    unsigned decoded = 0, rejected = 0;
    for (size_t at = PAYLOAD_OFF; at < PAYLOAD_OFF + PAYLOAD_LEN; at++) {
        for (unsigned v = 0; v < 256; v++) {
            if (v == good[at]) continue;
            memcpy(f, good, GOLDEN_LEN);
            f[at] = (unsigned char)v;
            fix_crc(f, GOLDEN_LEN);
            void *state;
            zorn_domain_t *dd;
            zorn_zornstate_error_t err = {0};
            zorn_zornstate_decode_opts_t opts = {.mem_limit = (v & 1) ? 4096 : 0};
            if (decode_mem(f, GOLDEN_LEN, &anchor, golden_types, G_ROOT, &opts, &state, &dd, &err)) {
                const char *why = NULL;
                CHECK(zorn_reflect_validate(golden_types, G_ROOT, state, &why));
                buf_t out = {0};
                CHECK(encode(golden_types, G_ROOT, state, &anchor, &out, &err));
                CHECK(out.len == GOLDEN_LEN && !memcmp(out.data, f, GOLDEN_LEN));
                free(out.data);
                zorn_domain_destroy(dd);
                ++decoded;
            } else {
                CHECK(err.code && (!strcmp(err.code, "E_CHECKPOINT_INVALID") ||
                                   !strcmp(err.code, "E_OOM")));
                ++rejected;
            }
        }
    }
    CHECK(decoded > 0 && rejected > 0);
}

/* ---- 8. Semantic rejection with a valid CRC (coverage row codec.reject) --------- */

typedef struct {
    const char *label;
    size_t at;      /* payload offset of the u32 to overwrite */
    uint32_t value;
    uint32_t max_allocs;
} patch_u32_t;

static void reject_golden_patches(const patch_u32_t *cases, size_t n)
{
    unsigned char good[GOLDEN_LEN], f[GOLDEN_LEN];
    golden_expected(good);
    zorn_zornstate_anchor_t anchor = golden_anchor();
    for (size_t i = 0; i < n; i++) {
        memcpy(f, good, GOLDEN_LEN);
        put_le(f + PAYLOAD_OFF + cases[i].at, cases[i].value, 4);
        fix_crc(f, GOLDEN_LEN);
        EXPECT_REJECT(cases[i].label, golden_types, G_ROOT, f, GOLDEN_LEN, &anchor,
                      "E_CHECKPOINT_INVALID", cases[i].max_allocs);
    }
}

static uint32_t get_u32(const unsigned char *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static void test_codec_reject(void)
{
    /* Golden layout the cases rely on: slots has high 4, free list 2 -> 0 -> NIL,
     * slot 1 occupied, slot 3 retired. */
    unsigned char good[GOLDEN_LEN];
    golden_expected(good);
    const unsigned char *gp = good + PAYLOAD_OFF;
    CHECK(get_u32(gp + P_SLOTS_HIGH) == 4 && get_u32(gp + P_SLOTS_FREE_HEAD) == 2);
    CHECK(get_u32(gp + P_SLOT0_GEN) == 2 && get_u32(gp + P_SLOT0_LINK) == ZORN_ARENA_NIL);
    CHECK(get_u32(gp + P_SLOT1_GEN) == 3 && get_u32(gp + P_SLOT2_LINK) == 0);
    CHECK(get_u32(gp + P_SLOT3_GEN) == RETIRED);

    /* high against the bytes left after the arena header: each slot carries at
     * least its 4-byte generation, so high may not exceed remaining / 4. Above
     * that bound the decoder rejects before allocating the arena buffers (only
     * the root block, allocation 0, exists). */
    const uint32_t remaining = PAYLOAD_LEN - P_SLOTS_GENS;
    const patch_u32_t high_cases[] = {
        {"codec.reject/arena-high-NIL", P_SLOTS_HIGH, ZORN_ARENA_NIL, 1},
        {"codec.reject/arena-high-beyond-generations (remaining/4 + 1)", P_SLOTS_HIGH,
         remaining / 4 + 1, 1},
        {"codec.reject/arena-high-beyond-generations (0x7fffffff)", P_SLOTS_HIGH, 0x7fffffffu, 1},
        {"codec.reject/arena-high-beyond-generations (RETIRED)", P_SLOTS_HIGH, RETIRED, 1},
        /* At the bound the header check passes; the slots are then truncated. */
        {"codec.reject/arena-high-at-bound-truncated (remaining/4)", P_SLOTS_HIGH,
         remaining / 4, UINT32_MAX},
    };
    reject_golden_patches(high_cases, sizeof(high_cases) / sizeof(high_cases[0]));

    const patch_u32_t gen_cases[] = {
        {"codec.reject/gen-0-below-high (reusable slot 0)", P_SLOT0_GEN, 0, UINT32_MAX},
        {"codec.reject/gen-NIL-below-high (reusable slot 0)", P_SLOT0_GEN, ZORN_ARENA_NIL, UINT32_MAX},
        {"codec.reject/gen-0-below-high (occupied slot 1)", P_SLOT1_GEN, 0, UINT32_MAX},
        {"codec.reject/gen-NIL-below-high (occupied slot 1)", P_SLOT1_GEN, ZORN_ARENA_NIL, UINT32_MAX},
        {"codec.reject/gen-0-below-high (retired slot 3)", P_SLOT3_GEN, 0, UINT32_MAX},
        {"codec.reject/gen-NIL-below-high (retired slot 3)", P_SLOT3_GEN, ZORN_ARENA_NIL, UINT32_MAX},
    };
    reject_golden_patches(gen_cases, sizeof(gen_cases) / sizeof(gen_cases[0]));

    const patch_u32_t link_cases[] = {
        {"codec.reject/free-link-cycle (slot 2 -> 2)", P_SLOT2_LINK, 2, UINT32_MAX},
        {"codec.reject/free-link-cycle (2 -> 0 -> 2)", P_SLOT0_LINK, 2, UINT32_MAX},
        {"codec.reject/free-link-omitted (slot 2 -> NIL skips slot 0)", P_SLOT2_LINK,
         ZORN_ARENA_NIL, UINT32_MAX},
        {"codec.reject/free-link-omitted (free_head NIL)", P_SLOTS_FREE_HEAD, ZORN_ARENA_NIL,
         UINT32_MAX},
        {"codec.reject/free-link-omitted (free_head 0 skips slot 2)", P_SLOTS_FREE_HEAD, 0,
         UINT32_MAX},
        {"codec.reject/free-link-out-of-range (slot 2 -> high)", P_SLOT2_LINK, 4, UINT32_MAX},
        {"codec.reject/free-link-out-of-range (slot 2 -> 0xfffffff0)", P_SLOT2_LINK, 0xfffffff0u,
         UINT32_MAX},
        {"codec.reject/free-link-out-of-range (free_head high)", P_SLOTS_FREE_HEAD, 4, UINT32_MAX},
        {"codec.reject/free-link-occupied (slot 2 -> occupied 1)", P_SLOT2_LINK, 1, UINT32_MAX},
        {"codec.reject/free-link-occupied (free_head occupied 1)", P_SLOTS_FREE_HEAD, 1,
         UINT32_MAX},
        {"codec.reject/free-link-retired (slot 2 -> retired 3)", P_SLOT2_LINK, 3, UINT32_MAX},
        {"codec.reject/free-link-retired (free_head retired 3)", P_SLOTS_FREE_HEAD, 3, UINT32_MAX},
    };
    reject_golden_patches(link_cases, sizeof(link_cases) / sizeof(link_cases[0]));

    /* Bools and enums: the rich state. Payload offsets: on (bool) at 0, then
     * inner (15 + 23 + 12 bytes), then items[i] of 13 bytes each (flag, color,
     * handle). */
    enum { RP_ON = 0, RP_ITEM0 = 1 + 15 + 23 + 12, RP_ITEM_LEN = 1 + 4 + 8 };
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    rich_t s;
    build_rich(d, &s);
    zorn_zornstate_anchor_t anchor = {"riscv64gc-unknown-linux-gnu", 42, 9, 123456789, hash3, hash1};
    zorn_zornstate_error_t err;
    buf_t file = {0};
    CHECK(encode(rich_types, R_ROOT, &s, &anchor, &file, &err));
    const size_t pay = 8 + 2 + strlen(anchor.target) + 24 + 128 + 8;
    unsigned char *f = malloc(file.len);
    CHECK(f != NULL && file.len > pay + RP_ITEM0 + 2 * RP_ITEM_LEN);
    if (f && file.len > pay + RP_ITEM0 + 2 * RP_ITEM_LEN) {
        const unsigned char *rp = file.data + pay;
        CHECK(rp[RP_ON] == 1);                                       /* s.on */
        CHECK(rp[RP_ITEM0] == 0 && get_u32(rp + RP_ITEM0 + 1) == 0); /* items[0] */
        CHECK(rp[RP_ITEM0 + RP_ITEM_LEN] == 1 &&                     /* items[1] */
              get_u32(rp + RP_ITEM0 + RP_ITEM_LEN + 1) == 1);
        static const struct { const char *label; size_t at; unsigned width; uint32_t value;
                              uint32_t max_allocs; } cases[] = {
            {"codec.reject/bool-not-0-or-1 (root bool = 2)", RP_ON, 1, 2, 1},
            {"codec.reject/bool-not-0-or-1 (root bool = 0xff)", RP_ON, 1, 0xff, 1},
            {"codec.reject/bool-not-0-or-1 (items[0].flag = 2)", RP_ITEM0, 1, 2, 1},
            {"codec.reject/enum-discriminant-out-of-range (= count)", RP_ITEM0 + 1, 4, 3, 1},
            {"codec.reject/enum-discriminant-out-of-range (0xffffffff)", RP_ITEM0 + 1, 4,
             UINT32_MAX, 1},
            {"codec.reject/enum-discriminant-out-of-range (0x101)", RP_ITEM0 + 1, 4, 0x101, 1},
        };
        for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
            memcpy(f, file.data, file.len);
            put_le(f + pay + cases[i].at, cases[i].value, cases[i].width);
            fix_crc(f, file.len);
            EXPECT_REJECT(cases[i].label, rich_types, R_ROOT, f, file.len, &anchor,
                          "E_CHECKPOINT_INVALID", cases[i].max_allocs);
        }
        /* Controls: the largest valid values decode. */
        static const struct { size_t at; unsigned width; uint32_t value; } valid[] = {
            {RP_ON, 1, 0}, {RP_ITEM0, 1, 1}, {RP_ITEM0 + 1, 4, 2},
        };
        for (size_t i = 0; i < sizeof(valid) / sizeof(valid[0]); i++) {
            memcpy(f, file.data, file.len);
            put_le(f + pay + valid[i].at, valid[i].value, valid[i].width);
            fix_crc(f, file.len);
            void *state;
            zorn_domain_t *dd;
            CHECK(decode_mem(f, file.len, &anchor, rich_types, R_ROOT, NULL, &state, &dd, &err));
            if (dd) zorn_domain_destroy(dd);
        }
    }
    free(f);
    free(file.data);
    zorn_domain_destroy(d);
}

/* ---- 9. Capacity sizing and candidate disposal (codec.allocate-gate) ------------ */

typedef struct { zorn_arena_t a; } cap_root_t;
enum { C_U16, C_ARENA, C_ROOT, C_N };
static const zorn_field_desc_t cap_fields[] = {FIELD(cap_root_t, a, C_ARENA)};
static const zorn_type_desc_t cap_types[C_N] = {
    [C_U16] = SCALAR(ZORN_K_U16, uint16_t),
    [C_ARENA] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = C_U16},
    [C_ROOT] = STRUCT(cap_root_t, cap_fields, 0),
};

/* Private decoder arithmetic; a wire fixture here would need billions of slots. */
uint32_t zorn_zornstate_arena_sizes(uint32_t high, uint32_t stride, size_t *slots, size_t *gens);
bool zorn_zornstate_charge_fits(size_t charge, size_t bytes, size_t limit);

static void test_capacity_saturation(void)
{
    static const struct {
        uint32_t high, cap;
        size_t slots, gens;
    } cases[] = {
        {0x40000000, 0x40000000, 0x200000000, 0x100000000},
        {0x40000001, 0x80000000, 0x400000000, 0x200000000},
        {0x80000000, 0x80000000, 0x400000000, 0x200000000},
        {0x80000001, 0xfffffffe, 0x7fffffff0, 0x3fffffff8},
        {0xfffffffe, 0xfffffffe, 0x7fffffff0, 0x3fffffff8},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        size_t slots = 0, gens = 0;
        CHECK(zorn_zornstate_arena_sizes(cases[i].high, 8, &slots, &gens) == cases[i].cap);
        CHECK(slots == cases[i].slots && gens == cases[i].gens);
        size_t root = sizeof(cap_root_t), limit = root + cases[i].slots + cases[i].gens;
        CHECK(zorn_zornstate_charge_fits(root, slots, limit - 1));
        CHECK(zorn_zornstate_charge_fits(root + slots, gens, limit));
        CHECK(!zorn_zornstate_charge_fits(root + slots, gens, limit - 1));
        CHECK(zorn_zornstate_charge_fits(SIZE_MAX - gens, gens, 0));
        CHECK(!zorn_zornstate_charge_fits(SIZE_MAX - gens + 1, gens, 0));
    }
}

/* An arena of high occupied u16 slots in a source buffer of src_cap slots (the
 * source capacity is not on the wire and must not influence the decoded one). */
static void check_capacity(zorn_domain_t *d, uint32_t high, uint32_t src_cap, uint32_t want_cap)
{
    char label[96];
    snprintf(label, sizeof(label), "codec.allocate-gate/capacity (high %u -> cap %u)", high,
             want_cap);
    cap_root_t src;
    zorn_arena_init_in(&src.a, sizeof(uint16_t), _Alignof(uint16_t));
    zorn_arena_t *a = &src.a;
    a->cap = src_cap;
    a->slots = zorn_domain_alloc(d, (size_t)src_cap * a->stride, a->align);
    a->gens = zorn_domain_alloc(d, (size_t)src_cap * sizeof(uint32_t), _Alignof(uint32_t));
    CHECK(a->slots && a->gens);
    if (!a->slots || !a->gens) return;
    memset(a->gens, 0, (size_t)src_cap * sizeof(uint32_t));
    for (uint32_t i = 0; i < high; i++) {
        uint16_t v = (uint16_t)(0x700 + i);
        a->gens[i] = 1;
        memcpy(zorn_arena_slot(a, i), &v, sizeof(v));
    }
    a->high = a->len = high;
    const char *why = NULL;
    CHECK(zorn_reflect_validate(cap_types, C_ROOT, &src, &why));

    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_zornstate_error_t err;
    buf_t file = {0};
    CHECK(encode(cap_types, C_ROOT, &src, &anchor, &file, &err));
    hook_t h = {.deny = UINT32_MAX};
    zorn_zornstate_decode_opts_t opts = {.may_alloc = hook, .user = &h};
    void *state = NULL;
    zorn_domain_t *dd = NULL;
    bool ok = decode_mem(file.data, file.len, &anchor, cap_types, C_ROOT, &opts, &state, &dd,
                         &err);
    const zorn_arena_t *r = ok ? &((const cap_root_t *)state)->a : NULL;
    bool good = ok && r->cap == want_cap && r->high == high && r->len == high &&
                r->free_head == ZORN_ARENA_NIL && r->stride == 4;
    if (good && want_cap == 0) {
        good = r->slots == NULL && r->gens == NULL && h.calls == 1 &&
               zorn_domain_count(dd) == 1 && zorn_domain_bytes(dd) == sizeof(cap_root_t);
    } else if (good) {
        size_t buf = (size_t)want_cap * 4;
        good = r->slots && r->gens && h.calls == 3 && h.sizes[0] == sizeof(cap_root_t) &&
               h.sizes[1] == buf && h.sizes[2] == buf && zorn_domain_count(dd) == 3 &&
               zorn_domain_bytes(dd) == sizeof(cap_root_t) + 2 * buf;
        for (uint32_t i = 0; good && i < want_cap; i++) {
            uint16_t v = 0;
            if (i < high) memcpy(&v, zorn_arena_slot(r, i), sizeof(v));
            good = i < high ? r->gens[i] == 1 && v == 0x700 + i : r->gens[i] == 0;
        }
    }
    if (!good) {
        fprintf(stderr, "%s:%d: [%s] failed: ok %d, cap %u, high %u, %u allocations\n",
                __FILE__, __LINE__, label, ok, r ? r->cap : 0, r ? r->high : 0, h.calls);
        ++failures;
    }
    if (dd) zorn_domain_destroy(dd);
    free(file.data);
}

/* A failed decode returns NULL outputs (decode_mem checks), E_OOM, and leaves
 * the caller's domain untouched. The candidate domain is destroyed inside the
 * decoder; that every candidate allocation is released is proven by the
 * LeakSanitizer run of `make asan`, which fails on any leaked block. */
static void expect_oom_at(int line, const char *label, const zorn_type_desc_t *types, uint32_t type,
                          const buf_t *file, const zorn_zornstate_anchor_t *anchor, size_t mem_limit,
                          uint32_t deny, uint32_t want_calls, zorn_domain_t *live_domain)
{
    size_t bytes = zorn_domain_bytes(live_domain), count = zorn_domain_count(live_domain);
    hook_t h = {.deny = deny};
    zorn_zornstate_decode_opts_t opts = {.mem_limit = mem_limit, .may_alloc = hook, .user = &h};
    void *state;
    zorn_domain_t *dd;
    zorn_zornstate_error_t err = {0};
    bool ok = decode_mem(file->data, file->len, anchor, types, type, &opts, &state, &dd, &err);
    if (ok || !err.code || strcmp(err.code, "E_OOM") || state || dd || h.calls != want_calls ||
        zorn_domain_bytes(live_domain) != bytes || zorn_domain_count(live_domain) != count) {
        fprintf(stderr, "%s:%d: [%s] expected E_OOM after %u allocation attempts, got %s, %u\n",
                __FILE__, line, label, want_calls, ok ? "success" : err.code, h.calls);
        ++failures;
    }
    if (ok) zorn_domain_destroy(dd);
}
#define EXPECT_OOM(label, types, type, file, anchor, limit, deny, calls, live) \
    expect_oom_at(__LINE__, label, types, type, file, anchor, limit, deny, calls, live)

static void test_allocate_gate(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    check_capacity(d, 0, 8, 0);
    check_capacity(d, 1, 64, 8);
    check_capacity(d, 8, 64, 8);
    check_capacity(d, 9, 64, 16);
    check_capacity(d, 16, 64, 16);
    check_capacity(d, 17, 64, 32);
    test_capacity_saturation();

    /* Golden: root, slots, gens. */
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_zornstate_error_t err;
    unsigned char good[GOLDEN_LEN];
    golden_expected(good);
    build_golden(d, &live);
    const buf_t golden = {good, GOLDEN_LEN, GOLDEN_LEN};
    const size_t charge = sizeof(golden_t) + 8 * 4 + 8 * 4;
    EXPECT_OOM("codec.allocate-gate/golden-quota-one-byte-under", golden_types, G_ROOT, &golden,
               &anchor, charge - 1, UINT32_MAX, 2, d);
    EXPECT_OOM("codec.allocate-gate/golden-second-arena-buffer-fails", golden_types, G_ROOT,
               &golden, &anchor, 0, 2, 3, d);
    check_live_unchanged(good);

    /* Rich: root, numbers (slots, gens), things (slots, gens). Measure the full
     * charge from a successful decode, then fail one byte under it and on the
     * second buffer of the second arena, after four allocations succeeded. */
    rich_t s;
    build_rich(d, &s);
    zorn_zornstate_anchor_t ranchor = {"riscv64gc-unknown-linux-gnu", 42, 9, 123456789, hash3, hash1};
    buf_t file = {0};
    CHECK(encode(rich_types, R_ROOT, &s, &ranchor, &file, &err));
    void *state = NULL;
    zorn_domain_t *dd = NULL;
    size_t full = 0;
    CHECK(decode_mem(file.data, file.len, &ranchor, rich_types, R_ROOT, NULL, &state, &dd, &err));
    if (dd) {
        CHECK(zorn_domain_count(dd) == 5);
        full = zorn_domain_bytes(dd);
        zorn_domain_destroy(dd);
    }
    CHECK(full > sizeof(rich_t));
    EXPECT_OOM("codec.allocate-gate/rich-quota-one-byte-under", rich_types, R_ROOT, &file,
               &ranchor, full - 1, UINT32_MAX, 4, d);
    EXPECT_OOM("codec.allocate-gate/rich-second-buffer-of-second-arena-fails", rich_types,
               R_ROOT, &file, &ranchor, 0, 4, 5, d);
    EXPECT_OOM("codec.allocate-gate/rich-second-buffer-of-first-arena-fails", rich_types, R_ROOT,
               &file, &ranchor, 0, 2, 3, d);
    /* The exact charge is enough. */
    {
        zorn_zornstate_decode_opts_t opts = {.mem_limit = full};
        CHECK(decode_mem(file.data, file.len, &ranchor, rich_types, R_ROOT, &opts, &state, &dd,
                         &err));
        if (dd) zorn_domain_destroy(dd);
    }
    free(file.data);
    free(live_check.data);
    live_check = (buf_t){0};
    zorn_domain_destroy(d);
}

/* ---- 10. Payload enums (DESIGN.md §10.6.3) --------------------------------------- */

/* enum ParseResult { Ok(i64), Err(usize) }, enum Jobs { Empty, Queue(Arena<u32>) },
 * enum Flag { Clear, Set(bool) }, laid out as generated C declares them. */
typedef struct { uint32_t tag; union { int64_t v0; uint64_t v1; } payload; } pe_parse_t;
typedef struct { uint32_t tag; union { zorn_arena_t v1; } payload; } pe_jobs_t;
typedef struct { uint32_t tag; union { uint8_t v1; } payload; } pe_flag_t;
typedef struct { pe_parse_t r; pe_jobs_t q; pe_flag_t f; pe_parse_t e; } pe_root_t;
enum { E_I64, E_USIZE, E_U32, E_BOOL, E_ARENA, E_PARSE, E_JOBS, E_FLAG, E_ROOT, E_N };
static const char *const pe_parse_names[] = {"Ok", "Err"};
static const char *const pe_jobs_names[] = {"Empty", "Queue"};
static const char *const pe_flag_names[] = {"Clear", "Set"};
static const zorn_field_desc_t pe_parse_variants[] = {{"Ok", E_I64, 8}, {"Err", E_USIZE, 8}};
static const zorn_field_desc_t pe_jobs_variants[] = {{"Empty", UINT32_MAX, 8}, {"Queue", E_ARENA, 8}};
static const zorn_field_desc_t pe_flag_variants[] = {{"Clear", UINT32_MAX, 4}, {"Set", E_BOOL, 4}};
static const zorn_field_desc_t pe_root_fields[] = {
    FIELD(pe_root_t, r, E_PARSE), FIELD(pe_root_t, q, E_JOBS), FIELD(pe_root_t, f, E_FLAG),
    FIELD(pe_root_t, e, E_PARSE),
};
static const zorn_type_desc_t pe_types[E_N] = {
    [E_I64] = SCALAR(ZORN_K_I64, int64_t), [E_USIZE] = SCALAR(ZORN_K_USIZE, size_t),
    [E_U32] = SCALAR(ZORN_K_U32, uint32_t), [E_BOOL] = SCALAR(ZORN_K_BOOL, bool),
    [E_ARENA] = {.kind = ZORN_K_ARENA, .size = sizeof(zorn_arena_t), .align = 8, .elem = E_U32},
    [E_PARSE] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 16, .align = 8, .is_copy = 1, .count = 2,
                 .payload_offset = 8, .fields = pe_parse_variants, .variants = pe_parse_names},
    [E_JOBS] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 48, .align = 8, .count = 2,
                .payload_offset = 8, .fields = pe_jobs_variants, .variants = pe_jobs_names},
    [E_FLAG] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = 8, .align = 4, .is_copy = 1, .count = 2,
                .payload_offset = 4, .fields = pe_flag_variants, .variants = pe_flag_names},
    [E_ROOT] = STRUCT(pe_root_t, pe_root_fields, 0),
};
_Static_assert(sizeof(pe_parse_t) == 16 && offsetof(pe_parse_t, payload) == 8, "ParseResult");
_Static_assert(sizeof(pe_jobs_t) == 48 && offsetof(pe_jobs_t, payload) == 8, "Jobs");
_Static_assert(sizeof(pe_flag_t) == 8 && offsetof(pe_flag_t, payload) == 4, "Flag");

/* Wire offsets in the payload of the Queue state: r (4 + 8), q (4 + 8 + 3 slots
 * of 8), f (4 + 1), e (4 + 8). */
enum { PE_R_TAG = 0, PE_Q_TAG = 12, PE_Q_HIGH = 16, PE_F_TAG = 48, PE_F_BOOL = 52, PE_E_TAG = 53,
       PE_QUEUE_LEN = 65, PE_EMPTY_LEN = 12 + 4 + 4 + 12 };

/* garbage fills every byte the value does not define, inactive payloads included. */
static void build_pe(zorn_domain_t *d, pe_root_t *s, bool queue, unsigned char garbage)
{
    memset(s, garbage, sizeof(*s));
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
        CHECK(zorn_arena_alloc_in(d, a, &v, sizeof(v), &h[i]));
    }
    CHECK(zorn_arena_free_in(a, h[1]));
}

static void test_payload_enum(void)
{
    zorn_domain_t *d = zorn_domain_create(0);
    CHECK(d != NULL);
    if (!d) return;
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_zornstate_error_t err;
    pe_root_t s, a, b;
    build_pe(d, &s, true, 0xA5);
    const char *why = NULL;
    CHECK(zorn_reflect_validate(pe_types, E_ROOT, &s, &why));

    /* Round trip of the owned payload: discriminant, then the active arena. */
    buf_t first = {0}, second = {0};
    CHECK(encode(pe_types, E_ROOT, &s, &anchor, &first, &err));
    CHECK(first.len == PAYLOAD_OFF + PE_QUEUE_LEN + 4);
    const unsigned char *wp = first.data + PAYLOAD_OFF;
    CHECK(get_u32(wp + PE_R_TAG) == 0 && get_u32(wp + PE_Q_TAG) == 1 && get_u32(wp + PE_Q_HIGH) == 3);
    CHECK(get_u32(wp + PE_F_TAG) == 1 && wp[PE_F_BOOL] == 1 && get_u32(wp + PE_E_TAG) == 1);
    void *state = NULL;
    zorn_domain_t *dd = NULL;
    CHECK(decode_mem(first.data, first.len, &anchor, pe_types, E_ROOT, NULL, &state, &dd, &err));
    if (state && dd) {
        pe_root_t *r = state;
        CHECK(zorn_reflect_validate(pe_types, E_ROOT, r, &why));
        CHECK(zorn_domain_count(dd) == 3); /* root, slots, generations */
        CHECK(r->q.payload.v1.slots != s.q.payload.v1.slots);
        char *x = dump(pe_types, E_ROOT, &s), *y = dump(pe_types, E_ROOT, r);
        CHECK(x && y && !strcmp(x, y));
        CHECK(x && strstr(x, "\"q\":{\"Queue\":{\"len\":2,"));
        free(x);
        free(y);
        CHECK(encode(pe_types, E_ROOT, r, &anchor, &second, &err));
        CHECK(first.len == second.len && !memcmp(first.data, second.data, first.len));
        zorn_domain_destroy(dd);
    }

    /* Inactive payload bytes are never written: unit variants with different
     * garbage encode identically, and decode as zero. */
    build_pe(d, &a, false, 0xA5);
    build_pe(d, &b, false, 0x5A);
    CHECK(encode(pe_types, E_ROOT, &a, &anchor, &first, &err));
    CHECK(encode(pe_types, E_ROOT, &b, &anchor, &second, &err));
    CHECK(first.len == PAYLOAD_OFF + PE_EMPTY_LEN + 4);
    CHECK(first.len == second.len && !memcmp(first.data, second.data, first.len));
    state = NULL;
    dd = NULL;
    CHECK(decode_mem(first.data, first.len, &anchor, pe_types, E_ROOT, NULL, &state, &dd, &err));
    if (state && dd) {
        const pe_root_t *r = state;
        static const unsigned char zero[sizeof(zorn_arena_t)];
        CHECK(r->q.tag == 0 && !memcmp(&r->q.payload, zero, sizeof(r->q.payload)));
        CHECK(r->f.tag == 0 && r->f.payload.v1 == 0 && r->e.payload.v1 == 7);
        CHECK(zorn_domain_count(dd) == 1);
        char *x = dump(pe_types, E_ROOT, r);
        CHECK(x && !strcmp(x, "{\"r\":{\"Ok\":-5},\"q\":\"Empty\",\"f\":\"Clear\",\"e\":{\"Err\":7}}"));
        free(x);
        zorn_domain_destroy(dd);
    }

    /* An invalid discriminant cannot be encoded. */
    a.q.tag = 2;
    CHECK(!encode(pe_types, E_ROOT, &a, &anchor, &first, &err) && !strcmp(err.code, "E_STATE_INVALID"));
    CHECK(err.reason && !strcmp(err.reason, "invalid enum discriminant"));

    /* Decoding rejects a discriminant >= count and an invalid active payload,
     * also after an active arena was allocated (allocations 1 and 2). */
    CHECK(encode(pe_types, E_ROOT, &s, &anchor, &first, &err));
    static const struct { const char *label; size_t at; unsigned width; uint32_t value;
                          uint32_t max_allocs; } cases[] = {
        {"codec.reject/payload-enum-discriminant (r = count)", PE_R_TAG, 4, 2, 1},
        {"codec.reject/payload-enum-discriminant (q = count)", PE_Q_TAG, 4, 2, 1},
        {"codec.reject/payload-enum-discriminant (q = 0xffffffff)", PE_Q_TAG, 4, UINT32_MAX, 1},
        {"codec.reject/payload-enum-active-payload (f.Set = 2)", PE_F_BOOL, 1, 2, 3},
        {"codec.reject/payload-enum-discriminant (e = count, after the arena)", PE_E_TAG, 4, 2, 3},
        {"codec.reject/payload-enum-unit-variant (q = Empty reads the arena header as f)", PE_Q_TAG, 4, 0, 1},
    };
    unsigned char *f = malloc(first.len);
    CHECK(f != NULL);
    for (size_t i = 0; f && i < sizeof(cases) / sizeof(cases[0]); i++) {
        memcpy(f, first.data, first.len);
        put_le(f + PAYLOAD_OFF + cases[i].at, cases[i].value, cases[i].width);
        fix_crc(f, first.len);
        EXPECT_REJECT(cases[i].label, pe_types, E_ROOT, f, first.len, &anchor,
                      "E_CHECKPOINT_INVALID", cases[i].max_allocs);
    }
    free(f);
    free(first.data);
    free(second.data);
    zorn_arena_destroy_in(d, &s.q.payload.v1);
    CHECK(zorn_domain_count(d) == 0);
    zorn_domain_destroy(d);
}

typedef struct { uint64_t id; bool valid; zorn_seq_t items; } seq_row_t;
enum { Q_U64, Q_BOOL, Q_ITEMS, Q_ROW, Q_ROWS, Q_N };
static const zorn_field_desc_t seq_row_fields[] = {
    FIELD(seq_row_t, id, Q_U64), FIELD(seq_row_t, valid, Q_BOOL), FIELD(seq_row_t, items, Q_ITEMS),
};
static const zorn_type_desc_t seq_types[Q_N] = {
    [Q_U64] = SCALAR(ZORN_K_U64, uint64_t), [Q_BOOL] = SCALAR(ZORN_K_BOOL, bool),
    [Q_ITEMS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = Q_U64},
    [Q_ROW] = STRUCT(seq_row_t, seq_row_fields, 0),
    [Q_ROWS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .align = 8, .elem = Q_ROW},
};

static void test_seq_checkpoint(void)
{
    const uint64_t id = UINT64_C(0x1122334455667788);
    uint64_t item = UINT64_C(0x67452301efcdab89);
    seq_row_t rows[] = {
        {.id = id, .valid = true, .items = {.data = (uint8_t *)&item, .len = 1, .cap = 1}},
        {.id = 7},
    };
    zorn_seq_t outer = {.data = (uint8_t *)rows, .len = 2, .cap = 2};
    buf_t file = {0};
    zorn_zornstate_anchor_t anchor = golden_anchor();
    zorn_zornstate_error_t err;
    CHECK(encode(seq_types, Q_ROWS, &outer, &anchor, &file, &err));
    /* Count, id, bool, nested count and item, then id, bool and empty count. No padding. */
    static const unsigned char expected[] = {
        2, 0, 0, 0, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 1, 1, 0, 0, 0,
        0x89, 0xab, 0xcd, 0xef, 1, 0x23, 0x45, 0x67, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    };
    CHECK(file.len == PAYLOAD_OFF + sizeof(expected) + 4);
    if (file.len != PAYLOAD_OFF + sizeof(expected) + 4) { free(file.data); return; }
    CHECK(!memcmp(file.data + PAYLOAD_OFF, expected, sizeof(expected)));
    void *state;
    zorn_domain_t *domain;
    const size_t charge = sizeof(outer) + sizeof(rows) + sizeof(item);
    hook_t h = {.deny = UINT32_MAX};
    zorn_zornstate_decode_opts_t opts = {.mem_limit = charge, .may_alloc = hook, .user = &h};
    CHECK(decode_mem(file.data, file.len, &anchor, seq_types, Q_ROWS, &opts, &state, &domain, &err));
    if (domain) {
        const zorn_seq_t *s = state;
        const seq_row_t *r = (const seq_row_t *)s->data;
        CHECK(s->len == 2 && s->cap == 2 && zorn_domain_bytes(domain) == charge);
        CHECK(r[0].id == id && r[0].valid && r[0].items.len == 1 && r[0].items.cap == 1);
        CHECK((uintptr_t)r[0].items.data % _Alignof(uint64_t) == 0);
        CHECK(*(const uint64_t *)r[0].items.data == item && r[1].id == 7 && !r[1].valid);
        CHECK(r[1].items.data == NULL && r[1].items.len == 0 && r[1].items.cap == 0);
        zorn_domain_destroy(domain);
    }
    CHECK(h.calls == 3 && h.sizes[0] == sizeof(outer) && h.sizes[1] == sizeof(rows) &&
          h.sizes[2] == sizeof(item));
    for (uint32_t deny = 0; deny < 3; deny++) {
        h = (hook_t){.deny = deny};
        CHECK(!decode_mem(file.data, file.len, &anchor, seq_types, Q_ROWS, &opts, &state, &domain,
                          &err) && !strcmp(err.code, "E_OOM") && h.calls == deny + 1);
        if (domain) zorn_domain_destroy(domain);
    }
    h = (hook_t){.deny = UINT32_MAX};
    opts.mem_limit = charge - 1;
    CHECK(!decode_mem(file.data, file.len, &anchor, seq_types, Q_ROWS, &opts, &state, &domain, &err) &&
          !strcmp(err.code, "E_OOM") && h.calls == 2);
    if (domain) zorn_domain_destroy(domain);

    static const struct { unsigned at, value; uint32_t max_allocs; } invalid[] = {
        {0, 3, 1}, /* len cannot fit even the shortest rows */
        {13, 4, 2}, /* nested len cannot fit its u64s */
        {33, 2, 3}, /* invalid bool after nested allocations */
        {0, 1, 3}, /* trailing bytes, even though first row is valid */
    };
    for (size_t i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++) {
        unsigned char *p = file.data + PAYLOAD_OFF;
        memcpy(p, expected, sizeof(expected));
        p[invalid[i].at] = (unsigned char)invalid[i].value;
        fix_crc(file.data, file.len);
        EXPECT_REJECT("sequence payload", seq_types, Q_ROWS, file.data, file.len, &anchor,
                      "E_CHECKPOINT_INVALID", invalid[i].max_allocs);
    }
    free(file.data);
}

int main(void)
{
    memset(hash1, '1', 64);
    memset(hash2, '2', 64);
    memset(hash3, 'a', 64);
    test_sha256();
    test_crc32();
    test_golden();
    test_negative();
    test_quota();
    test_round_trip();
    test_mutations();
    test_codec_reject();
    test_allocate_gate();
    test_payload_enum();
    test_seq_checkpoint();
#if defined(__LP64__) && defined(__x86_64__) && defined(__linux__) && defined(__gnu_linux__)
    CHECK(zorn_zornstate_host_target() && !strcmp(zorn_zornstate_host_target(), target));
#else
    CHECK(zorn_zornstate_host_target() == NULL);
#endif
    if (failures) fprintf(stderr, "test_zornstate: %d failure(s)\n", failures);
    return failures != 0;
}
