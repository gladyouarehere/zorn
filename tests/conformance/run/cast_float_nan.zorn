//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked

struct State {
    zero: f64,
    value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { zero: 0.0, value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = cast<i32>(s.zero / s.zero);
}
