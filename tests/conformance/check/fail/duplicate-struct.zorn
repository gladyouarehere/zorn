//! expect: E_DUPLICATE_DEF @ 7:8

struct Item {
    n: i64,
}

struct Item {
    n: i64,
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
