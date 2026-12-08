//! ticks: 1
//! expect-trap: TRAP_INT_OVERFLOW in counter.step
//! expect-status: parked

struct State {
    value: u16,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: 65535 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = s.value * s.value;
}
