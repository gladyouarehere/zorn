#define _XOPEN_SOURCE 700
/* Digests (SHA-256, CRC-32) and the ZRSTATE1 checkpoint codec (DESIGN.md §7.8
 * "Checkpoint wire format"). The codec walks the trusted type table; it never
 * casts file bytes to native structs and never writes native addresses,
 * capacities, padding, spare slots, free-slot tails or inactive payloads. */
#include "zorn_store.h"
#include "zorn_reflect.h"
#include "zorn_resource.h"

#include <errno.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

/* ---- SHA-256 ------------------------------------------------------------------ */

static const uint32_t sha256_k[64] = {
    0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u,
    0xab1c5ed5u, 0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu,
    0x9bdc06a7u, 0xc19bf174u, 0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu,
    0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau, 0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u,
    0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u, 0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu,
    0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u, 0xa2bfe8a1u, 0xa81a664bu,
    0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u, 0x19a4c116u,
    0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
    0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u,
    0xc67178f2u,
};

static uint32_t rotr32(uint32_t x, unsigned n) { return (x >> n) | (x << (32u - n)); }

static void sha256_block(uint32_t h[8], const unsigned char *p)
{
    uint32_t w[64];
    for (unsigned i = 0; i < 16; i++) {
        w[i] = (uint32_t)p[4 * i] << 24 | (uint32_t)p[4 * i + 1] << 16 |
               (uint32_t)p[4 * i + 2] << 8 | (uint32_t)p[4 * i + 3];
    }
    for (unsigned i = 16; i < 64; i++) {
        uint32_t s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >> 3);
        uint32_t s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], k = h[7];
    for (unsigned i = 0; i < 64; i++) {
        uint32_t s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
        uint32_t ch = (e & f) ^ (~e & g);
        uint32_t t1 = k + s1 + ch + sha256_k[i] + w[i];
        uint32_t s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t t2 = s0 + maj;
        k = g; g = f; f = e; e = d + t1;
        d = c; c = b; b = a; a = t1 + t2;
    }
    h[0] += a; h[1] += b; h[2] += c; h[3] += d;
    h[4] += e; h[5] += f; h[6] += g; h[7] += k;
}

