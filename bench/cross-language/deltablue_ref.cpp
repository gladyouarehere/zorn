// Adapter for the pinned AWFY C++ DeltaBlue implementation.
#include <cstdint>
#include <new>
#include "deltablue.h"
extern "C" {
#include "bench_ref.h"
}
struct State {
    uint64_t checksum;
    uint32_t size;
};
static void init(void *memory) {
    State *s = new (memory) State{};
    s->size = 100;
}
extern "C" int bench_ref_set_size(void *memory, uint32_t size) {
    if (!size) return 0;
    static_cast<State *>(memory)->size = size;
    return 1;
}
static void step(void *memory, double) {
    State *s = static_cast<State *>(memory);
    s->checksum = DeltaBlue{}.run_verified(static_cast<int32_t>(s->size));
}
static uint64_t result(const void *memory) {
    return static_cast<const State *>(memory)->checksum;
}
extern "C" const bench_ref_t *bench_ref_describe() {
    static const bench_ref_t ref = {
        "deltablue", sizeof(State), init, step, BENCH_RESULT_U64, result, nullptr
    };
    return &ref;
}
