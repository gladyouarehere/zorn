//! expect: E_LAYOUT_CYCLE @ 8:14

struct Outer {
    inner: Inner,
}

struct Inner {
    outers: [Outer; 1],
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
