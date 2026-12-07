#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifndef BYTE_ZIG
static const uint32_t k[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
    0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};
static uint32_t ror(uint32_t x, unsigned n) { return x >> n | x << (32u - n); }
static void sha256(const uint8_t *data, size_t n, uint32_t h[8]) {
  const uint32_t init[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
  memcpy(h, init, sizeof init);
  size_t total = ((n + 72) / 64) * 64;
  uint64_t bits = (uint64_t)n * 8;
  for (size_t block = 0; block < total; block += 64) {
    uint32_t w[64];
    for (size_t i = 0; i < 16; ++i) {
      uint32_t word = 0;
      for (size_t j = 0; j < 4; ++j) {
        size_t pos = block + i * 4 + j;
        uint32_t byte =
            pos < n    ? data[pos]
            : pos == n ? 128u
            : pos >= total - 8
                ? (uint32_t)((bits >> ((total - 1 - pos) * 8)) & 255)
                : 0u;
        word = word << 8 | byte;
      }
      w[i] = word;
    }
    for (size_t i = 16; i < 64; ++i) {
      uint32_t x = w[i - 15], y = w[i - 2];
      w[i] = w[i - 16] + (ror(x, 7) ^ ror(x, 18) ^ (x >> 3)) + w[i - 7] +
             (ror(y, 17) ^ ror(y, 19) ^ (y >> 10));
    }
    uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5],
             g = h[6], z = h[7];
    for (size_t i = 0; i < 64; ++i) {
      uint32_t t1 = z + (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) +
                    ((e & f) ^ (~e & g)) + k[i] + w[i];
      uint32_t t2 =
          (ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) + ((a & b) ^ (a & c) ^ (b & c));
      z = g;
      g = f;
      f = e;
      e = d + t1;
      d = c;
      c = b;
      b = a;
      a = t1 + t2;
    }
    h[0] += a;
    h[1] += b;
    h[2] += c;
    h[3] += d;
    h[4] += e;
    h[5] += f;
    h[6] += g;
    h[7] += z;
  }
}
static uint32_t crc32(const uint8_t *data, size_t n) {
  uint32_t table[256];
  for (unsigned i = 0; i < 256; ++i) {
    uint32_t c = i;
    for (unsigned j = 0; j < 8; ++j)
      c = (c >> 1) ^ ((c & 1) ? 0xedb88320u : 0u);
    table[i] = c;
  }
  uint32_t c = 0xffffffffu;
  for (size_t i = 0; i < n; ++i)
    c = table[(c ^ data[i]) & 255u] ^ (c >> 8);
  return c ^ 0xffffffffu;
}
static uint32_t fnv1a(const uint8_t *data, size_t n) {
  uint32_t h = 2166136261u;
  for (size_t i = 0; i < n; ++i)
    h = (h ^ data[i]) * 16777619u;
  return h;
}
static void extension(uint8_t *out, size_t *o, size_t n) {
  while (n >= 255) {
    out[(*o)++] = 255;
    n -= 255;
  }
  out[(*o)++] = (uint8_t)n;
}
static size_t compress_block(const uint8_t *data, size_t n, uint8_t *out) {
  uint32_t table[4096] = {0};
  size_t anchor = 0, pos = 0, o = 0;
  while (pos + 12 <= n) {
    uint32_t word = (uint32_t)data[pos] | (uint32_t)data[pos + 1] << 8 |
                    (uint32_t)data[pos + 2] << 16 |
                    (uint32_t)data[pos + 3] << 24;
    size_t slot = (word * 2654435761u) >> 20;
    uint32_t previous = table[slot];
    table[slot] = (uint32_t)(pos + 1);
    if (!previous) {
      ++pos;
      continue;
    }
    size_t candidate = previous - 1u, offset = pos - candidate;
    if (offset > 65535 || data[candidate] != data[pos] ||
        data[candidate + 1] != data[pos + 1] ||
        data[candidate + 2] != data[pos + 2] ||
        data[candidate + 3] != data[pos + 3]) {
      ++pos;
      continue;
    }
    size_t start = pos, len = 4;
    while (pos + len < n - 5 && data[candidate + len] == data[pos + len])
      ++len;
    pos += len;
    size_t lit = start - anchor, extra = len - 4;
    out[o++] =
        (uint8_t)((lit < 15 ? lit : 15) * 16 + (extra < 15 ? extra : 15));
    if (lit >= 15)
      extension(out, &o, lit - 15);
    memcpy(out + o, data + anchor, lit);
    o += lit;
    out[o++] = (uint8_t)offset;
    out[o++] = (uint8_t)(offset >> 8);
    if (extra >= 15)
      extension(out, &o, extra - 15);
    anchor = pos;
  }
  size_t lit = n - anchor;
  out[o++] = (uint8_t)((lit < 15 ? lit : 15) * 16);
  if (lit >= 15)
    extension(out, &o, lit - 15);
  memcpy(out + o, data + anchor, lit);
  o += lit;
  return o;
}
static bool decompress_block(const uint8_t *src, size_t n, uint8_t *out,
                             size_t capacity, size_t *written) {
  size_t pos = 0, o = 0;
  while (pos < n) {
    unsigned token = src[pos++];
    size_t lit = token >> 4;
    if (lit == 15) {
      unsigned part;
      do {
        if (pos == n)
          return false;
        part = src[pos++];
        lit += part;
      } while (part == 255);
    }
    if (lit > n - pos || lit > capacity - o)
      return false;
    memcpy(out + o, src + pos, lit);
    o += lit;
    pos += lit;
    if (pos == n) {
      *written = o;
      return true;
    }
    if (n - pos < 2)
      return false;
    size_t offset = (size_t)src[pos] | ((size_t)src[pos + 1] << 8);
    pos += 2;
    if (!offset || offset > o)
      return false;
    size_t len = (token & 15u) + 4u;
    if (len == 19) {
      unsigned part;
      do {
        if (pos == n)
          return false;
        part = src[pos++];
        len += part;
      } while (part == 255);
    }
    if (len > capacity - o)
      return false;
    for (size_t i = 0; i < len; ++i) {
      out[o] = out[o - offset];
      ++o;
    }
  }
  *written = o;
  return true;
}
#else
void sha256(const uint8_t *, size_t, uint32_t *);
uint32_t crc32(const uint8_t *, size_t);
uint32_t fnv1a(const uint8_t *, size_t);
size_t compress_block(const uint8_t *, size_t, uint8_t *);
bool decompress_block(const uint8_t *, size_t, uint8_t *, size_t, size_t *);
#endif
static uint64_t now_ns(void) {
  struct timespec t;
  if (clock_gettime(CLOCK_MONOTONIC, &t))
    exit(2);
  return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}
