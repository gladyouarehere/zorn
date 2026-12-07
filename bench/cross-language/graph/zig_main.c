#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
struct node {
    uint32_t to[4], weight[4], count, distance, seen, indegree, previous;
};
struct item {
    uint32_t key, vertex, distance;
};
extern uint64_t graph_kernel(uint32_t, uint32_t, struct node *, struct item *, uint32_t *, uint32_t *,
                             uint32_t *, uint32_t *, uint32_t *);
static uint64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}
int main(int argc, char **argv) {
    if (argc != 3)
        return 2;
    uint32_t n = (uint32_t)strtoul(argv[1], NULL, 10), mode = (uint32_t)strtoul(argv[2], NULL, 10), len = 0,
             path_len = 0;
    uint64_t start = now_ns();
    struct node *nodes = calloc(n, sizeof *nodes);
    struct item *heap = malloc(((size_t)n * 4 + 1) * sizeof *heap);
    uint32_t *queue = malloc((size_t)n * sizeof *queue), *order = malloc((size_t)n * sizeof *order);
    uint32_t *path = malloc((size_t)n * sizeof *path);
    if (!nodes || !heap || !queue || !order || !path)
        return 2;
    uint64_t checksum = graph_kernel(n, mode, nodes, heap, queue, order, &len, path, &path_len);
    free(nodes);
    free(heap);
    free(queue);
    uint64_t elapsed = now_ns() - start;
    printf("{\"checksum\":%" PRIu64 ",\"elapsed_ns\":%" PRIu64 ",\"order\":[", checksum, elapsed);
    for (uint32_t i = 0; i < len; i++)
        printf("%s%" PRIu32, i ? "," : "", order[i]);
    printf("],\"path\":[");
    for (uint32_t i = 0; i < path_len; i++)
        printf("%s%" PRIu32, i ? "," : "", path[i]);
    puts("]}");
    free(order);
    free(path);
    return 0;
}
