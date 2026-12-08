//! ticks: 1
//! expect-state: {"nan":"NaN","positive":"Infinity","negative":"-Infinity","widened_nan":"NaN","widened_infinity":"-Infinity","nan_unordered":true}

struct State {
    zero: f64,
    nan: f64,
    positive: f64,
    negative: f32,
    widened_nan: f64,
    widened_infinity: f64,
    nan_unordered: bool,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        zero: 0.0,
        nan: 0.0,
        positive: 0.0,
        negative: 0.0,
        widened_nan: 0.0,
        widened_infinity: 0.0,
        nan_unordered: false,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.positive = 1.0 / s.zero;
    s.negative = 1.0 / -cast<f32>(s.zero);
    s.nan = (s.zero / s.zero) + s.positive;
    s.widened_nan = cast<f64>(cast<f32>(s.nan));
    s.widened_infinity = cast<f64>(s.negative);
    s.nan_unordered = !(s.nan == s.nan) && s.nan != s.nan && !(s.nan < s.positive);
}
