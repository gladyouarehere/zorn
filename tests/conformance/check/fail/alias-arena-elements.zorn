//! expect: E_ALIAS_CONFLICT @ 8:22

fn pair(inout first: i64, inout second: i64) -> void {
    first = second;
}

fn check(inout a: Arena<i64>, h: Handle<i64>, k: Handle<i64>) -> void {
    pair(inout a[h], inout a[k]);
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
