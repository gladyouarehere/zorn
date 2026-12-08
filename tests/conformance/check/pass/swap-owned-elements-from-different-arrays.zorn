//! expect: ok

fn exchange(inout a: [Arena<i64>; 1], inout b: [Arena<i64>; 1]) -> void {
    swap(inout a[0], inout b[0]);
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
