//! ticks: 1
//! expect-state: {"narrow":[16777216,16777216,16777220,-16777216],"wide":[9007199254740992,9007199254740992,9007199254740996]}

struct State {
    small: i32,
    large: u64,
    narrow: [f32; 4],
    wide: [f64; 3],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { small: 16777216, large: 9007199254740992, narrow: [0.0; 4], wide: [0.0; 3] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.narrow[0] = cast<f32>(s.small);
    s.narrow[1] = cast<f32>(s.small + 1);
    s.narrow[2] = cast<f32>(s.small + 3);
    s.narrow[3] = cast<f32>(-(s.small + 1));
    s.wide[0] = cast<f64>(s.large);
    s.wide[1] = cast<f64>(s.large + 1);
    s.wide[2] = cast<f64>(s.large + 3);
}
