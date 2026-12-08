//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked

struct State {
    input: f64,
    result: u64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { input: 18446744073709551616.0, result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = cast<u64>(s.input);
}