void zorn_sha256_init(zorn_sha256_t *s)
{
    static const uint32_t iv[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                                   0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    memcpy(s->h, iv, sizeof(iv));
    s->bytes = 0;
    s->fill = 0;
    memset(s->block, 0, sizeof(s->block));
}

void zorn_sha256_update(zorn_sha256_t *s, const void *data, size_t len)
{
    const unsigned char *p = data;
    s->bytes += (uint64_t)len;
    if (s->fill) {
        size_t take = 64 - s->fill < len ? 64 - s->fill : len;
        memcpy(s->block + s->fill, p, take);
        s->fill += take;
        p += take;
        len -= take;
        if (s->fill < 64) return;
        sha256_block(s->h, s->block);
        s->fill = 0;
    }
    for (; len >= 64; p += 64, len -= 64) sha256_block(s->h, p);
    if (len) {
        memcpy(s->block, p, len);
        s->fill = len;
    }
}

void zorn_sha256_final(zorn_sha256_t *s, unsigned char digest[32])
{
    uint64_t bits = s->bytes * 8u;
    s->block[s->fill++] = 0x80;
    if (s->fill > 56) {
        memset(s->block + s->fill, 0, 64 - s->fill);
        sha256_block(s->h, s->block);
        s->fill = 0;
    }
    memset(s->block + s->fill, 0, 56 - s->fill);
    for (unsigned i = 0; i < 8; i++) s->block[56 + i] = (unsigned char)(bits >> (56 - 8 * i));
    sha256_block(s->h, s->block);
    for (unsigned i = 0; i < 8; i++) {
        digest[4 * i] = (unsigned char)(s->h[i] >> 24);
        digest[4 * i + 1] = (unsigned char)(s->h[i] >> 16);
        digest[4 * i + 2] = (unsigned char)(s->h[i] >> 8);
        digest[4 * i + 3] = (unsigned char)s->h[i];
    }
    zorn_sha256_init(s);
}

void zorn_sha256_hex(const unsigned char digest[32], char hex[65])
{
    static const char digits[] = "0123456789abcdef";
    for (unsigned i = 0; i < 32; i++) {
        hex[2 * i] = digits[digest[i] >> 4];
        hex[2 * i + 1] = digits[digest[i] & 15u];
    }
    hex[64] = '\0';
}

/* ---- CRC-32/ISO-HDLC ------------------------------------------------------------ */

uint32_t zorn_crc32_update(uint32_t crc, const void *data, size_t len)
{
    /* Nibble table of the reflected polynomial 0xedb88320. */
    static const uint32_t t[16] = {
        0x00000000u, 0x1db71064u, 0x3b6e20c8u, 0x26d930acu, 0x76dc4190u, 0x6b6b51f4u,
        0x4db26158u, 0x5005713cu, 0xedb88320u, 0xf00f9344u, 0xd6d6a3e8u, 0xcb61b38cu,
        0x9b64c2b0u, 0x86d3d2d4u, 0xa00ae278u, 0xbdbdf21cu,
    };
    const unsigned char *p = data;
    crc = ~crc;
    for (size_t i = 0; i < len; i++) {
        crc ^= p[i];
        crc = (crc >> 4) ^ t[crc & 15u];
        crc = (crc >> 4) ^ t[crc & 15u];
    }
    return ~crc;
}

/* ---- Shared helpers ------------------------------------------------------------- */

#define RETIRED (ZORN_ARENA_NIL - 1u)
#define HASH_LEN 64u
enum { IO_CHUNK = 4096 };

static bool fail(zorn_zornstate_error_t *err, const char *code, const char *reason, uint64_t offset)
{
    if (err) *err = (zorn_zornstate_error_t){code, reason, offset};
    return false;
}

static void put_le(unsigned char *out, uint64_t v, unsigned n)
{
    for (unsigned i = 0; i < n; i++) out[i] = (unsigned char)(v >> (8 * i));
}

static uint64_t get_le(const unsigned char *in, unsigned n)
{
    uint64_t v = 0;
    for (unsigned i = 0; i < n; i++) v |= (uint64_t)in[i] << (8 * i);
    return v;
}

static uint32_t load_u32(const void *p)
{
    uint32_t v;
    memcpy(&v, p, sizeof(v));
    return v;
}

static bool hash_ok(const char *s)
{
    if (!s) return false;
    for (unsigned i = 0; i < HASH_LEN; i++) {
        char c = s[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
    }
    return s[HASH_LEN] == '\0';
}

static const char *anchor_problem(const zorn_zornstate_anchor_t *a)
{
    if (!a || !a->target) return "anchor has no target";
    if (strlen(a->target) > UINT16_MAX) return "anchor target is longer than 65535 bytes";
    if (!hash_ok(a->ir_hash)) return "anchor ir_hash is not 64 lowercase hex characters";
    if (!hash_ok(a->state_type_hash))
        return "anchor state_type_hash is not 64 lowercase hex characters";
    return NULL;
}

/* Wire width of a scalar kind, 0 for composite kinds. */
static unsigned scalar_width(uint32_t kind)
{
    switch (kind) {
    case ZORN_K_BOOL: case ZORN_K_I8: case ZORN_K_U8: return 1;
    case ZORN_K_I16: case ZORN_K_U16: return 2;
    case ZORN_K_I32: case ZORN_K_U32: case ZORN_K_F32: case ZORN_K_ENUM: return 4;
    case ZORN_K_I64: case ZORN_K_U64: case ZORN_K_USIZE: case ZORN_K_F64: case ZORN_K_HANDLE: return 8;
    default: return 0;
    }
}

/* ---- Sizing --------------------------------------------------------------------- */

static bool add_size(uint64_t *total, uint64_t n)
{
    if (n > UINT64_MAX - *total) return false;
    *total += n;
    return true;
}

static bool value_size(const zorn_type_desc_t *types, uint32_t type, const unsigned char *p,
                       uint64_t *total)
{
    const zorn_type_desc_t *t = &types[type];
    unsigned width = scalar_width(t->kind);
    if (width) return add_size(total, width);
    switch (t->kind) {
    case ZORN_K_OPTION:
        if (!add_size(total, 1)) return false;
        return p[0] == 0 || value_size(types, t->elem, p + t->payload_offset, total);
    case ZORN_K_PAYLOAD_ENUM: {
        /* Discriminant, then the active payload only (DESIGN.md §10.6.3). */
        uint32_t tag = load_u32(p);
        if (tag >= t->count || !add_size(total, 4)) return false;
        uint32_t payload = t->fields[tag].type;
        return payload == UINT32_MAX || value_size(types, payload, p + t->payload_offset, total);
    }
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++) {
            if (!value_size(types, t->fields[i].type, p + t->fields[i].offset, total))
                return false;
        }
        return true;
    case ZORN_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++) {
            if (!value_size(types, t->elem, p + (size_t)i * types[t->elem].size, total))
                return false;
        }
        return true;
    case ZORN_K_ARENA: {
        zorn_arena_t a;
        memcpy(&a, p, sizeof(a));
        if (!add_size(total, 8)) return false;
        for (uint32_t i = 0; i < a.high; i++) {
            uint32_t gen = a.gens[i];
            if (!add_size(total, 4)) return false;
            if (gen & 1u) {
                if (!value_size(types, t->elem, zorn_arena_slot(&a, i), total)) return false;
            } else if (gen != RETIRED && !add_size(total, 4)) {
                return false;
            }
        }
        return true;
    }
    case ZORN_K_BYTES:
    case ZORN_K_STRING: {
        zorn_bytes_t b;
        memcpy(&b, p, sizeof(b));
        return add_size(total, 4) && add_size(total, b.len);
    }
    case ZORN_K_SEQ: {
        const zorn_seq_t *s = (const zorn_seq_t *)p;
        size_t size = types[t->elem].size;
        if (!add_size(total, 4)) return false;
        for (uint32_t i = 0; i < s->len; i++) {
            if (!value_size(types, t->elem, s->data + (size_t)i * size, total)) return false;
        }
        return true;
    }
    default:
        return false;
    }
}

