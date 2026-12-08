#define _XOPEN_SOURCE 700
#include "kernel.h"
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

typedef struct { result_t vm; int64_t ast; uint64_t visits, vm_ns, ast_ns; } sample_t;
static uint64_t now_ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}
static int number(const char *s, unsigned long *v) {
    char *end; errno = 0; *v = strtoul(s, &end, 10);
    return !errno && *s && *s != '-' && !*end;
}
int main(int argc, char **argv) {
    if (argc != 4) return 2;
    unsigned long warmup, count;
    if (!number(argv[2], &warmup) || !number(argv[3], &count) || !count || warmup > 10000 || count > 10000) return 2;
    FILE *f = fopen(argv[1], "r"); size_t length; instruction_t code[512];
    if (!f || fscanf(f, "%zu", &length) != 1 || !length || length > 512) return 2;
    for (size_t i = 0; i < length; i++)
        if (fscanf(f, "%" SCNd64 " %" SCNd64, &code[i].op, &code[i].arg) != 2 || code[i].op < 0 || code[i].op >= 32) return 2;
    if (fclose(f)) return 2;
    node_t tree[511];
    for (size_t i = 0; i < 511; i++) {
        tree[i].op = i >= 255 ? 0 : i >= 127 && i % 3 == 2 ? 3 : i % 2 == 0 ? 1 : 2;
        tree[i].value = i >= 255 ? (int64_t)(i % 7 + 1) : (int64_t)i;
    }
    sample_t *samples = calloc(warmup + count, sizeof *samples);
    if (!samples) return 2;
    for (unsigned long i = 0; i < warmup + count; i++) {
        sample_t *s = &samples[i];
        uint64_t start = now_ns(); vm_run(code, length, &s->vm); s->vm_ns = now_ns() - start;
        start = now_ns(); s->ast = ast_run(tree, 0, &s->visits); s->ast_ns = now_ns() - start;
    }
    putchar('[');
    for (unsigned long i = 0; i < warmup + count; i++) {
        sample_t *s = &samples[i];
        printf("%s{\"vm\":{\"registers\":[", i ? "," : "");
        for (size_t j = 0; j < 8; j++) printf("%s%" PRId64, j ? "," : "", s->vm.registers[j]);
        fputs("],\"memory\":[", stdout);
        for (size_t j = 0; j < 128; j++) printf("%s%" PRId64, j ? "," : "", s->vm.memory[j]);
        printf("],\"steps\":%" PRIu64 "},\"ast\":%" PRId64 ",\"ast_visits\":%" PRIu64
               ",\"vm_ns\":%" PRIu64 ",\"ast_ns\":%" PRIu64 "}", s->vm.steps, s->ast, s->visits, s->vm_ns, s->ast_ns);
    }
    puts("]"); free(samples); return 0;
}
