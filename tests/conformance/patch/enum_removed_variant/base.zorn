enum Mode {
    Idle,
    Retired,
    Ready,
}

struct CounterState {
    mode: Mode,
}

cell counter {
    state: CounterState;
    caps: [];
}

fn counter.init() -> CounterState {
    return CounterState { mode: Mode::Retired };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
}
