//! expect: ok

struct Node {
    next: Option<Handle<Node>>,
}

fn empty() -> Node {
    return Node { next: None };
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
