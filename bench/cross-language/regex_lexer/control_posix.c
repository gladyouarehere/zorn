/* C POSIX regex control: PATTERN INPUT, prints LINES MATCHED LINESUM 0 NS.
 * Each line is copied into a NUL-terminated buffer and searched with regexec. */
#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <regex.h>
#include <stdint.h>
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
    if (argc != 3) return 2;
    size_t pat_len = 0, n = 0;
    unsigned char *pat = read_file(argv[1], &pat_len);
    unsigned char *in = read_file(argv[2], &n);
    char *pattern = malloc(pat_len + 1);
    char *line = malloc(n + 1);
    if (!pattern || !line) return 2;
    memcpy(pattern, pat, pat_len);
    pattern[pat_len] = '\0';
    uint64_t lines = 0, matched = 0, linesum = 0;
    uint64_t start = now_ns();
    regex_t re;
    if (regcomp(&re, pattern, REG_EXTENDED | REG_NOSUB)) { fputs("regcomp failed\n", stderr); return 1; }
    size_t pos = 0;
    while (pos < n) {
        const unsigned char *nl = memchr(in + pos, '\n', n - pos);
        size_t end = nl ? (size_t)(nl - in) : n;
        ++lines;
        memcpy(line, in + pos, end - pos);
        line[end - pos] = '\0';
        int rc = regexec(&re, line, 0, NULL, 0);
        if (rc == 0) { ++matched; linesum += lines; }
        else if (rc != REG_NOMATCH) { fputs("regexec failed\n", stderr); return 1; }
        pos = end + 1;
    }
    uint64_t elapsed = now_ns() - start;
    regfree(&re);
    int w = printf("%" PRIu64 " %" PRIu64 " %" PRIu64 " 0 %" PRIu64 "\n", lines, matched, linesum, elapsed);
    free(line);
    free(pattern);
    free(pat);
    free(in);
    return w < 0 || fflush(stdout) ? 2 : 0;
}
