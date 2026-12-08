//! expect: E_MUTATE_IN @ 5:17

fn read() -> i64 {
    let a: Arena<i64> = arena_new();
    arena_alloc(inout a, 0);
    return 0;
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
