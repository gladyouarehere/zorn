//! ticks: 1
//! expect-trap: TRAP_DIV_ZERO in counter.step
//! expect-status: parked

struct State {
    numerator: i32,
    divisor: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { numerator: 7, divisor: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.numerator /= s.divisor;
}
