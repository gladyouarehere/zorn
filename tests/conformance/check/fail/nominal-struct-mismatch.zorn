//! expect: E_TYPE_MISMATCH @ 12:12

struct Left {
    n: i64,
}

struct Right {
    n: i64,
}

fn convert(x: Left) -> Right {
    return x;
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
