//! ticks: 1
//! expect-state: {"narrow":0,"medium":0,"wide":0}

struct State {
    narrow: i8,
    medium: i16,
    wide: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { narrow: -128, medium: -32768, wide: -2147483648 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.narrow %= -1;
    s.medium %= -1;
    s.wide %= -1;
}
