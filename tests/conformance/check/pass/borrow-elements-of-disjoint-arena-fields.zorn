//! expect: ok

struct Pair {
    left: Arena<State>,
    right: Arena<State>,
}

fn check(inout s: Pair, h: Handle<State>, k: Handle<State>) -> void {
    swap(inout s.left[h].n, inout s.right[k].n);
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