bool zorn_zornstate_payload_size(const zorn_type_desc_t *types, uint32_t type, const void *state,
                             uint64_t *size_out, zorn_zornstate_error_t *err)
{
    const char *why = NULL;
    if (!zorn_reflect_validate(types, type, state, &why))
        return fail(err, "E_STATE_INVALID", why ? why : "invalid state", 0);
    uint64_t total = 0;
    if (!value_size(types, type, state, &total))
        return fail(err, "E_STATE_INVALID", "state has an unknown kind or an unrepresentable size", 0);
    *size_out = total;
    return true;
}

/* ---- Encoding ------------------------------------------------------------------- */

typedef struct {
    zorn_zornstate_sink_fn sink;
    void *user;
    uint32_t crc;
    uint64_t total;
    size_t fill;
    bool failed;
    unsigned char buf[IO_CHUNK];
} encoder;

static void enc_flush(encoder *e)
{
    if (!e->failed && e->fill && !e->sink(e->user, e->buf, e->fill)) e->failed = true;
    e->fill = 0;
}

static void enc_put(encoder *e, const void *bytes, size_t len)
{
    const unsigned char *p = bytes;
    e->crc = zorn_crc32_update(e->crc, p, len);
    e->total += len;
    while (len && !e->failed) {
        size_t take = IO_CHUNK - e->fill < len ? IO_CHUNK - e->fill : len;
        memcpy(e->buf + e->fill, p, take);
        e->fill += take;
        p += take;
        len -= take;
        if (e->fill == IO_CHUNK) enc_flush(e);
    }
}

static void enc_le(encoder *e, uint64_t v, unsigned n)
{
    unsigned char b[8];
    put_le(b, v, n);
    enc_put(e, b, n);
}

static void enc_value(encoder *e, const zorn_type_desc_t *types, uint32_t type,
                      const unsigned char *p)
{
    const zorn_type_desc_t *t = &types[type];
    unsigned width = scalar_width(t->kind);
    if (t->kind == ZORN_K_HANDLE) {
        enc_le(e, load_u32(p), 4);
        enc_le(e, load_u32(p + offsetof(zorn_handle_t, gen)), 4);
        return;
    }
    if (width) {
        /* ABI 1 is little-endian: native bytes are the wire bytes. */
        enc_put(e, p, width);
        return;
    }
    switch (t->kind) {
    case ZORN_K_OPTION:
        enc_le(e, p[0], 1);
        if (p[0]) enc_value(e, types, t->elem, p + t->payload_offset);
        break;
    case ZORN_K_PAYLOAD_ENUM: {
        uint32_t tag = load_u32(p);
        enc_le(e, tag, 4);
        /* Validated before encoding; a tag changed since then is caught by the size check. */
        uint32_t payload = tag < t->count ? t->fields[tag].type : UINT32_MAX;
        if (payload != UINT32_MAX) enc_value(e, types, payload, p + t->payload_offset);
        break;
    }
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++)
            enc_value(e, types, t->fields[i].type, p + t->fields[i].offset);
        break;
    case ZORN_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++)
            enc_value(e, types, t->elem, p + (size_t)i * types[t->elem].size);
        break;
    case ZORN_K_ARENA: {
        zorn_arena_t a;
        memcpy(&a, p, sizeof(a));
        enc_le(e, a.high, 4);
        enc_le(e, a.free_head, 4);
        for (uint32_t i = 0; i < a.high; i++) {
            uint32_t gen = a.gens[i];
            enc_le(e, gen, 4);
            if (gen & 1u)
                enc_value(e, types, t->elem, zorn_arena_slot(&a, i));
            else if (gen != RETIRED)
                enc_le(e, load_u32(zorn_arena_slot(&a, i)), 4);
        }
        break;
    }
    case ZORN_K_BYTES:
    case ZORN_K_STRING: {
        zorn_bytes_t b;
        memcpy(&b, p, sizeof(b));
        enc_le(e, b.len, 4);
        if (b.len) enc_put(e, b.data, b.len);
        break;
    }
    case ZORN_K_SEQ: {
        const zorn_seq_t *s = (const zorn_seq_t *)p;
        size_t size = types[t->elem].size;
        enc_le(e, s->len, 4);
        for (uint32_t i = 0; i < s->len; i++)
            enc_value(e, types, t->elem, s->data + (size_t)i * size);
        break;
    }
    default:
        break;
    }
}

