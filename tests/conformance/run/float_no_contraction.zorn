//! ticks: 1
//! expect-state: {"single_result":0,"double_result":0}

struct State {
    single: f32,
    double_width: f64,
    single_result: f32,
    double_result: f64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { single: 4097.0, double_width: 134217729.0, single_result: -1.0, double_result: -1.0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.single_result = s.single * s.single - 16785408.0;
    s.double_result = s.double_width * s.double_width - 18014398777917440.0;
}
