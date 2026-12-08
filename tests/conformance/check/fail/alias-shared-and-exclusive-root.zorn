//! expect: E_ALIAS_CONFLICT @ 8:22

fn read_write(in first: i64, inout second: i64) -> void {
    second = first;
}

fn check(inout n: i64) -> void {
    read_write(in n, inout n);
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
