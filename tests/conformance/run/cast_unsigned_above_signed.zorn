//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked

struct State {
    input: u16,
    result: i8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { input: 128, result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = cast<i8>(s.input);
}
