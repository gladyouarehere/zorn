enum Mode {
    Idle,
    Ready,
}

struct CounterState {
    modes: [Option<Mode>; 3],
}

cell counter {
    state: CounterState;
    caps: [];
}

fn counter.init() -> CounterState {
    return CounterState { modes: [Some(Mode::Ready), None, Some(Mode::Idle)] };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
}