bool zorn_zornstate_encode(const zorn_type_desc_t *types, uint32_t type, const void *state,
                       const zorn_zornstate_anchor_t *anchor, zorn_zornstate_sink_fn sink, void *user,
                       uint64_t *bytes_out, zorn_zornstate_error_t *err)
{
    const char *why = anchor_problem(anchor);
    if (why) return fail(err, "E_CHECKPOINT_INVALID", why, 0);
    uint64_t m;
    if (!zorn_zornstate_payload_size(types, type, state, &m, err)) return false;
    encoder e = {.sink = sink, .user = user};
    size_t n = strlen(anchor->target);
    enc_put(&e, ZORN_ZORNSTATE_MAGIC, ZORN_ZORNSTATE_MAGIC_LEN);
    enc_le(&e, n, 2);
    enc_put(&e, anchor->target, n);
    enc_le(&e, anchor->commit_id, 8);
    enc_le(&e, anchor->gen, 8);
    enc_le(&e, anchor->tick, 8);
    enc_put(&e, anchor->ir_hash, HASH_LEN);
    enc_put(&e, anchor->state_type_hash, HASH_LEN);
    enc_le(&e, m, 8);
    uint64_t payload_start = e.total;
    enc_value(&e, types, type, state);
    if (e.total - payload_start != m)
        return fail(err, "E_STATE_INVALID", "state changed while it was encoded", 0);
    enc_le(&e, e.crc, 4);
    enc_flush(&e);
    if (e.failed) return fail(err, "E_IO", "the checkpoint sink failed", 0);
    if (bytes_out) *bytes_out = e.total;
    return true;
}

/* ---- Decoding ------------------------------------------------------------------- */

typedef struct {
    const zorn_zornstate_reader_t *reader;
    zorn_zornstate_error_t *err;
    const zorn_type_desc_t *types;
    const zorn_zornstate_decode_opts_t *opts;
    zorn_domain_t *domain;
    size_t charge;
    uint32_t alloc_index;
    uint64_t pos, end;           /* absolute file offsets of the payload cursor */
    uint64_t buf_start;
    size_t buf_len;
    unsigned char buf[IO_CHUNK];
} decoder;

static bool dec_invalid(decoder *d, const char *reason)
{
    return fail(d->err, "E_CHECKPOINT_INVALID", reason, d->pos);
}

static bool read_raw(const zorn_zornstate_reader_t *r, uint64_t offset, void *buf, size_t len,
                     zorn_zornstate_error_t *err)
{
    if (!len) return true;
    if (!r->read_at(r->user, offset, buf, len))
        return fail(err, "E_IO", "cannot read the checkpoint", offset);
    return true;
}

/* Bounded read of n payload bytes at the cursor through the fixed buffer. */
static bool dec_get(decoder *d, void *out, size_t n, const char *what)
{
    if (n > d->end - d->pos) return dec_invalid(d, what);
    unsigned char *o = out;
    while (n) {
        if (d->pos < d->buf_start || d->pos >= d->buf_start + d->buf_len) {
            uint64_t left = d->end - d->pos;
            size_t len = left < IO_CHUNK ? (size_t)left : IO_CHUNK;
            if (!read_raw(d->reader, d->pos, d->buf, len, d->err)) return false;
            d->buf_start = d->pos;
            d->buf_len = len;
        }
        size_t at = (size_t)(d->pos - d->buf_start);
        size_t take = d->buf_len - at < n ? d->buf_len - at : n;
        memcpy(o, d->buf + at, take);
        o += take;
        n -= take;
        d->pos += take;
    }
    return true;
}

