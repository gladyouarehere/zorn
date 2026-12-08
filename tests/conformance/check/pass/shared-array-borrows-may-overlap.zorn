//! expect: ok

fn add(in x: i64, in y: i64) -> i64 {
    return x + y;
}

fn check(in a: [i64; 1]) -> i64 {
    return add(in a[0], in a[0]);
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
