#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

/* A narrow record codec. Input lengths are checked before every read. */
typedef struct { uint8_t *p; size_t n, cap; bool ok; } Buffer;
#ifndef WIRE_ZIG
typedef struct { const uint8_t *p; size_t n, pos; bool ok; } Reader;
typedef struct { uint32_t id, value[3]; const uint8_t *text; size_t len; } Record;
static const uint8_t mask[4] = {0x12, 0x34, 0x56, 0x78};

static const uint8_t *take(Reader *r, size_t n) {
  if (!r->ok || n > r->n - r->pos) { r->ok = false; return NULL; }
  const uint8_t *p = r->p + r->pos;
  r->pos += n;
  return p;
}
static uint8_t byte(Reader *r) { const uint8_t *p = take(r, 1); return p ? *p : 0; }
static uint64_t be(Reader *r, unsigned n) {
  uint64_t x = 0;
  for (unsigned i = 0; i < n; ++i) x = (x << 8) | byte(r);
  return x;
}
static bool expect(Reader *r, const char *s, size_t n) {
  const uint8_t *p = take(r, n);
  if (!p || memcmp(p, s, n)) r->ok = false;
  return r->ok;
}
#endif
static void append(Buffer *b, const void *src, size_t n) {
  if (!b->ok || n > SIZE_MAX - b->n) { b->ok = false; return; }
  size_t need = b->n + n;
  if (need > b->cap) {
    size_t cap = b->cap ? b->cap : 256;
    while (cap < need) {
      if (cap > SIZE_MAX / 2) { cap = need; break; }
      cap *= 2;
    }
    void *p = realloc(b->p, cap);
    if (!p) { b->ok = false; return; }
    b->p = (uint8_t *)p; b->cap = cap;
  }
  if (n) memcpy(b->p + b->n, src, n);
  b->n = need;
}
#ifndef WIRE_ZIG
static void put(Buffer *b, uint8_t x) { append(b, &x, 1); }
static void putbe(Buffer *b, uint64_t x, unsigned n) {
  for (unsigned i = n; i > 0; --i) put(b, (uint8_t)(x >> (8 * (i - 1))));
}
static void lit(Buffer *b, const char *s, size_t n) { append(b, s, n); }
#define LIT(b,s) lit((b), (s), sizeof(s)-1)
#define EXPECT(r,s) expect((r), (s), sizeof(s)-1)

