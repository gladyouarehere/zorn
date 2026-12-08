//! expect: ok

struct Pair {
    left: State,
    right: State,
}

struct Outer {
    pair: Pair,
}

fn write(inout left: i64, inout right: i64) -> void {
    left = right;
}

fn check(inout s: Outer) -> void {
    write(inout s.pair.left.n, inout s.pair.right.n);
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
