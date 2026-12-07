// Adapter for the pinned AWFY C++ Richards implementation.
#include <any>
#include <cstdint>
#include <new>
#include "richards.h"
extern "C" {
#include "bench_ref.h"
}
struct State { uint64_t checksum; };
static void init(void *memory) { new (memory) State{}; }
static void step(void *memory, double) {
    static_cast<State *>(memory)->checksum = std::any_cast<uint64_t>(Richards{}.benchmark());
}
static uint64_t result(const void *memory) { return static_cast<const State *>(memory)->checksum; }
extern "C" const bench_ref_t *bench_ref_describe() {
    static const bench_ref_t ref = {"richards", sizeof(State), init, step, BENCH_RESULT_U64, result, nullptr};
    return &ref;
}
