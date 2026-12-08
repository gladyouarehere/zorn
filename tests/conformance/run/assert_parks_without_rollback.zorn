//! ticks: 1
//! expect-trap: TRAP_ASSERT in counter.step
//! expect-status: parked
//! expect-state: {"value":41}

struct State {
    value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = 41;
    assert false;
    s.value = 42;
}
