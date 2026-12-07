// Adapt one upstream C++ benchmark, one matched-layout C++ kernel, or one
// statically linked native kernel to bench_host.
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <new>
extern "C" {
#include "bench_ref.h"
}

#if defined(AWFY_INPUT_SIEVE) && !defined(AWFY_SIEVE)
constexpr uint32_t flag_capacity = 33554432;
#elif defined(AWFY_INPUT_QUEENS) && !defined(AWFY_QUEENS)
constexpr uint32_t board_capacity = 12;
#elif defined(AWFY_INPUT_PERMUTE) && !defined(AWFY_PERMUTE)
constexpr uint32_t permute_capacity = 11;
#endif

#if defined(AWFY_KERNEL)
#if defined(AWFY_INPUT_SIEVE)
extern "C" __attribute__((visibility("hidden"))) uint64_t awfy_kernel(uint32_t size, bool *flags);
#else
extern "C" __attribute__((visibility("hidden"))) uint64_t awfy_kernel(uint32_t size);
#endif
#elif defined(AWFY_SIEVE)
#include "sieve.h"
using Workload = Sieve;
#elif defined(AWFY_QUEENS)
#include "queens.h"
using Workload = Queens;
#elif defined(AWFY_MANDELBROT)
#include "mandelbrot.h"
using Workload = Mandelbrot;
#elif defined(AWFY_PERMUTE)
#include "permute.h"
using Workload = Permute;
#elif defined(AWFY_STORAGE)
#include "storage.h"
using Workload = Storage;
#elif defined(AWFY_BOUNCE)
#include "bounce.h"
using Workload = Bounce;
#elif defined(AWFY_MATCHED_BOUNCE)
#include "bounce.hpp"
#elif defined(AWFY_LIST)
#include "list.h"
#elif defined(AWFY_LIST_ARENA)
#include "list_arena.hpp"
#elif defined(AWFY_TOWERS)
#include <cstdlib>
#include <iostream>
#include "towers.h"
#elif defined(AWFY_TOWERS_ARENA)
#include <cstdlib>
#include "towers_arena.hpp"
#elif defined(AWFY_MATCHED_SIEVE)
static uint64_t matched_kernel(uint32_t size, bool *flags) {
    std::fill_n(flags, size, true);
    int32_t prime_count = 0;
    int32_t limit = static_cast<int32_t>(size);
    for (int32_t i = 2; i <= limit; i += 1) {
        if (flags[i - 1]) {
            prime_count += 1;
            int32_t k = i + i;
            while (k <= limit) {
                flags[k - 1] = false;
                k += i;
            }
        }
    }
    return static_cast<uint64_t>(prime_count);
}
#elif defined(AWFY_MATCHED_QUEENS)
struct MatchedBoard {
    bool free_rows[board_capacity];
    bool free_maxs[2 * board_capacity];
    bool free_mins[2 * board_capacity];
    int32_t queen_rows[board_capacity];
};

static bool matched_get_rc(const MatchedBoard &b, size_t r, size_t c, size_t size) {
    return b.free_rows[r] && b.free_maxs[c + r] && b.free_mins[c + size - 1 - r];
}

static void matched_set_rc(MatchedBoard &b, size_t r, size_t c, size_t size, bool free) {
    b.free_rows[r] = free;
    b.free_maxs[c + r] = free;
    b.free_mins[c + size - 1 - r] = free;
}

static bool matched_place_queen(MatchedBoard &b, size_t c, size_t size) {
    for (size_t r = 0; r < size; ++r) {
        if (matched_get_rc(b, r, c, size)) {
            b.queen_rows[r] = static_cast<int32_t>(c);
            matched_set_rc(b, r, c, size, false);
            if (c + 1 == size) {
                return true;
            }
            if (matched_place_queen(b, c + 1, size)) {
                return true;
            }
            matched_set_rc(b, r, c, size, true);
        }
    }
    return false;
}

static bool matched_solve_queen(size_t size) {
    MatchedBoard b;
    std::fill_n(b.free_rows, board_capacity, true);
    std::fill_n(b.free_maxs, 2 * board_capacity, true);
    std::fill_n(b.free_mins, 2 * board_capacity, true);
    std::fill_n(b.queen_rows, board_capacity, -1);
    __asm__ __volatile__("" : "+m"(b) : : "memory");
    bool ok = matched_place_queen(b, 0, size);
    __asm__ __volatile__("" : "+m"(b) : : "memory");
    if (!ok) {
        return false;
    }
    int32_t cols_sum = 0;
    for (size_t row = 0; row < size; ++row) {
        if (b.queen_rows[row] < 0) {
            return false;
        }
        cols_sum += b.queen_rows[row];
    }
    return cols_sum == static_cast<int32_t>(size * (size - 1) / 2);
}

