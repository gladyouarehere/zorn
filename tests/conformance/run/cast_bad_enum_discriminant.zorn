//! ticks: 1
//! expect-trap: TRAP_CAST_RANGE in counter.step
//! expect-status: parked

enum Mode { Off, Idle, Active }

struct State {
    discriminant: u32,
    value: Mode,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { discriminant: 3, value: Mode::Off };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = cast<Mode>(s.discriminant);
}
