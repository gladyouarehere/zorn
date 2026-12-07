/* Shared child program for the sysio benchmark (see README.md).
 *
 *   child exit K       exit immediately with status K (0..255)
 *   child source N     write N pattern bytes to stdout, then exit 0
 *   child sink         read stdin to EOF, print "COUNT S1 S2\n", exit 0
 *
 * Pattern byte at stream offset i: (i * 167 + 13) % 251.
 * Checksum over the stream: s1 += byte; s2 += s1 (unsigned 64-bit, never wraps
 * for the 64 MiB maximum). */
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CHUNK 65536
#define PERIOD 251

static int parse_u64(const char *s, uint64_t *out)
{
    if (!*s) return 0;
    uint64_t v = 0;
    for (; *s; ++s) {
        if (*s < '0' || *s > '9' || v > (UINT64_MAX - 9) / 10) return 0;
        v = v * 10 + (uint64_t)(*s - '0');
    }
    *out = v;
    return 1;
}

static int write_all(int fd, const unsigned char *p, size_t n)
{
    while (n) {
        ssize_t w = write(fd, p, n);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return 0;
        p += w;
        n -= (size_t)w;
    }
    return 1;
}

int main(int argc, char **argv)
{
    uint64_t n = 0;
    if (argc == 3 && strcmp(argv[1], "exit") == 0 && parse_u64(argv[2], &n) && n <= 255)
        return (int)n;
    if (argc == 3 && strcmp(argv[1], "source") == 0 && parse_u64(argv[2], &n)) {
        static unsigned char pattern[CHUNK + PERIOD];
        for (size_t i = 0; i < sizeof pattern; ++i) pattern[i] = (unsigned char)((i * 167 + 13) % PERIOD);
        uint64_t sent = 0;
        while (sent < n) {
            size_t count = n - sent < CHUNK ? (size_t)(n - sent) : CHUNK;
            if (!write_all(1, pattern + sent % PERIOD, count)) return 3;
            sent += count;
        }
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "sink") == 0) {
        static unsigned char buf[CHUNK];
        uint64_t count = 0, s1 = 0, s2 = 0;
        for (;;) {
            ssize_t r = read(0, buf, sizeof buf);
            if (r < 0 && errno == EINTR) continue;
            if (r < 0) return 3;
            if (r == 0) break;
            for (ssize_t i = 0; i < r; ++i) {
                s1 += buf[i];
                s2 += s1;
            }
            count += (uint64_t)r;
        }
        char line[96];
        int len = snprintf(line, sizeof line, "%llu %llu %llu\n", (unsigned long long)count,
                           (unsigned long long)s1, (unsigned long long)s2);
        return write_all(1, (const unsigned char *)line, (size_t)len) ? 0 : 3;
    }
    fputs("usage: child exit K | source N | sink\n", stderr);
    return 2;
}
