//! expect: E_ALIAS_CONFLICT @ 12:26

struct Outer {
    inner: State,
}

fn set(inout n: i64, in s: State) -> void {
    n = s.n;
}

fn check(inout s: Outer) -> void {
    set(inout s.inner.n, in s.inner);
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
