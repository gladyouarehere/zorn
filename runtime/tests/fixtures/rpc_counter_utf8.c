/* test_rpc: a code-only patch of counter C1 (step adds 2) whose canonical source
 * holds two-, three- and four-byte UTF-8 scalars (managed wire 3 transfers). */
#define FIXTURE_COUNTER
#define COUNTER_IR H64("c1e2c1e2")
#define COUNTER_BASE IR_C1
#define COUNTER_MULT 2
#define COUNTER_SOURCE \
    "// d\xc3\xa9" "j\xc3\xa0 vu: \xe2\x82\xac 1 \xf0\x9f\x98\x80\n" \
    "struct CounterState { count: i64, step_size: i64, last_dt: f64, ticks: i64 }\n" \
    "cell counter {\n    state: CounterState;\n    invariant: state.step_size > 0;\n}\n" \
    "fn counter.init() -> CounterState {\n" \
    "    return CounterState { count: 0, step_size: 1, last_dt: 0.0, ticks: 0 };\n}\n\n" \
    "fn counter.step(inout s: CounterState, dt: f64) -> void {\n" \
    "    s.count += s.step_size * 2;\n    s.ticks += 1;\n    s.last_dt = dt;\n}\n"
#include "cell_fixture.h"
