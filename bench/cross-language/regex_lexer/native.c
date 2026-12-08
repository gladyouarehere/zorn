/* Standalone I/O adapter for the C, C++, Rust and Zig kernels.
 * usage: OP PROGRAM INPUT, where OP is nfa, dfa or lex (lex ignores PROGRAM). */
#define _XOPEN_SOURCE 700
#include "native.h"
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static unsigned char *read_file(const char *path, size_t *len)
{
    FILE *f = fopen(path, "rb");
    if (!f) exit(2);
    size_t used = 0, cap = 65536;
    unsigned char *data = malloc(cap);
    if (!data) exit(2);
    for (;;) {
        if (used == cap) {
            if (cap > SIZE_MAX / 2) exit(2);
            cap *= 2;
            unsigned char *next = realloc(data, cap);
            if (!next) exit(2);
            data = next;
        }
        size_t got = fread(data + used, 1, cap - used, f);
        used += got;
        if (!got) { if (ferror(f)) exit(2); break; }
    }
    if (fclose(f)) exit(2);
    *len = used;
    return data;
}

static uint64_t now_ns(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(2);
    return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

int main(int argc, char **argv)
{
    if (argc != 4) return 2;
    int op = !strcmp(argv[1], "nfa") ? 0 : !strcmp(argv[1], "dfa") ? 1 : !strcmp(argv[1], "lex") ? 2 : -1;
    if (op < 0) return 2;
    size_t prog_len = 0, n = 0;
    unsigned char *prog = op == 2 ? NULL : read_file(argv[2], &prog_len);
    unsigned char *input = read_file(argv[3], &n);
    uint64_t out[9] = {0};
    uint64_t start = now_ns();
    int rc = op == 0 ? rx_nfa(prog, prog_len, input, n, out)
           : op == 1 ? rx_dfa(prog, prog_len, input, n, out)
                     : lex(input, n, out);
    uint64_t elapsed = now_ns() - start;
    int w;
    if (rc < 0) { fputs("invalid program or DFA state limit\n", stderr); return 1; }
    if (op < 2)
        w = printf("%" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n", out[0], out[1], out[2], out[3], elapsed);
    else if (rc)
        w = printf("error %" PRIu64 " %" PRIu64 "\n", out[0], elapsed);
    else {
        w = printf("ok");
        for (int i = 0; w >= 0 && i < 9; ++i) w = printf(" %" PRIu64, out[i]);
        if (w >= 0) w = printf(" %" PRIu64 "\n", elapsed);
    }
    free(prog);
    free(input);
    return w < 0 || fflush(stdout) ? 2 : 0;
}
