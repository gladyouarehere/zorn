//! expect: ok

fn calculate(q: u8, until: u8) -> u8 {
    let mut result = q + 1;
    for i in 0..until {
        result = i << 1;
    }
    return result;
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
