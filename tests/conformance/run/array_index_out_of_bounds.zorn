//! ticks: 1
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-status: parked
//! expect-state: {"values":[12,19],"seen":19}

struct State {
    index: usize,
    values: [i32; 2],
    seen: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { index: 2, values: [12, 19], seen: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.seen = s.values[s.index - 1];
    s.values[s.index] = 33;
}
