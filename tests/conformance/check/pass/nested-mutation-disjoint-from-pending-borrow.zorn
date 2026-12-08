//! expect: ok

fn bump(inout s: State) -> i64 {
    s.n += 1;
    return s.n;
}

fn add(in n: i64, delta: i64) -> i64 {
    return n + delta;
}

struct Pair {
    left: State,
    right: State,
}

fn check(inout s: Pair) -> i64 {
    return add(in s.left.n, bump(inout s.right));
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