static bool dec_u32(decoder *d, uint32_t *out, const char *what)
{
    unsigned char b[4];
    if (!dec_get(d, b, 4, what)) return false;
    *out = (uint32_t)get_le(b, 4);
    return true;
}

/* Internal sizing predicates, also exercised without allocating at the ABI limits. */
bool zorn_zornstate_charge_fits(size_t charge, size_t bytes, size_t limit)
{
    return bytes <= SIZE_MAX - charge && (!limit || charge + bytes <= limit);
}

/* The wire gate has already checked 0 < high < NIL and stride is nonzero. */
uint32_t zorn_zornstate_arena_sizes(uint32_t high, uint32_t stride, size_t *slots, size_t *gens)
{
    uint32_t cap = 8;
    while (cap < high) cap = cap > RETIRED / 2 ? RETIRED : cap * 2;
    if (cap > SIZE_MAX / stride) return 0;
    *slots = (size_t)cap * stride;
    *gens = (size_t)cap * sizeof(uint32_t);
    return cap;
}

/* Quota check before the allocation, then the test hook, then the domain. */
static void *dec_alloc(decoder *d, size_t bytes, size_t align)
{
    uint32_t index = d->alloc_index++;
    size_t limit = d->opts ? d->opts->mem_limit : 0;
    if (!zorn_zornstate_charge_fits(d->charge, bytes, limit)) {
        fail(d->err, "E_OOM", "the restored state exceeds the memory limit", d->pos);
        return NULL;
    }
    if (d->opts && d->opts->may_alloc && !d->opts->may_alloc(d->opts->user, index, bytes)) {
        fail(d->err, "E_OOM", "cannot allocate the restored state", d->pos);
        return NULL;
    }
    void *p = zorn_domain_alloc(d->domain, bytes, align ? align : 1);
    if (!p) {
        fail(d->err, "E_OOM", "cannot allocate the restored state", d->pos);
        return NULL;
    }
    d->charge += bytes;
    return p;
}

static bool dec_value(decoder *d, uint32_t type, unsigned char *p);

static bool dec_arena(decoder *d, const zorn_type_desc_t *t, unsigned char *p)
{
    const zorn_type_desc_t *et = &d->types[t->elem];
    zorn_arena_t a;
    zorn_arena_init_in(&a, et->size, et->align);
    uint32_t high, free_head;
    if (!dec_u32(d, &high, "truncated arena header") ||
        !dec_u32(d, &free_head, "truncated arena header")) return false;
    if (high >= ZORN_ARENA_NIL) return dec_invalid(d, "arena high is NIL");
    if (high > (d->end - d->pos) / 4) return dec_invalid(d, "arena high exceeds the payload");
    if (high) {
        if (!a.stride) return dec_invalid(d, "arena element stride does not fit u32");
        size_t slots, gens;
        uint32_t cap = zorn_zornstate_arena_sizes(high, a.stride, &slots, &gens);
        if (!cap) return dec_invalid(d, "arena buffer size overflows");
        a.slots = dec_alloc(d, slots, a.align);
        if (!a.slots) return false;
        a.gens = dec_alloc(d, gens, _Alignof(uint32_t));
        if (!a.gens) return false;
        a.cap = cap;
    }
    uint32_t reusable = 0;
    for (uint32_t i = 0; i < high; i++) {
        uint32_t gen;
        if (!dec_u32(d, &gen, "truncated slot generation")) return false;
        if (gen == 0 || gen == ZORN_ARENA_NIL) return dec_invalid(d, "invalid slot generation");
        unsigned char *slot = zorn_arena_slot(&a, i);
        if (gen & 1u) {
            if (!dec_value(d, t->elem, slot)) return false;
            a.len++;
        } else if (gen != RETIRED) {
            uint32_t link;
            if (!dec_u32(d, &link, "truncated free-slot link")) return false;
            memcpy(slot, &link, sizeof(link));
            reusable++;
        }
        a.gens[i] = gen;
    }
    a.high = high;
    /* At most `reusable` links through in-range reusable slots, then NIL. */
    uint32_t links = 0;
    for (uint32_t i = free_head; i != ZORN_ARENA_NIL; links++) {
        if (links == reusable || i >= high || (a.gens[i] & 1u) || a.gens[i] == RETIRED)
            return dec_invalid(d, "invalid arena free list");
        i = load_u32(zorn_arena_slot(&a, i));
    }
    if (links != reusable) return dec_invalid(d, "arena free list omits reusable slots");
    a.free_head = free_head;
    memcpy(p, &a, sizeof(a));
    return true;
}

