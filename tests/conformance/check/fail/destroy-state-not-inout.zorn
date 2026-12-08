//! expect: E_HOOK_SIG @ 20:4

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

fn c.destroy(in s: State) -> void {
    assert s.n == 0;
}
