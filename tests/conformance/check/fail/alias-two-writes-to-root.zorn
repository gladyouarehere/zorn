//! expect: E_ALIAS_CONFLICT @ 8:19

fn pair(inout first: i64, inout second: i64) -> void {
    first = second;
}

fn check(inout n: i64) -> void {
    pair(inout n, inout n);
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