/* u32 length, followed by that many bytes; strings additionally require valid UTF-8. */
static bool dec_bytes(decoder *d, unsigned char *p, bool text)
{
    uint32_t len;
    if (!dec_u32(d, &len, "truncated byte buffer length")) return false;
    if (len > d->end - d->pos) return dec_invalid(d, "byte buffer length exceeds the payload");
    zorn_bytes_t b = {0};
    if (len) {
        b.data = dec_alloc(d, len, 1);
        if (!b.data) return false;
        if (!dec_get(d, b.data, len, "truncated byte buffer")) return false;
        if (text && zorn_utf8_valid_prefix(NULL, b.data, len, 0) != len)
            return dec_invalid(d, "string is not well-formed UTF-8");
        b.len = b.cap = len;
    }
    memcpy(p, &b, sizeof(b));
    return true;
}

/* Lower bound on wire size, independent of in-memory padding and active variants. */
static uint64_t min_wire_size(const zorn_type_desc_t *types, uint32_t type)
{
    const zorn_type_desc_t *t = &types[type];
    unsigned width = scalar_width(t->kind);
    if (width) return width;
    switch (t->kind) {
    case ZORN_K_STRUCT: {
        uint64_t n = 0;
        for (uint32_t i = 0; i < t->count; i++) {
            if (!add_size(&n, min_wire_size(types, t->fields[i].type))) return UINT64_MAX;
        }
        return n;
    }
    case ZORN_K_ARRAY: {
        uint64_t n = min_wire_size(types, t->elem);
        return t->count && n > UINT64_MAX / t->count ? UINT64_MAX : n * t->count;
    }
    case ZORN_K_SEQ: case ZORN_K_BYTES: case ZORN_K_STRING: case ZORN_K_PAYLOAD_ENUM: return 4;
    case ZORN_K_ARENA: return 8;
    default: return 1; /* Option tag */
    }
}

static bool dec_seq(decoder *d, const zorn_type_desc_t *t, unsigned char *p)
{
    uint32_t len;
    if (!dec_u32(d, &len, "truncated sequence length")) return false;
    zorn_seq_t s = {.len = len, .cap = len};
    if (len) {
        if (min_wire_size(d->types, t->elem) > (d->end - d->pos) / len)
            return dec_invalid(d, "sequence length exceeds the payload");
        const zorn_type_desc_t *elem = &d->types[t->elem];
        if (!elem->size || len > SIZE_MAX / elem->size)
            return dec_invalid(d, "sequence byte size overflows");
        s.data = dec_alloc(d, (size_t)len * elem->size, elem->align);
        if (!s.data) return false;
        for (uint32_t i = 0; i < len; i++) {
            if (!dec_value(d, t->elem, s.data + (size_t)i * elem->size)) return false;
        }
    }
    memcpy(p, &s, sizeof(s));
    return true;
}

