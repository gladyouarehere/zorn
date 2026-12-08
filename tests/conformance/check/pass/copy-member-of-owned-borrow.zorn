//! expect: ok

struct Owner {
    data: Arena<i64>,
    tag: i64,
}

fn read(in s: Owner) -> i64 {
    return s.tag;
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
