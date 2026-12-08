//! ticks: 1
//! expect-trap: TRAP_SHIFT_RANGE in counter.step
//! expect-status: parked

struct State {
    value: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: -1 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = s.value >> 64u32;
}
