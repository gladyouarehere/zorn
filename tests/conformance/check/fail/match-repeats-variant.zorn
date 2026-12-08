//! expect: E_MATCH_DUPLICATE_ARM @ 8:9

enum Mode { Ready }

fn check(x: Mode) -> void {
    match x {
        Mode::Ready => {},
        Mode::Ready => {},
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
