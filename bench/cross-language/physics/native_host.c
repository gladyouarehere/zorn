#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
void physics_kernel(uint32_t, size_t, double *, double *, double *, double *, double *, double *, double *);
static uint64_t now_ns(void) { struct timespec t; if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(2); return (uint64_t)t.tv_sec*1000000000u+(uint64_t)t.tv_nsec; }
int main(int argc, char **argv) {
    if (argc != 5) return 2;
    char *end; unsigned long mode=strtoul(argv[1],&end,10); if (*end || mode>1) return 2;
    unsigned long n=strtoul(argv[2],&end,10); if (*end || n<2 || n>(mode ? 10000u : 512u)) return 2;
    size_t count=mode ? n : n*n;
    double *v[7]; for (int i=0;i<7;i++) if (!(v[i]=(double *)calloc(count,sizeof(double)))) return 2;
    FILE *f=fopen(argv[3],"rb"); if (!f) return 2;
    int inputs=mode ? 5 : 1;
    for (int i=0;i<inputs;i++) if (fread(v[i],sizeof(double),count,f)!=count) return 2;
    if (fgetc(f)!=EOF || fclose(f)) return 2;
    uint64_t start=now_ns(); physics_kernel((uint32_t)mode,n,v[0],v[1],v[2],v[3],v[4],v[5],v[6]); uint64_t elapsed=now_ns()-start;
    f=fopen(argv[4],"wb"); if (!f) return 2;
    int outputs=mode ? 4 : 1;
    for (int i=0;i<outputs;i++) if (fwrite(v[i],sizeof(double),count,f)!=count) return 2;
    if (fclose(f)) return 2;
    printf("{\"elapsed_ns\":%" PRIu64 "}\n",elapsed);
    for (int i=0;i<7;i++) free(v[i]);
    return 0;
}