static bool utf8(const uint8_t *s, size_t n) {
  size_t i = 0;
  while (i < n) {
    uint8_t a = s[i++];
    if (a < 0x80) continue;
    unsigned more;
    uint8_t lo = 0x80, hi = 0xbf;
    if (a >= 0xc2 && a <= 0xdf) more = 1;
    else if (a >= 0xe0 && a <= 0xef) {
      more = 2;
      if (a == 0xe0) lo = 0xa0;
      if (a == 0xed) hi = 0x9f;
    } else if (a >= 0xf0 && a <= 0xf4) {
      more = 3;
      if (a == 0xf0) lo = 0x90;
      if (a == 0xf4) hi = 0x8f;
    } else return false;
    if (more > n - i || s[i] < lo || s[i] > hi) return false;
    ++i;
    for (unsigned j = 1; j < more; ++j, ++i)
      if (s[i] < 0x80 || s[i] > 0xbf) return false;
  }
  return true;
}
static bool read_record(Reader *r, Record *v) {
  v->id = (uint32_t)be(r, 4);
  v->len = (uint32_t)be(r, 4);
  v->text = take(r, v->len);
  if (!v->text || !utf8(v->text, v->len)) return false;
  for (unsigned i = 0; i < 3; ++i) v->value[i] = (uint32_t)be(r, 4);
  return r->ok;
}
static void raw(Buffer *b, const Record *v) {
  putbe(b, v->id, 4); putbe(b, v->len, 4); append(b, v->text, v->len);
  for (unsigned i = 0; i < 3; ++i) putbe(b, v->value[i], 4);
}
static void varput(Buffer *b, uint32_t x) {
  while (x >= 128) { put(b, (uint8_t)((x & 127) | 128)); x >>= 7; }
  put(b, (uint8_t)x);
}
static uint32_t varget(Reader *r) {
  uint32_t value = 0;
  for (unsigned i = 0; i < 5; ++i) {
    uint8_t x = byte(r);
    if (!r->ok || (i == 4 && x > 15)) { r->ok = false; return 0; }
    value |= (uint32_t)(x & 127) << (7 * i);
    if (x < 128) {
      if (i && !x) r->ok = false;
      return value;
    }
  }
  r->ok = false; return 0;
}
static void mp_uint_put(Buffer *b, uint32_t x) {
  if (x < 128) put(b, (uint8_t)x);
  else if (x < 256) { put(b, 0xcc); putbe(b, x, 1); }
  else if (x < 65536) { put(b, 0xcd); putbe(b, x, 2); }
  else { put(b, 0xce); putbe(b, x, 4); }
}
static uint32_t mp_uint_get(Reader *r) {
  uint8_t tag = byte(r);
  if (tag < 128) return tag;
  unsigned w = tag == 0xcc ? 1u : tag == 0xcd ? 2u : tag == 0xce ? 4u : 0u;
  if (!w) { r->ok = false; return 0; }
  uint32_t x = (uint32_t)be(r, w);
  uint32_t min = w == 1 ? 128u : w == 2 ? 256u : 65536u;
  if (x < min) r->ok = false;
  return x;
}
static void mp_text_put(Buffer *b, size_t n) {
  if (n < 32) put(b, (uint8_t)(0xa0 | n));
  else if (n < 256) { put(b, 0xd9); putbe(b, n, 1); }
  else if (n < 65536) { put(b, 0xda); putbe(b, n, 2); }
  else { put(b, 0xdb); putbe(b, n, 4); }
}
static size_t mp_text_get(Reader *r) {
  uint8_t x = byte(r);
  if (x >= 0xa0 && x <= 0xbf) return x & 31;
  unsigned w = x == 0xd9 ? 1u : x == 0xda ? 2u : x == 0xdb ? 4u : 0u;
  if (!w) { r->ok = false; return 0; }
  uint32_t n = (uint32_t)be(r, w);
  uint32_t min = w == 1 ? 32u : w == 2 ? 256u : 65536u;
  if (n < min) r->ok = false;
  return n;
}
static void cbput(Buffer *b, unsigned major, uint32_t x) {
  if (x < 24) put(b, (uint8_t)(major * 32 + x));
  else if (x < 256) { put(b, (uint8_t)(major * 32 + 24)); putbe(b, x, 1); }
  else if (x < 65536) { put(b, (uint8_t)(major * 32 + 25)); putbe(b, x, 2); }
  else { put(b, (uint8_t)(major * 32 + 26)); putbe(b, x, 4); }
}
static uint32_t cbget(Reader *r, unsigned major) {
  uint8_t tag = byte(r);
  if ((tag >> 5) != major) { r->ok = false; return 0; }
  unsigned x = tag & 31;
  if (x < 24) return x;
  unsigned w = x == 24 ? 1u : x == 25 ? 2u : x == 26 ? 4u : 0u;
  if (!w) { r->ok = false; return 0; }
  uint32_t value = (uint32_t)be(r, w);
  uint32_t min = w == 1 ? 24u : w == 2 ? 256u : 65536u;
  if (value < min) r->ok = false;
  return value;
}
static bool encode(unsigned fmt, const uint8_t *src, size_t n, Buffer *out) {
  Reader r = {src, n, 0, true};
  while (r.pos < r.n) {
    size_t start = r.pos;
    Record v;
    if (!read_record(&r, &v)) return false;
    if (fmt == 0) {
      Buffer b = {NULL, 0, 0, true}, packed = {NULL, 0, 0, true};
      for (unsigned i = 0; i < 3; ++i) varput(&packed, v.value[i]);
      put(&b, 8); varput(&b, v.id); put(&b, 18); varput(&b, (uint32_t)v.len);
      append(&b, v.text, v.len); put(&b, 26); varput(&b, (uint32_t)packed.n);
      append(&b, packed.p, packed.n);
      if (!packed.ok || !b.ok || b.n > UINT32_MAX) { free(packed.p); free(b.p); return false; }
      varput(out, (uint32_t)b.n); append(out, b.p, b.n); free(packed.p); free(b.p);
    } else if (fmt == 1) {
      LIT(out, "\x83\xa2id"); mp_uint_put(out, v.id); LIT(out, "\xa4text");
      mp_text_put(out, v.len); append(out, v.text, v.len); LIT(out, "\xa6values\x93");
      for (unsigned i = 0; i < 3; ++i) mp_uint_put(out, v.value[i]);
    } else if (fmt == 2) {
      LIT(out, "\xa3\x62id"); cbput(out, 0, v.id); LIT(out, "\x64text");
      cbput(out, 3, (uint32_t)v.len); append(out, v.text, v.len); LIT(out, "\x66values\x83");
      for (unsigned i = 0; i < 3; ++i) cbput(out, 0, v.value[i]);
    } else if (fmt == 3) {
      size_t len = r.pos - start;
      put(out, 0x82);
      if (len < 126) put(out, (uint8_t)(0x80 | len));
      else if (len <= 65535) { put(out, 0xfe); putbe(out, len, 2); }
      else { put(out, 0xff); putbe(out, len, 8); }
      append(out, mask, 4);
      for (size_t i = 0; i < len; ++i) put(out, src[start + i] ^ mask[i & 3]);
    } else return false;
    if (!out->ok) return false;
  }
  return true;
}
static bool decode(unsigned fmt, const uint8_t *src, size_t n, Buffer *out) {
  Reader r = {src, n, 0, true};
  while (r.pos < r.n) {
    Record v = {0, {0, 0, 0}, NULL, 0};
    Buffer payload = {NULL, 0, 0, true};
    if (fmt == 0) {
      uint32_t len = varget(&r);
      const uint8_t *p = take(&r, len);
      if (!p) return false;
      Reader b = {p, len, 0, true};
      EXPECT(&b, "\x08"); v.id = varget(&b); EXPECT(&b, "\x12");
      v.len = varget(&b); v.text = take(&b, v.len);
      if (!v.text || !utf8(v.text, v.len)) return false;
      EXPECT(&b, "\x1a"); len = varget(&b); p = take(&b, len);
      if (!p) return false;
      Reader packed = {p, len, 0, true};
      for (unsigned i = 0; i < 3; ++i) v.value[i] = varget(&packed);
      if (!b.ok || b.pos != b.n || !packed.ok || packed.pos != packed.n) return false;
    } else if (fmt == 1) {
      EXPECT(&r, "\x83\xa2id"); v.id = mp_uint_get(&r); EXPECT(&r, "\xa4text");
      v.len = mp_text_get(&r); v.text = take(&r, v.len);
      if (!v.text || !utf8(v.text, v.len)) return false;
      EXPECT(&r, "\xa6values\x93");
      for (unsigned i = 0; i < 3; ++i) v.value[i] = mp_uint_get(&r);
    } else if (fmt == 2) {
      EXPECT(&r, "\xa3\x62id"); v.id = cbget(&r, 0); EXPECT(&r, "\x64text");
      v.len = cbget(&r, 3); v.text = take(&r, v.len);
      if (!v.text || !utf8(v.text, v.len)) return false;
      EXPECT(&r, "\x66values\x83");
      for (unsigned i = 0; i < 3; ++i) v.value[i] = cbget(&r, 0);
    } else if (fmt == 3) {
      EXPECT(&r, "\x82"); uint8_t tag = byte(&r);
      if (!(tag & 128)) return false;
      uint64_t len = tag & 127;
      if (len == 126) { len = be(&r, 2); if (len < 126) return false; }
      else if (len == 127) { len = be(&r, 8); if (len < 65536 || len >> 63) return false; }
      const uint8_t *key = take(&r, 4);
      if (!key || len > SIZE_MAX) return false;
      const uint8_t *p = take(&r, (size_t)len);
      if (!p) return false;
      for (size_t i = 0; i < (size_t)len; ++i) put(&payload, p[i] ^ key[i & 3]);
      if (!payload.ok) { free(payload.p); return false; }
      Reader b = {payload.p, payload.n, 0, true};
      if (!read_record(&b, &v) || b.pos != b.n) { free(payload.p); return false; }
    } else return false;
    if (!r.ok) { free(payload.p); return false; }
    raw(out, &v);
    free(payload.p);
    if (!out->ok) return false;
  }
  return true;
}
#else
bool wire_encode(unsigned, const uint8_t *, size_t, Buffer *);
bool wire_decode(unsigned, const uint8_t *, size_t, Buffer *);
#define encode wire_encode
#define decode wire_decode
#endif

