//! expect: E_CAST_INVALID @ 6:12

enum Mode { Ready }

fn number(x: Mode) -> u64 {
    return cast<u64>(x);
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