static unsigned number(const char *text) {
  char *end;
  errno = 0;
  unsigned long n = strtoul(text, &end, 10);
  if (errno || !*text || *text == '-' || *end || n > 10000)
    exit(2);
  return (unsigned)n;
}
int main(int argc, char **argv) {
  if (argc != 6 && argc != 7)
    return 2;
  unsigned op = number(argv[2]), warm = number(argv[3]),
           samples = number(argv[4]);
  if (op > 3 || !samples)
    return 2;
  FILE *f = fopen(argv[1], "rb");
  if (!f || fseek(f, 0, SEEK_END))
    return 2;
  long sz = ftell(f);
  if (sz < 0 || fseek(f, 0, SEEK_SET))
    return 2;
  size_t n = (size_t)sz;
  if (n > (SIZE_MAX - 64) / 2)
    return 2;
  uint8_t *data = (uint8_t *)malloc(n ? n : 1),
          *compressed = (uint8_t *)malloc(2 * n + 64),
          *output = (uint8_t *)malloc(n ? n : 1);
  uint64_t *times = (uint64_t *)calloc(samples, sizeof *times);
  if (!data || !compressed || !output || !times || fread(data, 1, n, f) != n ||
      fclose(f))
    return 2;
  char digest[65] = "";
  size_t clen = 0;
  for (unsigned i = 0; i < warm + samples; ++i) {
    uint32_t h[8] = {0};
    size_t outlen = 0;
    bool valid = true;
    uint64_t start = now_ns();
    if (op == 0)
      sha256(data, n, h);
    else if (op == 1)
      h[0] = crc32(data, n);
    else if (op == 2)
      h[0] = fnv1a(data, n);
    else {
      clen = compress_block(data, n, compressed);
      valid = decompress_block(compressed, clen, output, n, &outlen);
    }
    uint64_t elapsed = now_ns() - start;
    if (op == 3) {
      if (!valid || outlen != n || memcmp(data, output, n)) {
        fprintf(stderr, "roundtrip mismatch\n");
        return 2;
      }
    } else {
      unsigned words = op == 0 ? 8u : 1u;
      for (unsigned j = 0; j < words; ++j)
        snprintf(digest + 8u * j, 9, "%08" PRIx32, h[j]);
      if (strcmp(digest, argv[5])) {
        fprintf(stderr, "digest mismatch: %s\n", digest);
        return 2;
      }
    }
    if (i >= warm)
      times[i - warm] = elapsed;
  }
  if (op == 3 && argc == 7) {
    f = fopen(argv[6], "wb");
    if (!f)
      return 2;
    size_t w = fwrite(compressed, 1, clen, f);
    if (fclose(f) || w != clen)
      return 2;
  }
  printf("{\"digest\":\"%s\",\"ns_per_step\":[", digest);
  for (unsigned i = 0; i < samples; ++i)
    printf("%s%" PRIu64, i ? "," : "", times[i]);
  puts("]}");
  free(data);
  free(compressed);
  free(output);
  free(times);
  return 0;
}
