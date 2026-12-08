#define _XOPEN_SOURCE 700
/* libFuzzer target: the ZRSTATE1 checkpoint decoder zorn_zornstate_decode
 * (include/zorn_store.h, DESIGN.md §7.8) over an in-memory reader, with
 * the trusted tables of fuzz_tables.h.
 *
 * Input: byte 0 picks the table (bits 0-2) and the mode (bits 3-4), byte 1 the
 * options (bits 0-3: deny allocation n-1 through may_alloc, 0 none; bits 4-6:
 * mem_limit 2^(k+4) bytes, 0 unlimited). Modes:
 *   FUZZ_RAW          the rest is the whole file;
 *   FUZZ_FRAMED       the rest is the payload; the harness writes a valid
 *                     header for the expected anchor, the length and the CRC,
 *                     so that mutations reach the payload decoder;
 *   FUZZ_OTHER_ANCHOR framed for an anchor that differs in one field (chosen
 *                     by the first payload byte);
 *   FUZZ_BAD_CRC      framed with a wrong CRC.
 *
 * Asserted:
 *   - a failure leaves both outputs NULL with a documented code; E_OOM only
 *     under a quota or a denied allocation; never E_IO, and the decoder never
 *     reads outside the file it was given;
 *   - another anchor fails with E_CHECKPOINT_TARGET (target) or
 *     E_CHECKPOINT_INVALID (any other field), a wrong CRC with
 *     E_CHECKPOINT_INVALID;
 *   - a success yields a structurally valid state (zorn_reflect_validate) within
 *     the quota; encoding it reproduces the file exactly (only equal values give
 *     identical bytes, and every decoded byte is significant) except where the
 *     decoder clears resource-token handles, in which case decode(encode(state))
 *     re-encodes identically; reflection of both states agrees;
 *   - nothing leaks. */
#include "zorn_reflect.h"
#include "zorn_store.h"
#include "fuzz_tables.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size);

#define REQUIRE(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "%s:%d: fuzz_zornstate invariant failed: %s\n", __FILE__, __LINE__, #cond); \
        abort(); \
    } \
} while (0)

typedef struct {
    unsigned char *data;
    size_t len, cap;
} buf_t;

static void buf_put(buf_t *b, const void *bytes, size_t len)
{
    if (b->cap - b->len < len) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap - b->len < len) cap *= 2;
        unsigned char *grown = realloc(b->data, cap);
        REQUIRE(grown != NULL);
        b->data = grown;
        b->cap = cap;
    }
    if (len) memcpy(b->data + b->len, bytes, len);
    b->len += len;
}

static void buf_le(buf_t *b, uint64_t v, unsigned n)
{
    unsigned char out[8];
    for (unsigned i = 0; i < n; i++) out[i] = (unsigned char)(v >> (8 * i));
    buf_put(b, out, n);
}

static bool buf_sink(void *user, const void *bytes, size_t len)
{
    buf_put(user, bytes, len);
    return true;
}

typedef struct {
    const unsigned char *data;
    size_t len;
    bool outside; /* a read beyond the file was requested */
} mem_t;

static bool mem_read_at(void *user, uint64_t offset, void *out, size_t len)
{
    mem_t *m = user;
    if (offset > m->len || len > m->len - offset) {
        m->outside = true;
        return false;
    }
    memcpy(out, m->data + offset, len);
    return true;
}

typedef struct {
    uint32_t deny, calls;
} hook_t;

static bool may_alloc(void *user, uint32_t index, size_t bytes)
{
    hook_t *h = user;
    (void)bytes;
    h->calls++;
    return index != h->deny;
}

static zorn_zornstate_anchor_t anchor(void)
{
    return (zorn_zornstate_anchor_t){FUZZ_TARGET, FUZZ_COMMIT, FUZZ_GEN, FUZZ_TICK, FUZZ_HASH1, FUZZ_HASH2};
}

/* Header, payload and CRC as DESIGN.md §7.8 lays them out. */
static void frame(buf_t *f, const zorn_zornstate_anchor_t *a, const uint8_t *payload, size_t len)
{
    size_t n = strlen(a->target);
    buf_put(f, ZORN_ZORNSTATE_MAGIC, ZORN_ZORNSTATE_MAGIC_LEN);
    buf_le(f, n, 2);
    buf_put(f, a->target, n);
    buf_le(f, a->commit_id, 8);
    buf_le(f, a->gen, 8);
    buf_le(f, a->tick, 8);
    buf_put(f, a->ir_hash, 64);
    buf_put(f, a->state_type_hash, 64);
    buf_le(f, len, 8);
    buf_put(f, payload, len);
    buf_le(f, zorn_crc32_update(0, f->data, f->len), 4);
}

static bool decode(const unsigned char *file, size_t len, const fuzz_table_t *t,
                   const zorn_zornstate_decode_opts_t *opts, void **state, zorn_domain_t **domain,
                   zorn_zornstate_error_t *err)
{
    zorn_zornstate_anchor_t expect = anchor();
    mem_t m = {file, len, false};
    zorn_zornstate_reader_t reader = {mem_read_at, &m, len};
    *state = (void *)&m; /* must be overwritten */
    *domain = (zorn_domain_t *)&m;
    bool ok = zorn_zornstate_decode(&reader, &expect, t->types, t->root, opts, state, domain, err);
    REQUIRE(!m.outside);
    if (ok) {
        REQUIRE(*state && *domain && err->code == NULL);
    } else {
        REQUIRE(*state == NULL && *domain == NULL && err->code && err->reason);
        REQUIRE(strcmp(err->code, "E_IO") != 0 && strcmp(err->code, "E_STATE_INVALID") != 0);
        REQUIRE(!strcmp(err->code, "E_CHECKPOINT_INVALID") || !strcmp(err->code, "E_CHECKPOINT_TARGET") ||
                !strcmp(err->code, "E_OOM"));
        REQUIRE(err->offset <= len);
    }
    return ok;
}

