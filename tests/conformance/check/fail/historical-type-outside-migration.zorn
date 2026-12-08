//! expect: E_MIGRATE_ONLY_SYNTAX @ 3:17

fn read(s: State#1234abcd) -> i64 {
    return s.n;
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
