#define _XOPEN_SOURCE 700
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

extern bool zig_text(const unsigned char *, size_t, uint32_t, uint64_t *, uint64_t *);
static uint64_t clock_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts)) abort();
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}
int main(int argc, char **argv) {
    if (argc != 5) return 2;
    unsigned long op = strtoul(argv[2], NULL, 10), warmup = strtoul(argv[3], NULL, 10), samples = strtoul(argv[4], NULL, 10);
    if (op > 5 || !samples) return 2;
    FILE *f = fopen(argv[1], "rb");
    if (!f || fseek(f, 0, SEEK_END)) return 2;
    long n = ftell(f);
    if (n < 0 || fseek(f, 0, SEEK_SET)) return 2;
    unsigned char *data = malloc(n ? (size_t)n : 1);
    uint64_t *ns = calloc(samples, sizeof(*ns)), *counts = calloc(samples, sizeof(*counts));
    if (!data || !ns || !counts || fread(data, 1, (size_t)n, f) != (size_t)n || fclose(f)) return 2;
    uint64_t expected = 0; bool accepted = false;
    for (unsigned long i = 0; i < warmup + samples; i++) {
        uint64_t sum, allocations;
        uint64_t start = clock_ns();
        bool ok = zig_text(data, (size_t)n, (uint32_t)op, &sum, &allocations);
        uint64_t elapsed = clock_ns() - start;
        if (!i) { accepted = ok; expected = sum; }
        else if (ok != accepted || sum != expected) return 2;
        if (i >= warmup) { ns[i-warmup] = elapsed; counts[i-warmup] = allocations; }
    }
    printf("{\"accepted\":%s,\"checksum\":%llu,\"ns_per_step\":[", accepted ? "true" : "false", (unsigned long long)expected);
    for (unsigned long i = 0; i < samples; i++) printf("%s%llu", i ? "," : "", (unsigned long long)ns[i]);
    printf("],\"allocation_calls\":[");
    for (unsigned long i = 0; i < samples; i++) printf("%s%llu", i ? "," : "", (unsigned long long)counts[i]);
    puts("]}");
    free(data); free(ns); free(counts);
    return 0;
}
