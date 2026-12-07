/* Standalone I/O adapter for C, C++, Rust, and Zig kernels. */
#define _XOPEN_SOURCE 700
#include "native.h"
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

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
        size_t available = cap - used;
        size_t count = available < 65536 ? available : 65536;
        size_t got = fread(data + used, 1, count, f);
        used += got;
        if (!got) { if (ferror(f)) exit(2); break; }
    }
    if (fclose(f)) exit(2);
    *len = used;
    return data;
}

int main(int argc, char **argv)
{
    if (argc != 6) return 2;
    char *end;
    errno = 0;
    unsigned long op = strtoul(argv[1], &end, 10);
    if (errno || *end || op > 2) return 2;
    unsigned long n = strtoul(argv[2], &end, 10);
    if (errno || *end || n > UINT32_MAX) return 2;
    unsigned long iterations = strtoul(argv[5], &end, 10);
    if (errno || *end || !iterations || iterations > 65536) return 2;
    if (op == 0) {
        if (n > 30) return 2;
        void *stretch = tree_new((uint32_t)n + 1);
        if (printf("%" PRIu64 "\n", tree_check(stretch)) < 0) return 2;
        tree_drop(stretch);
        void *retained = tree_new((uint32_t)n);
        if (printf("%" PRIu64 "\n", tree_check(retained)) < 0) return 2;
        for (unsigned long i = 0; i < iterations; ++i) {
            void *root = tree_new((uint32_t)n);
            if (printf("%" PRIu64 "\n", tree_check(root)) < 0) return 2;
            tree_drop(root);
        }
        if (printf("%" PRIu64 "\n", tree_check(retained)) < 0) return 2;
        tree_drop(retained);
        return fflush(stdout) ? 2 : 0;
    }
    size_t tables_len;
    unsigned char *tables = read_file(argv[3], &tables_len);
    if (tables_len != 620) return 2;
    size_t input_len = 0;
    unsigned char *input = op == 2 ? read_file(argv[4], &input_len) : NULL;
    size_t capacity = op == 2 ? input_len + input_len / 60 + 256 : (size_t)n + n / 60 + 256;
    unsigned char *out = malloc(capacity ? capacity : 1);
    if (!out) return 2;
    size_t output_len = op == 1 ? fasta((uint32_t)n, tables, out) : revcomp(input, input_len, tables, out);
    if (output_len > capacity || fwrite(out, 1, output_len, stdout) != output_len || fflush(stdout)) return 2;
    free(out);
    free(input);
    free(tables);
    return 0;
}
