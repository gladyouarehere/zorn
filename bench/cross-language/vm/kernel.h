#ifndef VM_BENCH_KERNEL_H
#define VM_BENCH_KERNEL_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct { int64_t op, arg; } instruction_t;
typedef struct { int64_t op, value; } node_t;
typedef struct { int64_t registers[8], memory[128]; uint64_t steps; } result_t;
void vm_run(const instruction_t *code, size_t length, result_t *result);
int64_t ast_run(const node_t *tree, size_t index, uint64_t *visits);
#ifdef __cplusplus
}
#endif
#endif
