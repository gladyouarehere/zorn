/* Shared driver for independently allocated C++, Rust, and Zig tables. */
#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

void *table_create(size_t count);
uint64_t table_checksum(const void *table);
void table_destroy(void *table);

static uint64_t now_ns(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts)) abort();
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static void checkpoint(const char *phase, const void *table)
{
    printf("{\"phase\":\"%s\",\"checksum\":%" PRIu64 "}\n", phase, table_checksum(table));
    fflush(stdout);
    if (getchar() != '\n') exit(2);
}

int main(int argc, char **argv)
{
    if (argc != 4) return 2;
    size_t count = (size_t)strtoul(argv[1], NULL, 10);
    size_t warmup = (size_t)strtoul(argv[2], NULL, 10);
    size_t samples = (size_t)strtoul(argv[3], NULL, 10);
    if (!count || !samples) return 2;
    uint64_t expected = 3 * (uint64_t)count;
    uint64_t *times = calloc(samples, sizeof(*times));
    uint64_t *releases = calloc(samples, sizeof(*releases));
    void *retained = table_create(count);
    if (!times || !releases || !retained || table_checksum(retained) != expected) return 2;
    checkpoint("retained", retained);
    void *transient = table_create(count);
    if (!transient || table_checksum(transient) != expected) return 2;
    checkpoint("transient", transient);
    table_destroy(transient);
    for (size_t i = 0; i < warmup + samples; i++) {
        uint64_t start = now_ns();
        transient = table_create(count);
        if (!transient || table_checksum(transient) != expected) return 2;
        uint64_t release_start = now_ns();
        table_destroy(transient);
        uint64_t end = now_ns();
        if (i >= warmup) {
            times[i - warmup] = end - start;
            releases[i - warmup] = end - release_start;
        }
    }
    uint64_t result = table_checksum(retained);
    if (result != expected) return 2;
    printf("{\"checksum\":%" PRIu64 ",\"cycle_ns\":[", result);
    for (size_t i = 0; i < samples; i++) printf("%s%" PRIu64, i ? "," : "", times[i]);
    printf("],\"release_ns\":[");
    for (size_t i = 0; i < samples; i++) printf("%s%" PRIu64, i ? "," : "", releases[i]);
    puts("]}");
    table_destroy(retained);
    free(times);
    free(releases);
    return 0;
}
