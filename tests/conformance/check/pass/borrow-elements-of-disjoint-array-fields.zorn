//! expect: ok

struct Pair {
    left: [State; 1],
    right: [State; 1],
}

fn check(inout s: Pair) -> void {
    swap(inout s.left[0].n, inout s.right[0].n);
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
