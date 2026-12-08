//! expect: ok

fn pair(inout first: i64, inout second: i64) -> void {
    first = second;
}

struct Pair {
    left: i64,
    right: i64,
}

fn check(inout a: [Pair; 2], i: usize, j: usize) -> void {
    pair(inout a[i].left, inout a[j].right);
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
