#define _XOPEN_SOURCE 700
#include "native.h"

#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static uint64_t nanos(void) {
    struct timespec time;
    if (clock_gettime(CLOCK_MONOTONIC, &time)) exit(2);
    return (uint64_t)time.tv_sec * 1000000000 + (uint64_t)time.tv_nsec;
}

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    int (*process)(const unsigned char *, size_t, FILE *);
    if (!strcmp(argv[1], "words")) process = words;
    else if (!strcmp(argv[1], "http")) process = http;
    else return 2;
    unsigned long iterations = strtoul(argv[3], NULL, 10);
    if (!iterations) return 2;

    FILE *input = fopen(argv[2], "rb");
    if (!input || fseek(input, 0, SEEK_END)) return 2;
    long size = ftell(input);
    if (size < 0 || fseek(input, 0, SEEK_SET)) return 2;
    unsigned char *data = malloc((size_t)size + 1);
    if (!data || fread(data, 1, (size_t)size, input) != (size_t)size || fclose(input)) return 2;

    for (unsigned long i = 0; i < iterations; ++i) {
        char *bytes = NULL;
        size_t length = 0;
        uint64_t start = nanos();
        FILE *out = open_memstream(&bytes, &length);
        if (!out) return 2;
        int status = process(data, (size_t)size, out);
        if (ferror(out) || fclose(out)) return 2;
        uint64_t elapsed = nanos() - start;
        if (status) { free(bytes); free(data); return status; }
        if (fwrite(bytes, 1, length, stdout) != length) return 2;
        fprintf(stderr, "%" PRIu64 "\n", elapsed);
        free(bytes);
    }
    free(data);
    return fflush(stdout) ? 2 : 0;
}
