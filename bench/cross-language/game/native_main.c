#define _XOPEN_SOURCE 700
#include "kernel.h"
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static uint64_t now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts))
        exit(2);
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}
int main(int argc, char **argv) {
    if (argc != 5) {
        fprintf(stderr, "usage: game MODE AMOUNT PARAMETER OUTPUT\n");
        return 2;
    }
    char *end;
    unsigned long mode = strtoul(argv[1], &end, 10);
    if (*end || mode > 2)
        return 2;
    unsigned long amount = strtoul(argv[2], &end, 10);
    if (*end || !amount || amount > 1000000)
        return 2;
    unsigned long parameter = strtoul(argv[3], &end, 10);
    if (*end || (mode < 2 && parameter > 1) || (mode == 0 && amount > 12) ||
        (mode == 2 && (parameter < 32 || parameter > 1024 || parameter % 32)))
        return 2;
    struct result out = {0};
    uint64_t start = now_ns();
    if (run_kernel((uint32_t)mode, (uint32_t)amount, (uint32_t)parameter, &out))
        return 1;
    uint64_t elapsed = now_ns() - start;
    if (mode == 2) {
        FILE *f = fopen(argv[4], "wb");
        if (!f)
            return 1;
        for (size_t i = 0; i < out.grid_len; ++i) {
            uint32_t w = out.grid[i];
            for (uint32_t j = 0; j < 4; ++j)
                if (fputc((int)((w >> (8 * j)) & 255), f) == EOF)
                    return 1;
        }
        if (fclose(f))
            return 1;
    }
    printf("{\"elapsed_ns\":%" PRIu64 ",\"nodes\":%" PRIu64 ",\"best\":%" PRId32, elapsed, out.nodes,
           out.best);
    const char *names[] = {"scores", "visits", "points"};
    for (size_t j = 0; j < 3; ++j) {
        printf(",\"%s\":[", names[j]);
        for (size_t i = 0; i < 7; ++i)
            if (j == 0)
                printf("%s%" PRId32, i ? "," : "", out.scores[i]);
            else
                printf("%s%" PRIu32, i ? "," : "", j == 1 ? out.visits[i] : out.points[i]);
        putchar(']');
    }
    puts("}");
    free_grid(out.grid, out.grid_len);
    return 0;
}
