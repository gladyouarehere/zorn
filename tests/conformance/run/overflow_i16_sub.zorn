//! ticks: 1
//! expect-trap: TRAP_INT_OVERFLOW in counter.step
//! expect-status: parked

struct State {
    value: i16,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: -32768 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = s.value - 1;
}
