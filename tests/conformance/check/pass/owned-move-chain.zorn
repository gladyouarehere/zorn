//! expect: ok

fn identity(move a: Arena<i64>) -> Arena<i64> {
    let next = move a;
    return move next;
}

fn make() -> Arena<i64> {
    let initial: Arena<i64> = arena_new();
    return identity(move initial);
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
