/* Columnar query benchmark: launcher for the Zig kernel in columnar.zig.
 * usage: columnar ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join) */
#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

typedef struct {
    uint32_t n, m;
    uint32_t *cust, *grp, *quantity, *price, *discount, *date, *dkey, *region;
} table_t;

typedef struct {
    uint64_t count, total;
    uint32_t digest;
} result_t;

extern bool columnar_generate(table_t *t, uint32_t n);
extern void columnar_release(table_t *t);
extern bool columnar_run(const table_t *t, uint32_t mode, result_t *r);

static void fail(const char *what) {
    fprintf(stderr, "columnar: %s\n", what);
    exit(2);
}

static uint64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static uint32_t arg(const char *s, uint32_t max) {
    char *end;
    unsigned long v = strtoul(s, &end, 10);
    if (*s < '0' || *s > '9' || *end || v > max)
        fail("usage: columnar ROWS MODE WARMUP ITERATIONS");
    return (uint32_t)v;
}

int main(int argc, char **argv) {
    if (argc != 5)
        fail("usage: columnar ROWS MODE WARMUP ITERATIONS");
    uint32_t n = arg(argv[1], 1u << 24), mode = arg(argv[2], 2), warmup = arg(argv[3], 1000),
             iterations = arg(argv[4], 1000);
    if (!n)
        fail("ROWS must be positive");
    static const char *names[] = {"filter", "aggregate", "join"};
    table_t t;
    uint64_t start = now_ns();
    if (!columnar_generate(&t, n))
        fail("out of memory");
    uint64_t generate_ns = now_ns() - start;
    result_t *results = calloc(iterations ? iterations : 1, sizeof *results);
    uint64_t *elapsed = calloc(iterations ? iterations : 1, sizeof *elapsed);
    if (!results || !elapsed)
        fail("out of memory");
    result_t scratch;
    for (uint32_t k = 0; k < warmup; k++)
        if (!columnar_run(&t, mode, &scratch))
            fail("out of memory");
    for (uint32_t k = 0; k < iterations; k++) {
        start = now_ns();
        bool ok = columnar_run(&t, mode, &results[k]);
        elapsed[k] = now_ns() - start;
        if (!ok)
            fail("out of memory");
    }
    printf("{\"rows\":%" PRIu32 ",\"mode\":\"%s\",\"generate_ns\":%" PRIu64, n, names[mode], generate_ns);
    const char *fields[] = {"elapsed_ns", "counts", "totals", "digests"};
    for (int f = 0; f < 4; f++) {
        printf(",\"%s\":[", fields[f]);
        for (uint32_t k = 0; k < iterations; k++) {
            uint64_t v = f == 0 ? elapsed[k] : f == 1 ? results[k].count : f == 2 ? results[k].total : results[k].digest;
            printf("%s%" PRIu64, k ? "," : "", v);
        }
        putchar(']');
    }
    puts("}");
    free(results), free(elapsed);
    columnar_release(&t);
    return 0;
}
