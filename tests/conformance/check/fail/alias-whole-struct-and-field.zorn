//! expect: E_ALIAS_CONFLICT @ 8:18

fn set(inout s: State, in n: i64) -> void {
    s.n = n;
}

fn check(inout s: State) -> void {
    set(inout s, in s.n);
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
