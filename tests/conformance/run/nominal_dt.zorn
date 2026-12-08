//! ticks: 2
//! expect-state: {"elapsed":0.032}

struct State {
    elapsed: f64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { elapsed: 0.0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.elapsed += dt;
}
