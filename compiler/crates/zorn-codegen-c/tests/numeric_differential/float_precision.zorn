struct State {
    above_one: f32,
    below_one: f32,
    unfused: f32,
    tie_down: f32,
    tie_up: f32,
    narrow_zero: f32,
    wide_zero: f64,
    reciprocal: f64,
}

cell precision { state: State; caps: []; }

fn precision.init() -> State {
    return State {
        above_one: 1.00000011920928955078125,
        below_one: 0.99999988079071044921875,
        unfused: -1.0,
        tie_down: 0.0,
        tie_up: 0.0,
        narrow_zero: 1.0,
        wide_zero: 1.0,
        reciprocal: 0.0,
    };
}

fn precision.step(inout s: State, dt: f64) -> void {
    // (1 + 2^-23) * (1 - 2^-23) - 1 is +0 without contraction, -2^-46 with it.
    s.unfused = s.above_one * s.below_one - 1.0;
    s.tie_down = cast<f32>(dt);
    s.tie_up = cast<f32>(dt + 2.0);
    s.narrow_zero = cast<f32>(-1e-60f64);
    s.wide_zero = cast<f64>(s.narrow_zero);
    s.reciprocal = 1.0 / s.wide_zero;
}
