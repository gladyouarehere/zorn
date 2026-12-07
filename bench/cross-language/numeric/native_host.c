#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

void numeric_kernel(uint32_t mode, size_t n, double *a, double *b, double *c, uint8_t *pixels);
static uint64_t now_ns(void) { struct timespec t; if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(2); return (uint64_t)t.tv_sec*1000000000u+(uint64_t)t.tv_nsec; }
int main(int argc, char **argv)
{
    if (argc != 5) { fprintf(stderr, "usage: native MODE SIZE INPUT OUTPUT\n"); return 2; }
    char *end; unsigned long mode = strtoul(argv[1], &end, 10); if (*end || mode > 3) return 2;
    unsigned long n = strtoul(argv[2], &end, 10); if (*end || n < 2 || n > 65536) return 2;
    if ((mode == 1 && (n & (n - 1))) || (mode != 1 && n > 512)) return 2;
    size_t count = mode == 0 ? n*n : mode == 1 ? n : 0;
    size_t countc = mode == 0 ? count : mode == 1 ? 32 : 0;
    size_t npix = mode >= 2 ? n*n*4 : 0;
    double *a = calloc(count ? count : 1, sizeof *a), *b = calloc(count ? count : 1, sizeof *b);
    double *c = calloc(countc ? countc : 1, sizeof *c); uint8_t *pix = calloc(npix ? npix : 1, 1);
    FILE *f = fopen(argv[3], "rb");
    if (!a || !b || !c || !pix || !f || fread(a, sizeof *a, count, f) != count ||
        fread(b, sizeof *b, count, f) != count || (mode == 1 && fread(c, sizeof *c, countc, f) != countc) ||
        fgetc(f) != EOF || fclose(f)) { fprintf(stderr, "invalid input\n"); return 2; }
    uint64_t start = now_ns(); numeric_kernel((uint32_t)mode, n, a, b, c, pix); uint64_t elapsed = now_ns()-start;
    f = fopen(argv[4], "wb"); if (!f) return 2;
    int bad = mode == 0 ? fwrite(c, sizeof *c, count, f) != count : mode == 1 ?
        (fwrite(a, sizeof *a, count, f) != count || fwrite(b, sizeof *b, count, f) != count) :
        fwrite(pix, 1, npix, f) != npix;
    if (fclose(f) || bad) return 2;
    printf("{\"elapsed_ns\":%" PRIu64 "}\n", elapsed);
    free(a); free(b); free(c); free(pix); return 0;
}
