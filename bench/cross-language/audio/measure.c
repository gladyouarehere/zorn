#define _XOPEN_SOURCE 700
#include "measure.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static uint64_t monotonic_ns(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts)) {
        perror("clock_gettime");
        exit(2);
    }
    return (uint64_t)ts.tv_sec * UINT64_C(1000000000) + (uint64_t)ts.tv_nsec;
}

static unsigned long count(const char *arg)
{
    char *end;
    unsigned long n = strtoul(arg, &end, 10);
    if (end == arg || *end || n > 65536) {
        fprintf(stderr, "invalid buffer count: %s\n", arg);
        exit(2);
    }
    return n;
}

int audio_measure(char **args, audio_callback step, void *context)
{
    unsigned long warmup = count(args[0]), buffers = count(args[1]);
    if (!buffers) return 2;
    uint64_t *ns = malloc(buffers * sizeof *ns);
    int16_t *pcm = malloc(buffers * AUDIO_SAMPLES * sizeof *pcm);
    int rc = 2;
    if (!ns || !pcm) goto done;

    /* Fault in the capture storage before measurement. */
    for (unsigned long i = 0; i < buffers; ++i) {
        ns[i] = 0;
        memset(pcm + i * AUDIO_SAMPLES, 0, AUDIO_SAMPLES * sizeof *pcm);
    }
    for (unsigned long i = 0; i < warmup; ++i)
        if (!step(context)) goto done;

    uint64_t start = monotonic_ns();
    for (unsigned long i = 0; i < buffers; ++i) {
        uint64_t begin = monotonic_ns();
        const int16_t *output = step(context);
        ns[i] = monotonic_ns() - begin;
        if (!output) goto done;
        memcpy(pcm + i * AUDIO_SAMPLES, output, AUDIO_SAMPLES * sizeof *pcm);
    }
    uint64_t elapsed = monotonic_ns() - start;

    FILE *f = fopen(args[2], "wb");
    if (!f) { perror(args[2]); goto done; }
    unsigned long written = 0;
    for (; written < buffers; ++written) {
        unsigned char bytes[2 * AUDIO_SAMPLES];
        for (size_t j = 0; j < AUDIO_SAMPLES; ++j) {
            uint16_t value = (uint16_t)pcm[written * AUDIO_SAMPLES + j];
            bytes[2 * j] = (unsigned char)value;
            bytes[2 * j + 1] = (unsigned char)(value >> 8);
        }
        if (fwrite(bytes, 1, sizeof bytes, f) != sizeof bytes) break;
    }
    if (fclose(f) || written != buffers) {
        fprintf(stderr, "cannot write PCM capture\n");
        goto done;
    }
    printf("%" PRIu64 "\n", elapsed);
    for (unsigned long i = 0; i < buffers; ++i) printf("%" PRIu64 "\n", ns[i]);
    rc = fflush(stdout) == 0 ? 0 : 2;
done:
    free(ns);
    free(pcm);
    return rc;
}
