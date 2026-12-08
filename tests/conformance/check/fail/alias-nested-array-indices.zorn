//! expect: E_ALIAS_CONFLICT @ 12:33

fn read_write(in first: i64, inout second: i64) -> void {
    second = first;
}

struct Outer {
    rows: [[i64; 2]; 2],
}

fn check(inout s: Outer, i: usize, j: usize) -> void {
    read_write(in s.rows[i][0], inout s.rows[j][1]);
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
