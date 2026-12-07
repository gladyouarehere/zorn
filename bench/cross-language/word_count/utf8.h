#ifndef WORD_COUNT_UTF8_H
#define WORD_COUNT_UTF8_H
#include <stddef.h>
#include <stdint.h>

/* Return the width of one strictly valid UTF-8 scalar, or zero. */
static inline size_t decode(const unsigned char *p, size_t n, uint32_t *value) {
    if (!n) return 0;
    unsigned c = p[0];
    size_t width;
    uint32_t v, minimum;
    if (c < 0x80) { *value = c; return 1; }
    if (c >= 0xc2 && c <= 0xdf) { width = 2; v = c & 31; minimum = 0x80; }
    else if (c >= 0xe0 && c <= 0xef) { width = 3; v = c & 15; minimum = 0x800; }
    else if (c >= 0xf0 && c <= 0xf4) { width = 4; v = c & 7; minimum = 0x10000; }
    else return 0;
    if (n < width) return 0;
    for (size_t i = 1; i < width; ++i) {
        if ((p[i] & 0xc0) != 0x80) return 0;
        v = (v << 6) | (p[i] & 63);
    }
    if (v < minimum || v > 0x10ffff || (v >= 0xd800 && v <= 0xdfff)) return 0;
    *value = v;
    return width;
}

static inline int whitespace(uint32_t c) {
    return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xa0 ||
           c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
           c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
}
#endif
