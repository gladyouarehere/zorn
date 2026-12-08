//! ticks: 1
//! step-deadline-ms: 50
//! expect-trap: TRAP_DEADLINE in counter.step
//! expect-status: parked
//! expect-state: {"entered":true}

// Loops with constant trip counts of at most K = 4096 have no back-edge poll, only one before the
// loop starts (DESIGN.md §7.4). Nested, they still reach a safepoint once per iteration of the
// enclosing loop: 4000^3 iterations cannot finish within the deadline.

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
    for _i in 0u32..4000 {
        for _j in 0u32..4000 {
            for k in 0u64..4000 {
                if k == 7 {
                    continue;
                }
                s.count = wrapping_add(s.count, k);
            }
        }
    }
}
