//! expect: E_MATCH_NOT_EXHAUSTIVE @ 6:5

enum Mode { Ready, Waiting }

fn check(x: Mode) -> void {
    match x {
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
