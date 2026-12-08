//! expect: E_MIGRATE_ONLY_SYNTAX @ 7:13

enum Mode { Ready }

fn check(x: Mode) -> void {
    match x {
        Mode#1234abcd::Ready => {},
    }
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
