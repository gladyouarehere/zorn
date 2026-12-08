//! expect-state: {"positive":255,"negative":0}
//! ticks: 1

struct State {
    positive: u8,
    negative: u8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { positive: 0, negative: 1 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.positive = cast<u8>(255.75f64);
    s.negative = cast<u8>(-0.75f64);
}
