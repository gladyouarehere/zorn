//! expect: ok

enum Mode { Ready, Waiting }

fn choose(mode: Mode) -> bool {
    match mode {
        Mode::Ready => { return true; },
        Mode::Waiting => { return false; },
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
