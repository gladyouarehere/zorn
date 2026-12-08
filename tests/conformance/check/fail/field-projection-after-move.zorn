//! expect: E_USE_AFTER_MOVE @ 10:20

struct Owner {
    tag: i64,
    data: Arena<i64>,
}

fn tags(move a: Owner) -> i64 {
    let b = move a;
    return b.tag + a.tag;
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
