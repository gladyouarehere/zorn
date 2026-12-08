//! expect: E_ARENA_ELEM_NOT_COPY @ 8:18

struct Owner {
    items: Arena<i64>,
}

struct Record {
    items: Arena<[Owner; 1]>,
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
