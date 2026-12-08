//! expect: ok

fn inspect(in n: i64) -> i64 {
    return n;
}

fn check(inout s: State) -> void {
    let n = inspect(in s.n);
    s.n = n + 1;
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
