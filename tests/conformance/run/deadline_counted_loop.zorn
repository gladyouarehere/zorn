//! ticks: 1
//! step-deadline-ms: 50
//! expect-trap: TRAP_DEADLINE in counter.step
//! expect-status: parked
//! expect-state: {"entered":true}

// A strip-mined counted loop still reaches a safepoint (DESIGN.md §7.4): it runs at most
// K = 4096 iterations without a poll, `continue` included, and a short constant inner loop polls
// once per execution.

struct State {
    entered: bool,
    count: u64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { entered: false, count: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.entered = true;
    for i in 0u64..18446744073709551615 {
        if i % 2 == 0 {
            continue;
        }
        for _j in 0u8..3 {
            s.count = wrapping_add(s.count, 1);
        }
    }
}