static bool dec_value(decoder *d, uint32_t type, unsigned char *p)
{
    const zorn_type_desc_t *t = &d->types[type];
    unsigned char b[8];
    switch (t->kind) {
    case ZORN_K_BOOL:
        if (!dec_get(d, b, 1, "truncated bool")) return false;
        if (b[0] > 1) return dec_invalid(d, "invalid bool");
        p[0] = b[0];
        return true;
    case ZORN_K_ENUM: {
        uint32_t v;
        if (!dec_u32(d, &v, "truncated enum")) return false;
        if (v >= t->count) return dec_invalid(d, "invalid enum discriminant");
        memcpy(p, &v, sizeof(v));
        return true;
    }
    case ZORN_K_HANDLE: {
        zorn_handle_t h;
        if (!dec_u32(d, &h.index, "truncated handle") || !dec_u32(d, &h.gen, "truncated handle"))
            return false;
        if (zorn_resource_token(h)) h = (zorn_handle_t){0}; /* Never rebind a checkpoint to a new fd. */
        memcpy(p, &h, sizeof(h));
        return true;
    }
    case ZORN_K_PAYLOAD_ENUM: {
        /* Inactive payload bytes stay as the zeroed candidate domain left them. */
        uint32_t v;
        if (!dec_u32(d, &v, "truncated enum")) return false;
        if (v >= t->count) return dec_invalid(d, "invalid enum discriminant");
        memcpy(p, &v, sizeof(v));
        uint32_t payload = t->fields[v].type;
        return payload == UINT32_MAX || dec_value(d, payload, p + t->payload_offset);
    }
    case ZORN_K_OPTION:
        if (!dec_get(d, b, 1, "truncated option tag")) return false;
        if (b[0] > 1) return dec_invalid(d, "invalid option tag");
        p[0] = b[0];
        return b[0] == 0 || dec_value(d, t->elem, p + t->payload_offset);
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++) {
            if (!dec_value(d, t->fields[i].type, p + t->fields[i].offset)) return false;
        }
        return true;
    case ZORN_K_ARRAY:
        for (uint32_t i = 0; i < t->count; i++) {
            if (!dec_value(d, t->elem, p + (size_t)i * d->types[t->elem].size)) return false;
        }
        return true;
    case ZORN_K_ARENA:
        return dec_arena(d, t, p);
    case ZORN_K_BYTES:
    case ZORN_K_STRING:
        return dec_bytes(d, p, t->kind == ZORN_K_STRING);
    case ZORN_K_SEQ:
        return dec_seq(d, t, p);
    default: {
        unsigned width = scalar_width(t->kind);
        if (!width) return dec_invalid(d, "type table has an unknown kind");
        /* Little-endian wire bytes are the native representation (ABI 1). */
        if (!dec_get(d, b, width, "truncated scalar")) return false;
        memcpy(p, b, width);
        return true;
    }
    }
}

/* Header field offsets, all relative to the end of the target triple. */
enum { ANCHOR_BYTES = 24, HASH_BYTES = 2 * HASH_LEN, LEN_BYTES = 8, CRC_BYTES = 4 };