static char *reflect(const fuzz_table_t *t, const void *state)
{
    zorn_json_t j = {0};
    zorn_reflect_page_t page;
    zorn_reflect_options_t opts = ZORN_REFLECT_UNPAGED;
    REQUIRE(zorn_reflect_write(t->types, t->root, state, &opts, &j, &page));
    REQUIRE(zorn_json_data(&j) != NULL && !page.truncated);
    char *copy = malloc(zorn_json_size(&j) + 1);
    REQUIRE(copy != NULL);
    memcpy(copy, zorn_json_data(&j), zorn_json_size(&j) + 1);
    zorn_json_destroy(&j);
    return copy;
}

static void check_success(const fuzz_table_t *t, const unsigned char *file, size_t len, void *state,
                          zorn_domain_t *domain, size_t mem_limit)
{
    const char *why = NULL;
    REQUIRE(zorn_reflect_validate(t->types, t->root, state, &why));
    if (mem_limit) REQUIRE(zorn_domain_bytes(domain) <= mem_limit);
    zorn_zornstate_error_t err;
    uint64_t m = 0, bytes = 0;
    REQUIRE(zorn_zornstate_payload_size(t->types, t->root, state, &m, &err));
    zorn_zornstate_anchor_t a = anchor();
    buf_t first = {0}, second = {0};
    REQUIRE(zorn_zornstate_encode(t->types, t->root, state, &a, buf_sink, &first, &bytes, &err));
    REQUIRE(bytes == first.len && first.len == len);
    if (!t->has_handles) REQUIRE(memcmp(first.data, file, len) == 0);
    REQUIRE(m == len - (ZORN_ZORNSTATE_MAGIC_LEN + 2 + strlen(FUZZ_TARGET) + 24 + 128 + 8 + 4));

    void *again = NULL;
    zorn_domain_t *again_domain = NULL;
    REQUIRE(decode(first.data, first.len, t, NULL, &again, &again_domain, &err));
    REQUIRE(zorn_zornstate_encode(t->types, t->root, again, &a, buf_sink, &second, NULL, &err));
    REQUIRE(second.len == first.len && memcmp(second.data, first.data, first.len) == 0);
    char *x = reflect(t, state), *y = reflect(t, again);
    REQUIRE(strcmp(x, y) == 0); /* state already has the cleared handles */
    free(x);
    free(y);
    zorn_domain_destroy(again_domain);
    free(first.data);
    free(second.data);
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    static bool checked;
    if (!checked) {
        for (size_t i = 0; i < FUZZ_TABLES; i++) {
            uint32_t index;
            REQUIRE(zorn_reflect_types_problem(fuzz_tables[i].types, fuzz_tables[i].count, &index) == NULL);
        }
        checked = true;
    }
    uint8_t b0 = size > 0 ? data[0] : 0, b1 = size > 1 ? data[1] : 0;
    const uint8_t *body = size > 2 ? data + 2 : data;
    size_t body_len = size > 2 ? size - 2 : 0;
    const fuzz_table_t *t = &fuzz_tables[(b0 & 7u) % FUZZ_TABLES];
    unsigned mode = (b0 >> 3) & 3u;
    hook_t hook = {.deny = (b1 & 15u) ? (b1 & 15u) - 1u : UINT32_MAX};
    unsigned mem_class = (b1 >> 4) & 7u;
    zorn_zornstate_decode_opts_t opts = {.mem_limit = mem_class ? (size_t)1 << (mem_class + 4) : 0,
                                     .may_alloc = may_alloc, .user = &hook};
    bool limited = opts.mem_limit || hook.deny != UINT32_MAX;

    buf_t file = {0};
    zorn_zornstate_anchor_t other = anchor();
    unsigned field = body_len ? body[0] % 7u : 0;
    switch (mode) {
    case FUZZ_RAW:
        buf_put(&file, body, body_len);
        break;
    case FUZZ_FRAMED:
    case FUZZ_BAD_CRC:
        frame(&file, &other, body, body_len);
        if (mode == FUZZ_BAD_CRC) file.data[file.len - 1] ^= 0x5a;
        break;
    case FUZZ_OTHER_ANCHOR:
        switch (field) {
        case 0: other.target = "riscv64gc-unknown-linux-gnu"; break;
        case 1: other.target = "x86_64-unknown-linux-gnv"; break; /* same length */
        case 2: other.commit_id++; break;
        case 3: other.gen++; break;
        case 4: other.tick ^= UINT64_C(1) << 63; break;
        case 5: other.ir_hash = FUZZ_HASH3; break;
        default: other.state_type_hash = FUZZ_HASH3; break;
        }
        frame(&file, &other, body, body_len);
        break;
    }

    void *state = NULL;
    zorn_domain_t *domain = NULL;
    zorn_zornstate_error_t err;
    bool ok = decode(file.data, file.len, t, &opts, &state, &domain, &err);
    if (mode == FUZZ_OTHER_ANCHOR) {
        REQUIRE(!ok && !strcmp(err.code, field < 2 ? "E_CHECKPOINT_TARGET" : "E_CHECKPOINT_INVALID"));
    } else if (mode == FUZZ_BAD_CRC) {
        REQUIRE(!ok && !strcmp(err.code, "E_CHECKPOINT_INVALID"));
    }
    if (ok) {
        check_success(t, file.data, file.len, state, domain, opts.mem_limit);
        zorn_domain_destroy(domain);
    } else if (!limited) {
        REQUIRE(strcmp(err.code, "E_OOM") != 0);
    }
    free(file.data);
    return 0;
}
