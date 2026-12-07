/* Matched Are We Fast Yet kernels; see AWFY-LICENSE.md. */
#include "bench_ref.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(AWFY_SIEVE)
#define DEFAULT_SIZE 5000
#define FLAG_CAPACITY 33554432

static uint64_t kernel(uint32_t size, bool *flags)
{
    for (size_t i = 0; i < size; i++) flags[i] = true;
    int32_t count = 0;
    int32_t limit = (int32_t)size;
    for (int32_t i = 2; i <= limit; i++) {
        if (flags[i - 1]) {
            count++;
            int32_t k = i + i;
            while (k <= limit) {
                flags[k - 1] = false;
                k += i;
            }
        }
    }
    return (uint64_t)count;
}
#elif defined(AWFY_QUEENS)
#define DEFAULT_SIZE 8
#define BOARD_CAPACITY 12

typedef struct {
    bool free_rows[BOARD_CAPACITY];
    bool free_maxs[2 * BOARD_CAPACITY];
    bool free_mins[2 * BOARD_CAPACITY];
    int32_t queen_rows[BOARD_CAPACITY];
} board_t;

static bool get_row_column(const board_t *b, size_t row, size_t column, size_t size)
{
    return b->free_rows[row] && b->free_maxs[column + row] && b->free_mins[column + size - 1 - row];
}

static void set_row_column(board_t *b, size_t row, size_t column, size_t size, bool free_slot)
{
    b->free_rows[row] = free_slot;
    b->free_maxs[column + row] = free_slot;
    b->free_mins[column + size - 1 - row] = free_slot;
}

static bool place_queen(board_t *b, size_t column, size_t size)
{
    for (size_t row = 0; row < size; row++) {
        if (get_row_column(b, row, column, size)) {
            b->queen_rows[row] = (int32_t)column;
            set_row_column(b, row, column, size, false);
            if (column + 1 == size || place_queen(b, column + 1, size)) return true;
            set_row_column(b, row, column, size, true);
        }
    }
    return false;
}

static bool solve(size_t size)
{
    board_t b;
    for (size_t i = 0; i < BOARD_CAPACITY; i++) {
        b.free_rows[i] = true;
        b.queen_rows[i] = -1;
    }
    for (size_t i = 0; i < 2 * BOARD_CAPACITY; i++) {
        b.free_maxs[i] = true;
        b.free_mins[i] = true;
    }
    if (!place_queen(&b, 0, size)) return false;
    int32_t sum = 0;
    for (size_t row = 0; row < size; row++) {
        if (b.queen_rows[row] < 0) return false;
        sum += b.queen_rows[row];
    }
    return sum == (int32_t)(size * (size - 1) / 2);
}

static uint64_t kernel(uint32_t size)
{
    volatile uint32_t runtime_size = size;
    bool result = true;
    for (int i = 0; i < 10; i++) result = result && solve(runtime_size);
    return result ? 1 : 0;
}
#elif defined(AWFY_MANDELBROT)
#define DEFAULT_SIZE 130

static uint64_t kernel(uint32_t size)
{
    uint64_t sum = 0;
    uint32_t byte_acc = 0, bit_num = 0;
    for (uint32_t y = 0; y < size; y++) {
        double ci = 2.0 * (double)y / (double)size - 1.0;
        for (uint32_t x = 0; x < size; x++) {
            double zrzr = 0.0, zi = 0.0, zizi = 0.0;
            double cr = 2.0 * (double)x / (double)size - 1.5;
            uint32_t z = 0, escape = 0;
            bool not_done = true;
            while (not_done && z < 50) {
                double zr = zrzr - zizi + cr;
                zi = 2.0 * zr * zi + ci;
                zrzr = zr * zr;
                zizi = zi * zi;
                if (zrzr + zizi > 4.0) {
                    not_done = false;
                    escape = 1;
                }
                z++;
            }
            byte_acc = (byte_acc << 1) + escape;
            bit_num++;
            if (bit_num == 8) {
                sum += (uint64_t)byte_acc;
                byte_acc = 0;
                bit_num = 0;
            } else if (x == size - 1) {
                byte_acc <<= 8 - bit_num;
                sum += (uint64_t)byte_acc;
                byte_acc = 0;
                bit_num = 0;
            }
        }
    }
    return sum;
}
#elif defined(AWFY_PERMUTE)
#define DEFAULT_SIZE 6
#define PERMUTE_CAPACITY 11

typedef struct {
    int32_t count;
    int32_t v[PERMUTE_CAPACITY];
} permuter_t;

static void swap_elements(permuter_t *p, size_t i, size_t j)
{
    int32_t tmp = p->v[i];
    p->v[i] = p->v[j];
    p->v[j] = tmp;
}

static void permute_prefix(permuter_t *p, size_t n)
{
    p->count++;
    if (n != 0) {
        size_t n1 = n - 1;
        permute_prefix(p, n1);
        /* AWFY visits i = n1, n1 - 1, ..., 0. */
        for (size_t i = n; i-- > 0;) {
            swap_elements(p, n1, i);
            permute_prefix(p, n1);
            swap_elements(p, n1, i);
        }
    }
}

static uint64_t kernel(uint32_t size)
{
    permuter_t p = {0};
    /* Distinct elements make every swap move data; AWFY's zero-filled array cannot show one. */
    for (size_t i = 0; i < size; i++) p.v[i] = (int32_t)i;
    permute_prefix(&p, size);
    /* Every swap is undone after its recursive call, so the array must be restored. */
    for (size_t i = 0; i < size; i++)
        if (p.v[i] != (int32_t)i) return 0;
    return (uint64_t)p.count;
}
#else
#error "select one AWFY workload"
#endif

typedef struct {
    uint64_t checksum;
    uint32_t size;
#if defined(AWFY_SIEVE)
    bool flags[FLAG_CAPACITY];
#endif
} state_t;

static void init(void *memory)
{
    state_t *s = memory;
    s->checksum = 0;
    s->size = DEFAULT_SIZE;
}

int bench_ref_set_size(void *memory, uint32_t size)
{
    if (!size) return 0;
#if defined(AWFY_SIEVE)
    if (size > FLAG_CAPACITY) return 0;
#elif defined(AWFY_QUEENS)
    if (size > BOARD_CAPACITY) return 0;
#elif defined(AWFY_PERMUTE)
    if (size > PERMUTE_CAPACITY) return 0;
#endif
    ((state_t *)memory)->size = size;
    return 1;
}

static void step(void *memory, double dt)
{
    state_t *s = memory;
    (void)dt;
#if defined(AWFY_SIEVE)
    s->checksum = kernel(s->size, s->flags);
#else
    s->checksum = kernel(s->size);
#endif
}

static uint64_t result(const void *memory) { return ((const state_t *)memory)->checksum; }

const bench_ref_t *bench_ref_describe(void)
{
    static const bench_ref_t ref = {"awfy", sizeof(state_t), init, step, BENCH_RESULT_U64, result, NULL};
    return &ref;
}