static uint64_t matched_kernel(uint32_t size) {
    bool result = true;
    for (int32_t run = 0; run < 10; ++run) {
        result = result && matched_solve_queen(size);
    }
    return result ? 1 : 0;
}
#elif defined(AWFY_MATCHED_MANDELBROT)
static uint64_t matched_kernel(uint32_t size) {
    uint64_t sum = 0;
    uint32_t byte_acc = 0;
    uint32_t bit_num = 0;
    uint32_t y = 0;
    while (y < size) {
        const double ci = 2.0 * static_cast<double>(y) / static_cast<double>(size) - 1.0;
        uint32_t x = 0;
        while (x < size) {
            double zrzr = 0.0;
            double zi = 0.0;
            double zizi = 0.0;
            const double cr = 2.0 * static_cast<double>(x) / static_cast<double>(size) - 1.5;
            uint32_t z = 0;
            bool not_done = true;
            uint32_t escape = 0;
            while (not_done && z < 50) {
                const double zr = zrzr - zizi + cr;
                zi = 2.0 * zr * zi + ci;
                zrzr = zr * zr;
                zizi = zi * zi;
                if (zrzr + zizi > 4.0) {
                    not_done = false;
                    escape = 1;
                }
                z += 1;
            }
            byte_acc = (byte_acc << 1) + escape;
            bit_num += 1;
            if (bit_num == 8) {
                sum += static_cast<uint64_t>(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            } else if (x == size - 1) {
                byte_acc <<= (8 - bit_num);
                sum += static_cast<uint64_t>(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            }
            x += 1;
        }
        y += 1;
    }
    return sum;
}
#elif defined(AWFY_MATCHED_PERMUTE)
struct MatchedPermuter {
    int32_t count;
    int32_t v[permute_capacity];
};

static void matched_swap(MatchedPermuter &p, size_t i, size_t j) {
    const int32_t tmp = p.v[i];
    p.v[i] = p.v[j];
    p.v[j] = tmp;
}

static void matched_permute(MatchedPermuter &p, size_t n) {
    p.count += 1;
    if (n != 0) {
        const size_t n1 = n - 1;
        matched_permute(p, n1);
        // AWFY visits i = n1, n1 - 1, ..., 0.
        for (size_t i = n; i-- > 0;) {
            matched_swap(p, n1, i);
            matched_permute(p, n1);
            matched_swap(p, n1, i);
        }
    }
}

static uint64_t matched_kernel(uint32_t size) {
    MatchedPermuter p{};
    // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
    for (uint32_t i = 0; i < size; ++i) {
        p.v[i] = static_cast<int32_t>(i);
    }
    __asm__ __volatile__("" : "+m"(p) : : "memory");
    matched_permute(p, size);
    __asm__ __volatile__("" : "+m"(p) : : "memory");
    // Every swap is undone after its recursive call, so the array must be restored.
    for (uint32_t i = 0; i < size; ++i) {
        if (p.v[i] != static_cast<int32_t>(i)) {
            return 0;
        }
    }
    return static_cast<uint64_t>(p.count);
}
#endif

struct State {
    uint64_t checksum;
    uint32_t size;
#if defined(AWFY_SIEVE) || defined(AWFY_QUEENS) || defined(AWFY_MANDELBROT) || defined(AWFY_STORAGE) || \
    defined(AWFY_PERMUTE) || defined(AWFY_BOUNCE)
    Workload workload;
#elif defined(AWFY_INPUT_SIEVE)
    bool flags[flag_capacity];
#endif
};

static void init(void *memory) {
    State *s = new (memory) State{};
    s->size = AWFY_SIZE;
}

extern "C" int bench_ref_set_size(void *memory, uint32_t size) {
    if (!size) return 0;
#if defined(AWFY_SIEVE) || defined(AWFY_QUEENS) || defined(AWFY_PERMUTE)
    if (size != AWFY_SIZE) return 0;
#elif defined(AWFY_INPUT_SIEVE)
    if (size > flag_capacity) return 0;
#elif defined(AWFY_INPUT_QUEENS)
    if (size > board_capacity) return 0;
#elif defined(AWFY_INPUT_PERMUTE)
    if (size > permute_capacity) return 0;
#endif
    static_cast<State *>(memory)->size = size;
    return 1;
}

static void step(void *memory, double) {
    State *s = static_cast<State *>(memory);
#if defined(AWFY_KERNEL)
#if defined(AWFY_INPUT_SIEVE)
    s->checksum = awfy_kernel(s->size, s->flags);
#else
    s->checksum = awfy_kernel(s->size);
#endif
#elif defined(AWFY_MATCHED_SIEVE)
    s->checksum = matched_kernel(s->size, s->flags);
#elif defined(AWFY_MATCHED_QUEENS) || defined(AWFY_MATCHED_MANDELBROT) || defined(AWFY_MATCHED_PERMUTE)
    s->checksum = matched_kernel(s->size);
#elif defined(AWFY_SIEVE)
    s->checksum = std::any_cast<int32_t>(s->workload.benchmark());
#elif defined(AWFY_QUEENS)
    s->checksum = std::any_cast<bool>(s->workload.benchmark());
#elif defined(AWFY_STORAGE) || defined(AWFY_PERMUTE) || defined(AWFY_BOUNCE)
    s->checksum = std::any_cast<int32_t>(s->workload.benchmark());
#elif defined(AWFY_MATCHED_BOUNCE)
    s->checksum = matched_bounce();
#elif defined(AWFY_LIST) || defined(AWFY_LIST_ARENA)
#if defined(AWFY_LIST)
    s->checksum = std::any_cast<int32_t>(List{}.benchmark());
#else
    s->checksum = ArenaList{}.run();
#endif
    if (s->checksum != AWFY_EXPECTED) std::abort();
#elif defined(AWFY_TOWERS) || defined(AWFY_TOWERS_ARENA)
#if defined(AWFY_TOWERS)
    s->checksum = std::any_cast<int32_t>(Towers{}.benchmark());
#else
    s->checksum = ArenaTowers{}.run();
#endif
    if (s->checksum != AWFY_EXPECTED) std::abort();
#elif defined(AWFY_MANDELBROT)
    // The upstream public entry verifies its private numeric result for this image size.
    s->checksum = s->workload.inner_benchmark_loop(s->size) ? AWFY_EXPECTED : UINT64_MAX;
#endif
}

static uint64_t result(const void *memory) { return static_cast<const State *>(memory)->checksum; }

extern "C" const bench_ref_t *bench_ref_describe() {
    static const bench_ref_t ref = {"awfy", sizeof(State), init, step, BENCH_RESULT_U64, result, nullptr};
    return &ref;
}
