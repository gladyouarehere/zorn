//! expect: E_ALIAS_CONFLICT @ 8:24

struct Owner {
    data: Arena<i64>,
}

fn check(inout s: Owner) -> void {
    swap(inout s.data, inout s.data);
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
