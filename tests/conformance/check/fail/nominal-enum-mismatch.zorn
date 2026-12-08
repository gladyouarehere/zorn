//! expect: E_TYPE_MISMATCH @ 7:17

enum Left { A }
enum Right { A }

fn same(x: Left) -> bool {
    return x == Right::A;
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
