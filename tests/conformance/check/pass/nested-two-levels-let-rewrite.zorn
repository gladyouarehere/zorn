//! expect: ok

fn bump(inout s: State) -> i64 {
    s.n += 1;
    return s.n;
}

fn add(in n: i64, delta: i64) -> i64 {
    return n + delta;
}

fn identity(x: i64) -> i64 {
    return x;
}

fn check(inout s: State) -> i64 {
    let delta = identity(bump(inout s));
    return add(in s.n, delta);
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
