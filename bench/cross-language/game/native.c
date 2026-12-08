#include "kernel.h"
#include <stdlib.h>
#include <string.h>

#define SEED UINT32_C(0x12345678)
struct board {
    uint64_t cur, opp, mask;
};
static uint64_t move(uint64_t mask, uint32_t col) {
    uint32_t shift = col * 7;
    return (mask + (UINT64_C(1) << shift)) & (UINT64_C(63) << shift);
}
static int won(uint64_t b) {
    const uint32_t shifts[] = {1, 7, 6, 8};
    for (size_t i = 0; i < 4; ++i) {
        uint64_t m = b & (b >> shifts[i]);
        if (m & (m >> (2 * shifts[i])))
            return 1;
    }
    return 0;
}
static struct board play(struct board b, uint64_t bit) {
    struct board next = {b.opp, b.cur | bit, b.mask | bit};
    return next;
}
static struct board initial(uint32_t fixture) {
    static const uint32_t positions[2][8] = {{3, 2, 3, 2, 4, 1, 4, 1}, {3, 3, 2, 4, 2, 4, 0, 0}};
    struct board b = {0, 0, 0};
    uint32_t len = fixture ? 6 : 8;
    for (uint32_t i = 0; i < len; ++i)
        b = play(b, move(b.mask, positions[fixture][i]));
    return b;
}
static int32_t search(struct board b, uint32_t depth, int32_t alpha, int32_t beta, uint64_t *nodes) {
    ++*nodes;
    if (!depth)
        return 0;
    int32_t best = -9999;
    for (uint32_t col = 0; col < 7; ++col) {
        uint64_t bit = move(b.mask, col);
        if (!bit)
            continue;
        int32_t value =
            won(b.cur | bit) ? 100 + (int32_t)depth : -search(play(b, bit), depth - 1, -beta, -alpha, nodes);
        if (value > best)
            best = value;
        if (value > alpha)
            alpha = value;
        if (alpha >= beta)
            break;
    }
    return best == -9999 ? 0 : best;
}
static void alphabeta(uint32_t depth, uint32_t fixture, struct result *out) {
    struct board b = initial(fixture);
    out->nodes = 1;
    int32_t best = -10000;
    for (uint32_t col = 0; col < 7; ++col) {
        uint64_t bit = move(b.mask, col);
        int32_t value =
            bit ? (won(b.cur | bit) ? 100 + (int32_t)depth
                                    : -search(play(b, bit), depth - 1, -10000, 10000, &out->nodes))
                : -9999;
        out->scores[col] = value;
        if (value > best) {
            best = value;
            out->best = (int32_t)col;
        }
    }
}
struct node {
    struct board b;
    uint32_t parent, child[7], visits, points, depth, terminal;
};
static uint32_t random_next(uint32_t *seed) {
    *seed = *seed * UINT32_C(1664525) + UINT32_C(1013904223);
    return *seed;
}
static int has_move(uint64_t mask) {
    for (uint32_t c = 0; c < 7; ++c)
        if (move(mask, c))
            return 1;
    return 0;
}
static int mcts(uint32_t iterations, uint32_t fixture, struct result *out) {
    struct node *tree = (struct node *)calloc((size_t)iterations + 1, sizeof *tree);
    if (!tree)
        return 1;
    tree[0].b = initial(fixture);
    uint32_t len = 1, seed = SEED;
    for (uint32_t iteration = 0; iteration < iterations; ++iteration) {
        uint32_t idx = 0;
        while (!tree[idx].terminal) {
            struct node *n = &tree[idx];
            uint32_t col;
            for (col = 0; col < 7; ++col) {
                uint64_t bit = move(n->b.mask, col);
                if (bit && !n->child[col]) {
                    uint32_t child = len++;
                    n->child[col] = child;
                    struct node *next = &tree[child];
                    next->b = play(n->b, bit);
                    next->parent = idx;
                    next->depth = n->depth + 1;
                    next->terminal =
                        won(n->b.cur | bit) ? (n->depth % 2 ? 1 : 3) : (!has_move(next->b.mask) ? 2 : 0);
                    idx = child;
                    break;
                }
            }
            if (col < 7)
                break;
            uint64_t best = 0;
            uint32_t chosen = 0;
            for (col = 0; col < 7; ++col) {
                uint32_t c = n->child[col];
                if (!c)
                    continue;
                const struct node *child = &tree[c];
                uint64_t gain = n->depth % 2 ? 2 * child->visits - child->points : child->points;
                uint64_t value = gain * UINT64_C(1000000) / child->visits +
                                 (uint64_t)n->visits * UINT64_C(1000000) / child->visits;
                if (!chosen || value > best) {
                    best = value;
                    chosen = c;
                }
            }
            idx = chosen;
        }
        uint32_t points;
        if (tree[idx].terminal)
            points = tree[idx].terminal - 1;
        else {
            struct board b = tree[idx].b;
            uint32_t depth = tree[idx].depth;
            for (;;) {
                uint32_t count = 0;
                for (uint32_t c = 0; c < 7; ++c)
                    if (move(b.mask, c))
                        ++count;
                if (!count) {
                    points = 1;
                    break;
                }
                uint32_t selected = random_next(&seed) % count;
                uint64_t bit = 0;
                for (uint32_t c = 0; c < 7; ++c) {
                    bit = move(b.mask, c);
                    if (bit && selected-- == 0)
                        break;
                }
                if (won(b.cur | bit)) {
                    points = depth % 2 ? 0 : 2;
                    break;
                }
                b = play(b, bit);
                ++depth;
            }
        }
        for (;;) {
            tree[idx].visits++;
            tree[idx].points += points;
            if (!idx)
                break;
            idx = tree[idx].parent;
        }
    }
    out->nodes = len;
    uint32_t best = 0;
    for (uint32_t c = 0; c < 7; ++c) {
        uint32_t child = tree[0].child[c];
        if (child) {
            out->visits[c] = tree[child].visits;
            out->points[c] = tree[child].points;
        }
        if (out->visits[c] > best) {
            best = out->visits[c];
            out->best = (int32_t)c;
        }
    }
    free(tree);
    return 0;
}
static int life(uint32_t generations, uint32_t size, struct result *out) {
    size_t stride = size / 32, len = stride * size;
    uint32_t *a = (uint32_t *)malloc(len * sizeof *a);
    uint32_t *b = (uint32_t *)calloc(len, sizeof *b);
    if (!a || !b) {
        free(a);
        free(b);
        return 1;
    }
    uint32_t seed = SEED;
    for (size_t i = 0; i < len; ++i)
        a[i] = random_next(&seed);
    for (uint32_t gen = 0; gen < generations; ++gen) {
        for (size_t y = 0; y < size; ++y) {
            for (size_t x = 0; x < stride; ++x) {
                size_t i = y * stride + x;
                uint32_t m[8];
                uint32_t above = y ? a[i - stride] : 0;
                uint32_t center = a[i];
                uint32_t below = y + 1 < size ? a[i + stride] : 0;
                m[0] = (above << 1) | (y && x ? a[i - stride - 1] >> 31 : 0);
                m[1] = above;
                m[2] = (above >> 1) | (y && x + 1 < stride ? a[i - stride + 1] << 31 : 0);
                m[3] = (center << 1) | (x ? a[i - 1] >> 31 : 0);
                m[4] = (center >> 1) | (x + 1 < stride ? a[i + 1] << 31 : 0);
                m[5] = (below << 1) | (y + 1 < size && x ? a[i + stride - 1] >> 31 : 0);
                m[6] = below;
                m[7] = (below >> 1) | (y + 1 < size && x + 1 < stride ? a[i + stride + 1] << 31 : 0);
                uint32_t ones = 0, twos = 0, fours = 0, eights = 0;
                for (size_t k = 0; k < 8; ++k) {
                    uint32_t c1 = ones & m[k];
                    ones ^= m[k];
                    uint32_t c2 = twos & c1;
                    twos ^= c1;
                    uint32_t c3 = fours & c2;
                    fours ^= c2;
                    eights ^= c3;
                }
                uint32_t common = twos & ~fours & ~eights;
                b[i] = common & (ones | center);
            }
        }
        uint32_t *tmp = a;
        a = b;
        b = tmp;
    }
    free(b);
    out->grid = a;
    out->grid_len = len;
    return 0;
}
int run_kernel(uint32_t mode, uint32_t amount, uint32_t parameter, struct result *out) {
    if (mode == 0) {
        alphabeta(amount, parameter, out);
        return 0;
    }
    if (mode == 1)
        return mcts(amount, parameter, out);
    return life(amount, parameter, out);
}

void free_grid(uint32_t *grid, size_t len) {
    (void)len;
    free(grid);
}
