//! expect: ok

struct Pair {
    left: i64,
    right: i64,
}

fn write(inout left: i64, inout right: i64) -> void {
    left = right;
}

fn check(inout s: Pair) -> void {
    write(inout s.left, inout s.right);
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
