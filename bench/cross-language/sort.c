#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static void die(const char *error) { fprintf(stderr, "%s\n", error); exit(1); }
static uint64_t nsec(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts)) die("clock failed");
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}
static int number_cmp(int64_t a, int64_t b) { return (a > b) - (a < b); }
#ifndef SORT_ZIG
static size_t number_digit(int64_t a, size_t p) { return ((uint32_t)(a + INT64_C(2147483648)) >> (p * 8)) & 255U; }
#endif
static uint32_t number_hash(int64_t a) {
    if (a < -INT64_C(2147483648) || a > INT64_C(2147483647)) die("integer outside input range");
    uint32_t x = (uint32_t)(a + INT64_C(2147483648)), h = UINT32_C(2166136261);
    for (unsigned i = 0; i < 4; ++i) h = (h ^ ((x >> (i * 8)) & 255U)) * UINT32_C(16777619);
    return h;
}
static int64_t number_parse(const char *s) {
    char *end; long long value = strtoll(s, &end, 10);
    if (end == s || (*end != '\n' && *end != '\0')) die("invalid integer input");
    return (int64_t)value;
}
static int text_cmp(const char *a, const char *b) {
    for (size_t i = 0; i < 10; ++i) if (a[i] != b[i]) return a[i] < b[i] ? -1 : 1;
    return 0;
}
#ifndef SORT_ZIG
static size_t text_digit(const char *a, size_t p) { return (unsigned char)a[9 - p]; }
#endif
static uint32_t text_hash(const char *a) {
    uint32_t h = UINT32_C(2166136261);
    for (size_t i = 0; i < 10; ++i) h = (h ^ (unsigned char)a[i]) * UINT32_C(16777619);
    return h;
}
static char *text_parse(const char *s) {
    if (strlen(s) != 11 || s[10] != '\n') die("invalid text input");
    char *v = malloc(11); if (!v) die("allocation failed");
    memcpy(v, s, 10); v[10] = '\0'; return v;
}
typedef char *text_value;
#ifdef SORT_ZIG
extern void zig_number_execute(int64_t **, int64_t **, size_t, uint32_t, size_t *);
extern void zig_text_execute(text_value **, text_value **, size_t, uint32_t, size_t *);
#endif
#define PREFIX number_
#define TYPE int64_t
#define CMP number_cmp
#define DIGIT number_digit
#define HASH number_hash
#define PARSE number_parse
#define DESTROY(x) ((void)(x))
#define SENTINEL INT64_C(2147483648)
#define PASSES 4
#define ZIG_EXEC zig_number_execute
#include "sort_c.inc"
#undef PREFIX
#undef TYPE
#undef CMP
#undef DIGIT
#undef HASH
#undef PARSE
#undef DESTROY
#undef SENTINEL
#undef PASSES
#undef ZIG_EXEC
#define PREFIX text_
#define TYPE text_value
#define CMP text_cmp
#define DIGIT text_digit
#define HASH text_hash
#define PARSE text_parse
#define DESTROY(x) free(x)
#define SENTINEL "~~~~~~~~~~"
#define PASSES 10
#define ZIG_EXEC zig_text_execute
#include "sort_c.inc"
#undef PREFIX
#undef TYPE
#undef CMP
#undef DIGIT
#undef HASH
#undef PARSE
#undef DESTROY
#undef SENTINEL
#undef PASSES
#undef ZIG_EXEC
int main(int argc, char **argv) {
    if (argc != 7) die("kind algorithm input warmup samples checksum required");
    unsigned warmup = (unsigned)strtoul(argv[4], NULL, 10), samples = (unsigned)strtoul(argv[5], NULL, 10);
    uint64_t expected = (uint64_t)strtoull(argv[6], NULL, 10);
    if (!samples) die("invalid samples");
    if (!strcmp(argv[1], "i64")) number_run(argv[2], argv[3], warmup, samples, expected);
    else if (!strcmp(argv[1], "string")) text_run(argv[2], argv[3], warmup, samples, expected);
    else die("invalid kind");
    return 0;
}
