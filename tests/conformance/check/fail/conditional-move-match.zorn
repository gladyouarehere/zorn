//! expect: E_CONDITIONAL_MOVE @ 6:5

enum Mode { Keep, Take }

fn check(mode: Mode, move a: Arena<i64>) -> void {
    match mode {
        Mode::Keep => {},
        Mode::Take => {
            let b = move a;
            assert arena_len(in b) == 0;
        },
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
