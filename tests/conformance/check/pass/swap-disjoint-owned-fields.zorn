//! expect: ok

struct Pair {
    left: Arena<i64>,
    right: Arena<i64>,
}

fn exchange(inout s: Pair) -> void {
    swap(inout s.left, inout s.right);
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
