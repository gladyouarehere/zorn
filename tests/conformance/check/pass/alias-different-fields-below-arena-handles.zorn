//! expect: ok

fn pair(inout first: i64, inout second: i64) -> void {
    first = second;
}

struct Pair {
    left: i64,
    right: i64,
}

fn check(inout a: Arena<Pair>, h: Handle<Pair>, k: Handle<Pair>) -> void {
    pair(inout a[h].left, inout a[k].right);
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
