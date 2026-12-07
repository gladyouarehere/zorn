// Adapter for the pinned AWFY C++ CD collision detector. The runner makes the
// private CD::benchmark(numAircrafts) public in a temporary copy of cd.h.
#include <cstdint>
#include <cstdlib>
#include <new>
#include "cd.h"
extern "C" {
#include "bench_ref.h"
}
struct State { uint64_t checksum; uint32_t size; };
static void init(void *memory) { new (memory) State{0, 100}; }
extern "C" int bench_ref_set_size(void *memory, uint32_t size) {
    if (size == 0 || size > INT32_MAX) return 0;
    static_cast<State *>(memory)->size = size;
    return 1;
}
// The body of CD::inner_benchmark_loop, keeping the count that it verifies.
static void step(void *memory, double) {
    State *s = static_cast<State *>(memory);
    const auto aircraft = static_cast<int32_t>(s->size);
    const size_t collisions = CD::benchmark(aircraft);
    if (!CD::verify_result(collisions, aircraft)) std::abort();
    s->checksum = collisions;
}
static uint64_t result(const void *memory) { return static_cast<const State *>(memory)->checksum; }
extern "C" const bench_ref_t *bench_ref_describe() {
    static const bench_ref_t ref = {"cd", sizeof(State), init, step, BENCH_RESULT_U64, result, nullptr};
    return &ref;
}
