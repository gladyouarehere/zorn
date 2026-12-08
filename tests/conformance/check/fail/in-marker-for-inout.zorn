//! expect: E_ARG_MODE_MISMATCH @ 8:10

fn bump(inout x: i64) -> void {
    x += 1;
}

fn check(inout x: i64) -> void {
    bump(in x);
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