static bool file_read(const char *path, Buffer *b) {
  FILE *f = fopen(path, "rb");
  if (!f) return false;
  uint8_t chunk[16384]; size_t n;
  while ((n = fread(chunk, 1, sizeof chunk, f)) != 0) append(b, chunk, n);
  bool ok = b->ok && !ferror(f);
  if (fclose(f)) ok = false;
  return ok;
}
static uint64_t now_ns(void) {
  struct timespec t;
  if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(2);
  return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}
static unsigned number(const char *s) {
  char *end; errno = 0; unsigned long n = strtoul(s, &end, 10);
  if (errno || !*s || *s == '-' || *end || n > 10000) exit(2);
  return (unsigned)n;
}
int main(int argc, char **argv) {
  if (argc != 7) return 2;
  const char *names[] = {"protobuf", "msgpack", "cbor", "websocket"};
  unsigned fmt = 0; while (fmt < 4 && strcmp(names[fmt], argv[1])) ++fmt;
  bool encoding = !strcmp(argv[2], "encode");
  if (fmt == 4 || (!encoding && strcmp(argv[2], "decode"))) return 2;
  bool reject = !strcmp(argv[4], "-");
  unsigned samples = number(argv[5]), warmup = number(argv[6]);
  if (!samples) return 2;
  Buffer input = {NULL, 0, 0, true}, expected = {NULL, 0, 0, true}, out = {NULL, 0, 0, true};
  if (!file_read(argv[3], &input) || (!reject && !file_read(argv[4], &expected))) return 2;
  uint64_t *times = (uint64_t *)calloc(samples, sizeof(*times));
  if (!times) return 2;
  bool valid = true;
  const uint8_t empty = 0;
  const uint8_t *data = input.p ? input.p : &empty;
  for (unsigned i = 0; i < samples + warmup; ++i) {
    out.n = 0; out.ok = true;
    uint64_t start = now_ns();
    bool ok = encoding ? encode(fmt, data, input.n, &out) : decode(fmt, data, input.n, &out);
    uint64_t elapsed = now_ns() - start;
    if (reject ? ok : (!ok || out.n != expected.n || (out.n && memcmp(out.p, expected.p, out.n)))) {
      valid = false; break;
    }
    if (i >= warmup) times[i - warmup] = elapsed;
  }
  if (valid) {
    if (reject) puts("{\"rejected\":true}");
    else {
      fputs("{\"ns_per_step\":[", stdout);
      for (unsigned i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", times[i]);
      puts("]}");
    }
  }
  free(input.p); free(expected.p); free(out.p); free(times);
  return valid ? 0 : 1;
}
