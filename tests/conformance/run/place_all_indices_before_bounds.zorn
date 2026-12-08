//! ticks: 1
//! expect-trap: TRAP_ASSERT in second_index
//! expect-status: parked

fn second_index() -> usize {
    assert false;
    return 0;
}

struct State {
    index: usize,
    values: [[i32; 1]; 1],
    result: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { index: 1, values: [[0]], result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = s.values[s.index][second_index()];
}
