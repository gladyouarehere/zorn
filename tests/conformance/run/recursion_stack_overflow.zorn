//! ticks: 1
//! expect-trap: TRAP_STACK_OVERFLOW in descend
//! expect-status: parked
//! expect-state: {"value":0}

fn descend(n: i64) -> i64 {
    return 1 + descend(n);
}

struct State {
    value: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = descend(s.value);
}
