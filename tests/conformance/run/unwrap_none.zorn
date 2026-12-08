//! ticks: 1
//! expect-trap: TRAP_UNWRAP_NONE in counter.step
//! expect-status: parked

struct State {
    value: Option<i32>,
    result: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: None, result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = unwrap(s.value);
}
