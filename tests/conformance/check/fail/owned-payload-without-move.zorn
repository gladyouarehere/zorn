//! expect: E_MOVE_REQUIRED @ 7:26

enum Owned { Empty, Values(Arena<i64>) }

fn wrap() -> Owned {
    let values: Arena<i64> = arena_new();
    return Owned::Values(values);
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
