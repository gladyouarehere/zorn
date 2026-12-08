//! ticks: 1
//! expect-state: {"min_remainder":0,"negative_quotient":-2,"negative_remainder":-1,"positive_quotient":-2,"positive_remainder":1}

struct State {
    min_remainder: i64,
    negative_quotient: i64,
    negative_remainder: i64,
    positive_quotient: i64,
    positive_remainder: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        min_remainder: -9223372036854775808,
        negative_quotient: -7,
        negative_remainder: -7,
        positive_quotient: 7,
        positive_remainder: 7,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.min_remainder %= -1;
    s.negative_quotient /= 3;
    s.negative_remainder %= 3;
    s.positive_quotient /= -3;
    s.positive_remainder %= -3;
}
