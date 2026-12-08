//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked

struct State {
    input: f64,
    result: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { input: -9223372036854777856.0, result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = cast<i64>(s.input);
}
