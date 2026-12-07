/* Scalar Benchmarks Game tree and FASTA kernels with individually allocated nodes. */
#include "native.h"
#include <stdlib.h>
#include <string.h>

typedef struct Node { struct Node *left, *right; } Node;
static Node *make_tree(uint32_t depth)
{
    Node *left = depth ? make_tree(depth - 1) : NULL;
    Node *right = depth ? make_tree(depth - 1) : NULL;
    Node *node = malloc(sizeof(*node));
    if (!node) abort();
    node->left = left;
    node->right = right;
    return node;
}
static uint64_t check(const Node *node)
{
    return 1 + (node->left ? check(node->left) + check(node->right) : 0);
}
static void drop(Node *node)
{
    if (node->left) { drop(node->left); drop(node->right); }
    free(node);
}
void *tree_new(uint32_t depth) { return make_tree(depth); }
uint64_t tree_check(const void *root) { return check(root); }
void tree_drop(void *root) { drop(root); }
size_t fasta(uint32_t size, const unsigned char *t, unsigned char *out)
{
    size_t n = size / 10, p = 0;
    uint32_t seed = 42;
    const size_t lengths[] = {2 * n, 3 * n, size - 5 * n};
    const size_t headers[] = {543, 565, 590}, header_lens[] = {22, 25, 30};
    const double ip[] = {.27,.12,.12,.27,.02,.02,.02,.02,.02,.02,.02,.02,.02,.02,.02};
    const double hp[] = {.3029549426680,.1979883004921,.1975473066391,.3015094502008};
    const unsigned char ib[] = "acgtBDHKMNRSVWY", hb[] = "acgt";
    double iub[15], homo[4], sum = 0;
    for (size_t i = 0; i < 15; ++i) { sum += ip[i]; iub[i] = sum; }
    sum = 0;
    for (size_t i = 0; i < 4; ++i) { sum += hp[i]; homo[i] = sum; }
    for (size_t r = 0; r < 3; ++r) {
        memcpy(out + p, t + headers[r], header_lens[r]); p += header_lens[r];
        for (size_t i = 0; i < lengths[r]; ++i) {
            unsigned char base;
            if (!r) base = t[i % 287];
            else {
                seed = (seed * 3877 + 29573) % 139968;
                double random = (double)seed / 139968.0;
                size_t index = 0;
                if (r == 1) { while (index < 14 && random >= iub[index]) ++index; base = ib[index]; }
                else { while (index < 3 && random >= homo[index]) ++index; base = hb[index]; }
            }
            out[p++] = base;
            if (i % 60 == 59) out[p++] = '\n';
        }
        if (lengths[r] % 60) out[p++] = '\n';
    }
    return p;
}
size_t revcomp(const unsigned char *in, size_t len, const unsigned char *t, unsigned char *out)
{
    size_t pos = 0, p = 0;
    while (pos < len) {
        if (in[pos] != '>') abort();
        while (pos < len) { unsigned char c = in[pos++]; out[p++] = c; if (c == '\n') break; }
        size_t start = pos;
        while (pos < len && in[pos] != '>') ++pos;
        size_t cursor = pos, line = 0;
        while (cursor > start) {
            unsigned char c = in[--cursor];
            if (c != '\n' && c != '\r') {
                unsigned char value = t[287 + c];
                if (!value) abort();
                out[p++] = value;
                if (++line == 60) { out[p++] = '\n'; line = 0; }
            }
        }
        if (line) out[p++] = '\n';
    }
    return p;
}
