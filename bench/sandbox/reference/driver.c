#define _XOPEN_SOURCE 700
#include "scene.h"

#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static uint64_t now_ns(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t) != 0) {
        perror("clock_gettime");
        exit(1);
    }
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static size_t number(const char *text)
{
    char *end;
    errno = 0;
    uintmax_t value = strtoumax(text, &end, 10);
    if (errno || !*text || *end || *text == '-' || value > SIZE_MAX) {
        fprintf(stderr, "invalid integer: %s\n", text);
        exit(2);
    }
    return (size_t)value;
}

static void samples(const char *name, const uint64_t *values, size_t count)
{
    printf(",\"%s\":[", name);
    for (size_t i = 0; i < count; ++i)
        printf("%s%" PRIu64, i ? "," : "", values[i]);
    putchar(']');
}
static long peak_rss_kib(void)
{
    FILE *status = fopen("/proc/self/status", "r");
    if (!status) { perror("/proc/self/status"); exit(1); }
    char line[256];
    long rss = 0;
    while (fgets(line, sizeof line, status)) {
        if (sscanf(line, "VmHWM: %ld kB", &rss) == 1) break;
    }
    if (fclose(status) || rss <= 0) {
        fprintf(stderr, "cannot read peak RSS\n");
        exit(1);
    }
    return rss;
}


int main(int argc, char **argv)
{
    if (argc != 5 && argc != 9) {
        fprintf(stderr, "usage: driver verify WIDTH HEIGHT FRAMES | measure WIDTH HEIGHT WARMUP SAMPLES BATCHES BATCH_FRAMES PERIOD_NS\n");
        return 2;
    }
    int verify = strcmp(argv[1], "verify") == 0;
    if ((!verify && strcmp(argv[1], "measure") != 0) || (verify ? argc != 5 : argc != 9))
        return 2;
    size_t width = number(argv[2]), height = number(argv[3]);
    sandbox_scene *scene = sandbox_scene_create(width, height);
    if (!scene) {
        fprintf(stderr, "cannot allocate scene\n");
        return 1;
    }
    if (verify) {
        size_t count = number(argv[4]);
        if (!count) return 2;
        printf("{\"checksums\":[");
        for (size_t i = 0; i < count; ++i) {
            sandbox_scene_step(scene);
            printf("%s\"%016" PRIx64 "\"", i ? "," : "", sandbox_scene_checksum(scene));
        }
        puts("]}");
        sandbox_scene_destroy(scene);
        return 0;
    }

    size_t warmup = number(argv[4]), count = number(argv[5]);
    size_t batches = number(argv[6]), batch_frames = number(argv[7]), period = number(argv[8]);
    if (!warmup || !count || !batches || !batch_frames || !period ||
        warmup > 10000 || count > 10000 || batches > 10000) return 2;
    uint64_t *w = calloc(warmup, sizeof *w), *latency = calloc(count, sizeof *latency);
    uint64_t *late = calloc(count, sizeof *late), *throughput = calloc(batches, sizeof *throughput);
    if (!w || !latency || !late || !throughput) return 1;
    for (size_t i = 0; i < warmup; ++i) {
        uint64_t start = now_ns();
        sandbox_scene_step(scene);
        w[i] = now_ns() - start;
    }
    uint64_t deadline = now_ns();
    for (size_t i = 0; i < count; ++i) {
        struct timespec target = { .tv_sec = (time_t)(deadline / UINT64_C(1000000000)),
                                   .tv_nsec = (long)(deadline % UINT64_C(1000000000)) };
        int result;
        while ((result = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &target, NULL)) == EINTR) {}
        if (result) { errno = result; perror("clock_nanosleep"); return 1; }
        uint64_t start = now_ns();
        late[i] = start > deadline ? start - deadline : 0;
        sandbox_scene_step(scene);
        latency[i] = now_ns() - start;
        deadline += period;
    }
    for (size_t i = 0; i < batches; ++i) {
        uint64_t start = now_ns();
        for (size_t j = 0; j < batch_frames; ++j) sandbox_scene_step(scene);
        throughput[i] = now_ns() - start;
    }
    printf("{\"peak_rss_kib\":%ld", peak_rss_kib());
    samples("warmup_ns", w, warmup);
    samples("latency_ns", latency, count);
    samples("schedule_lateness_ns", late, count);
    samples("throughput_batch_ns", throughput, batches);
    puts("}");
    free(w); free(latency); free(late); free(throughput);
    sandbox_scene_destroy(scene);
    return 0;
}
