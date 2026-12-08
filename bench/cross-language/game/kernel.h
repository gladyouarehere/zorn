#ifndef ZORN_GAME_KERNEL_H
#define ZORN_GAME_KERNEL_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
struct result {
    uint64_t nodes;
    int32_t best;
    int32_t scores[7];
    uint32_t visits[7];
    uint32_t points[7];
    uint32_t *grid;
    size_t grid_len;
};
int run_kernel(uint32_t mode, uint32_t amount, uint32_t parameter, struct result *out);
void free_grid(uint32_t *grid, size_t len);
#ifdef __cplusplus
}
#endif
#endif
