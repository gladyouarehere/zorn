//! expect: E_MIGRATE_ONLY_SYNTAX @ 4:12

fn copy(in s: State) -> State {
    return migrate(in s);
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
