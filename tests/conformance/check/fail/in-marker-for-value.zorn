//! expect: E_ARG_MODE_MISMATCH @ 8:21

fn identity(x: i64) -> i64 {
    return x;
}

fn read(x: i64) -> i64 {
    return identity(in x);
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
