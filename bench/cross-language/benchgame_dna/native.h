#ifndef BENCHGAME_DNA_NATIVE_H
#define BENCHGAME_DNA_NATIVE_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
void *tree_new(uint32_t depth);
uint64_t tree_check(const void *root);
void tree_drop(void *root);
size_t fasta(uint32_t size, const unsigned char *tables, unsigned char *out);
size_t revcomp(const unsigned char *input, size_t n, const unsigned char *tables, unsigned char *out);
#ifdef __cplusplus
}
#endif
#endif
