//! expect: E_HOOK_SIG @ 16:4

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

fn c.step(inout s: State, dt: f32) -> void {
    s.n = cast<i64>(dt);
}
