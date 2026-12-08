//! ticks: 1
//! expect-trap: TRAP_ASSERT in argument
//! expect-status: parked

fn argument() -> i32 {
    assert false;
    return 0;
}

fn consume(in value: i32, other: i32) -> i32 {
    return value + other;
}

struct State {
    index: usize,
    values: [i32; 1],
    result: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { index: 1, values: [0], result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = consume(in s.values[s.index], argument());
}
