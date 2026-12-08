//! expect: ok

fn add(in s: State, in n: i64) -> i64 {
    return s.n + n;
}

fn check(in s: State) -> i64 {
    return add(in s, in s.n);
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