bool zorn_zornstate_decode(const zorn_zornstate_reader_t *reader, const zorn_zornstate_anchor_t *expect,
                       const zorn_type_desc_t *types, uint32_t type,
                       const zorn_zornstate_decode_opts_t *opts, void **state_out,
                       zorn_domain_t **domain_out, zorn_zornstate_error_t *err)
{
    *state_out = NULL;
    *domain_out = NULL;
    const char *why = anchor_problem(expect);
    if (why) return fail(err, "E_CHECKPOINT_INVALID", why, 0);

    /* (1) Bounded header reads, exact payload length and EOF, streamed CRC. */
    uint64_t size = reader->size, rem = size, off = 0;
    unsigned char magic[ZORN_ZORNSTATE_MAGIC_LEN], b2[2];
    unsigned char fixed[ANCHOR_BYTES + HASH_BYTES + LEN_BYTES];
    if (rem < sizeof(magic) + sizeof(b2))
        return fail(err, "E_CHECKPOINT_INVALID", "truncated checkpoint header", size);
    if (!read_raw(reader, 0, magic, sizeof(magic), err) ||
        !read_raw(reader, sizeof(magic), b2, sizeof(b2), err)) return false;
    rem -= sizeof(magic) + sizeof(b2);
    off = sizeof(magic) + sizeof(b2);
    uint64_t target_off = off, n = get_le(b2, 2);
    if (rem < n) return fail(err, "E_CHECKPOINT_INVALID", "truncated target triple", size);
    rem -= n;
    off += n;
    if (rem < sizeof(fixed))
        return fail(err, "E_CHECKPOINT_INVALID", "truncated checkpoint header", size);
    if (!read_raw(reader, off, fixed, sizeof(fixed), err)) return false;
    rem -= sizeof(fixed);
    off += sizeof(fixed);
    uint64_t m = get_le(fixed + ANCHOR_BYTES + HASH_BYTES, 8);
    if (rem < CRC_BYTES)
        return fail(err, "E_CHECKPOINT_INVALID", "truncated checkpoint trailer", size);
    rem -= CRC_BYTES;
    if (m != rem)
        return fail(err, "E_CHECKPOINT_INVALID",
                    "payload length does not match the file length", off - LEN_BYTES);
    uint64_t payload_off = off, body = size - CRC_BYTES;
    {
        unsigned char chunk[IO_CHUNK], trailer[CRC_BYTES];
        uint32_t crc = 0;
        for (uint64_t at = 0; at < body;) {
            size_t len = body - at < IO_CHUNK ? (size_t)(body - at) : IO_CHUNK;
            if (!read_raw(reader, at, chunk, len, err)) return false;
            crc = zorn_crc32_update(crc, chunk, len);
            at += len;
        }
        if (!read_raw(reader, body, trailer, sizeof(trailer), err)) return false;
        if (crc != (uint32_t)get_le(trailer, 4))
            return fail(err, "E_CHECKPOINT_INVALID", "checkpoint CRC mismatch", body);

        /* (2) Magic, target, anchor; only then the payload. */
        if (memcmp(magic, ZORN_ZORNSTATE_MAGIC, ZORN_ZORNSTATE_MAGIC_LEN) != 0)
            return fail(err, "E_CHECKPOINT_INVALID", "not a ZRSTATE1 checkpoint", 0);
        size_t want = strlen(expect->target);
        if (n != want)
            return fail(err, "E_CHECKPOINT_TARGET", "checkpoint was written for another target",
                        target_off);
        for (uint64_t at = 0; at < n;) {
            size_t len = n - at < IO_CHUNK ? (size_t)(n - at) : IO_CHUNK;
            if (!read_raw(reader, target_off + at, chunk, len, err)) return false;
            if (memcmp(chunk, expect->target + at, len) != 0)
                return fail(err, "E_CHECKPOINT_TARGET",
                            "checkpoint was written for another target", target_off);
            at += len;
        }
    }
    uint64_t fixed_off = target_off + n;
    if (get_le(fixed, 8) != expect->commit_id)
        return fail(err, "E_CHECKPOINT_INVALID", "checkpoint commit_id does not match", fixed_off);
    if (get_le(fixed + 8, 8) != expect->gen)
        return fail(err, "E_CHECKPOINT_INVALID", "checkpoint gen does not match", fixed_off + 8);
    if (get_le(fixed + 16, 8) != expect->tick)
        return fail(err, "E_CHECKPOINT_INVALID", "checkpoint tick does not match", fixed_off + 16);
    if (memcmp(fixed + ANCHOR_BYTES, expect->ir_hash, HASH_LEN) != 0)
        return fail(err, "E_CHECKPOINT_INVALID", "checkpoint ir_hash does not match",
                    fixed_off + ANCHOR_BYTES);
    if (memcmp(fixed + ANCHOR_BYTES + HASH_LEN, expect->state_type_hash, HASH_LEN) != 0)
        return fail(err, "E_CHECKPOINT_INVALID", "checkpoint state_type_hash does not match",
                    fixed_off + ANCHOR_BYTES + HASH_LEN);

    /* (3) Build privately in a fresh zero-initialized domain. */
    zorn_domain_t *domain = zorn_domain_create(opts ? opts->mem_limit : 0);
    if (!domain) return fail(err, "E_OOM", "cannot create the candidate domain", 0);
    decoder dec = {.reader = reader, .err = err, .types = types, .opts = opts,
                   .domain = domain, .pos = payload_off, .end = payload_off + m};
    decoder *d = &dec;
    unsigned char *root = dec_alloc(d, types[type].size, types[type].align);
    bool ok = root && dec_value(d, type, root);
    if (ok && d->pos != d->end) ok = dec_invalid(d, "payload has trailing bytes");
    if (!ok) {
        /* (4) Discard the candidate. */
        zorn_domain_destroy(domain);
        return false;
    }
    *state_out = root;
    *domain_out = domain;
    if (err) *err = (zorn_zornstate_error_t){0};
    return true;
}

/* ---- File reader and host target ------------------------------------------------ */

static bool fd_read_at(void *user, uint64_t offset, void *buf, size_t len)
{
    int fd = (int)(intptr_t)user;
    unsigned char *p = buf;
    while (len) {
        if (offset > (uint64_t)INT64_MAX) return false;
        size_t chunk = len < (size_t)1 << 30 ? len : (size_t)1 << 30;
        ssize_t got = pread(fd, p, chunk, (off_t)offset);
        if (got < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (got == 0) return false;
        p += got;
        len -= (size_t)got;
        offset += (uint64_t)got;
    }
    return true;
}

bool zorn_zornstate_fd_reader(int fd, zorn_zornstate_reader_t *out)
{
    struct stat st;
    if (fd < 0 || fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size < 0) return false;
    *out = (zorn_zornstate_reader_t){.read_at = fd_read_at, .user = (void *)(intptr_t)fd,
                                 .size = (uint64_t)st.st_size};
    return true;
}

const char *zorn_zornstate_host_target(void)
{
#if defined(__LP64__) && defined(__BYTE_ORDER__) && defined(__ORDER_LITTLE_ENDIAN__) && \
    __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__ && defined(__x86_64__) && defined(__linux__) && \
    defined(__gnu_linux__)
    return "x86_64-unknown-linux-gnu";
#else
    return NULL;
#endif
}
