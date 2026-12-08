//! ticks: 1
//! expect-state: {"rounded":[16777216,16777220],"widened":0.125,"narrow_infinity":"Infinity","tiny":0}

struct State {
    input: f64,
    small: f32,
    rounded: [f32; 2],
    widened: f64,
    narrow_infinity: f32,
    tiny: f32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        input: 16777217.0,
        small: 0.125,
        rounded: [0.0; 2],
        widened: 0.0,
        narrow_infinity: 0.0,
        tiny: 1.0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.rounded[0] = cast<f32>(s.input);
    s.rounded[1] = cast<f32>(s.input + 2.0);
    s.widened = cast<f64>(s.small);
    s.narrow_infinity = cast<f32>(1e40f64);
    s.tiny = cast<f32>(1e-60f64);
}
